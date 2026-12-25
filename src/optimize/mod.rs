//! AST optimizer for CellScript.
//! The optimizer is intentionally conservative: it only rewrites expressions
//! whose value can be determined from syntax-local constants. Protocol and
//! Cell-state operations are preserved so linear/resource semantics remain
//! visible to type checking, IR lowering, and metadata generation.

use crate::ast::*;
use crate::error::Result;
use crate::{CompilerDiagnostics, OptimizationPass};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, PartialEq, Eq)]
enum ConstValue {
    U64(u64),
    U128(u128),
    Bool(bool),
    String(String),
    Bytes(Vec<u8>),
}

/// Optimize a module in place.
pub fn optimize_module(module: &mut Module, diagnostics: CompilerDiagnostics) -> Result<()> {
    Optimizer::new(diagnostics).optimize_module(module)
}

/// Retain the operations establishing each retained callable's source contract.
/// A rewrite may reduce work, but cannot change that contract. Restoring a body
/// also restores any local dependencies eliminated by inlining or dead code.
/// The resulting IR still carries the real operations: no effect override or
/// unaudited producer summary is introduced at the artifact boundary.
pub(crate) fn preserve_effect_contracts(
    source: &Module,
    optimized: &mut Module,
    resolver: Option<&crate::resolve::ModuleResolver>,
) -> Result<()> {
    let original = crate::effects::infer_module(source, resolver)?;
    let rewritten = crate::effects::infer_module(optimized, resolver)?;
    let mut restored = HashSet::new();
    for item in &mut optimized.items {
        let Some(name) = item.name() else { continue };
        if callable_body(item).is_some() && original.get(name) != rewritten.get(name) {
            let definition =
                source.items.iter().find(|definition| definition.name() == Some(name)).expect("optimizer retained a source callable");
            restored.insert(name.to_string());
            *item = definition.clone();
        }
    }
    let mut pending = HashSet::new();
    for item in &optimized.items {
        if item.name().is_some_and(|name| restored.contains(name)) {
            crate::ast::collect_call_names_from_stmts(callable_body(item).expect("restored callable"), &mut pending);
        }
    }
    let prefix = format!("{}::", source.name);
    while let Some(name) = pending.iter().min().cloned() {
        pending.remove(&name);
        let name = name.strip_prefix(&prefix).unwrap_or(&name);
        if optimized.items.iter().any(|item| item.name() == Some(name)) {
            continue;
        }
        let Some(item) = source.items.iter().find(|item| item.name() == Some(name)) else { continue };
        if let Some(body) = callable_body(item) {
            crate::ast::collect_call_names_from_stmts(body, &mut pending);
            optimized.items.push(item.clone());
        }
    }
    let checked = crate::effects::infer_module(optimized, resolver)?;
    for item in &optimized.items {
        if let Some(name) = item.name().filter(|_| callable_body(item).is_some())
            && original.get(name) != checked.get(name)
        {
            return Err(crate::error::CompileError::without_span(format!("optimization changed the inferred effect of '{name}'")));
        }
    }
    Ok(())
}

fn callable_body(item: &Item) -> Option<&[Stmt]> {
    match item {
        Item::Action(action) => Some(&action.body),
        Item::Function(function) => Some(&function.body),
        Item::Lock(lock) => Some(&lock.body),
        _ => None,
    }
}

/// Nested `optimize_expr` calls one module's walk may reach. The parser admits
/// 32 nested expressions and 256 binary links, so a parsed expression is never
/// deeper than about 300 nodes. Inlining splices a callee's body under the
/// caller's call, and a chain of one-line functions walks deeper than any
/// parsed source: sixty functions whose bodies are `f(x) + 1 + ...` overflowed
/// an 8 MiB stack. Past the limit a subtree is kept as written. Every rewrite
/// here is optional, so that result is valid; it is never deeper than this
/// limit plus the deepest parsed expression.
const MAX_OPTIMIZER_WALK_DEPTH: usize = 256;

/// `optimize_expr` calls one module's walk may make. Inlining is the only
/// rewrite whose result is walked again, and a callee reached from two callers
/// is substituted at both: twenty-four functions that each call the next one
/// twice took twenty-four seconds, and four more would have taken seven
/// minutes. The largest bundled example takes about eight and a half thousand
/// steps and a source at the byte limit made of array literals about half a
/// million. Past the budget calls stay calls, so the rest of the module costs
/// what its own size costs.
const MAX_OPTIMIZER_STEPS: u64 = 4_000_000;

/// Syntax-local optimizer.
pub struct Optimizer {
    diagnostics: CompilerDiagnostics,
    // A None entry is a lexical binding, not a missing constant. It prevents
    // a parameter or a nonconstant local from exposing an outer constant.
    scopes: Vec<HashMap<String, Option<ConstValue>>>,
    pure_functions: HashSet<String>,
    inline_functions: HashMap<String, InlineFunction>,
    walk_depth: usize,
    steps: u64,
}

#[derive(Debug, Clone)]
struct InlineFunction {
    params: Vec<String>,
    body: Expr,
    mode: InlineMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InlineMode {
    Total,
    ConstantU64,
    LiteralBytes(usize),
}

impl Optimizer {
    pub fn new(diagnostics: CompilerDiagnostics) -> Self {
        Self {
            diagnostics,
            scopes: vec![HashMap::new()],
            pure_functions: HashSet::new(),
            inline_functions: HashMap::new(),
            walk_depth: 0,
            steps: 0,
        }
    }

    pub fn optimize_module(&mut self, module: &mut Module) -> Result<()> {
        if self.diagnostics.enabled(OptimizationPass::ConstantFolding) {
            self.seed_top_level_constants(module);
        }
        self.seed_pure_functions(module);
        if self.diagnostics.enabled(OptimizationPass::Inlining) {
            self.seed_inline_functions(module);
        }

        for item in &mut module.items {
            match item {
                Item::Const(def) => {
                    def.value = self.optimize_expr(&def.value)?;
                    if let Some(value) = self.propagatable_const(&def.value, Some(&def.ty)) {
                        self.insert_const(&def.name, value);
                    }
                }
                Item::Action(action) => {
                    action.body = if let Some(surface) = &mut action.next_surface {
                        self.optimize_group_body(
                            &action.params,
                            &action.outputs,
                            &action.body,
                            &mut surface.body_items,
                            &mut surface.audits,
                            Some(&mut surface.dispositions),
                        )?
                    } else {
                        self.optimize_callable_body(&action.params, &action.outputs, &action.body)?
                    };
                }
                Item::Function(function) => {
                    function.body = self.optimize_callable_body(&function.params, &[], &function.body)?;
                }
                Item::Lock(lock) => {
                    lock.body = if let Some(surface) = &mut lock.next_surface {
                        self.optimize_group_body(&lock.params, &[], &lock.body, &mut surface.body_items, &mut surface.audits, None)?
                    } else {
                        self.optimize_callable_body(&lock.params, &[], &lock.body)?
                    };
                }
                Item::Collections(_)
                | Item::BoundPolicy(_)
                | Item::DataShape(_)
                | Item::CellRoles(_)
                | Item::Resource(_)
                | Item::Struct(_)
                | Item::Flow(_)
                | Item::Invariant(_)
                | Item::Enum(_)
                | Item::Use(_) => {}
            }
        }

        if self.diagnostics.enabled(OptimizationPass::DeadCode) {
            eliminate_unused_functions(module);
        }

        Ok(())
    }

    fn optimize_callable_body(&mut self, params: &[Param], outputs: &[ActionOutput], body: &[Stmt]) -> Result<Vec<Stmt>> {
        self.with_child_scope(|this| {
            for param in params {
                this.shadow_const(&param.name);
            }
            for output in outputs {
                this.shadow_const(&output.name);
            }
            this.optimize_stmts(body)
        })
    }

    /// Optimize source-owned statements and audits in their source order.
    /// Rebuild every source index after folding or dead-let removal;
    /// no retained surface may point into an earlier body layout.
    fn optimize_group_body(
        &mut self,
        params: &[Param],
        outputs: &[ActionOutput],
        body: &[Stmt],
        items: &mut Vec<NextBodyItem>,
        audits: &mut [NextAudit],
        dispositions: Option<&mut Vec<NextDisposition>>,
    ) -> Result<Vec<Stmt>> {
        self.with_child_scope(|this| {
            for param in params {
                this.shadow_const(&param.name);
            }
            for output in outputs {
                this.shadow_const(&output.name);
            }
            let mut chunks = Vec::new();
            let mut statements = Vec::new();
            for item in items.iter() {
                match *item {
                    NextBodyItem::Statement(index) => {
                        let statement = body
                            .get(index)
                            .ok_or_else(|| crate::error::CompileError::without_span("entry source statement index is stale"))?;
                        for statement in this.optimize_stmt(statement)? {
                            chunks.push(NextBodyItem::Statement(statements.len()));
                            statements.push(Some(statement));
                        }
                    }
                    NextBodyItem::Audit(index) => {
                        let audit = audits
                            .get_mut(index)
                            .ok_or_else(|| crate::error::CompileError::without_span("entry source audit index is stale"))?;
                        audit.subject = this.optimize_expr(&audit.subject)?;
                        chunks.push(NextBodyItem::Audit(index));
                    }
                }
            }
            let mut used = HashSet::new();
            for chunk in &chunks {
                match chunk {
                    NextBodyItem::Statement(index) => {
                        collect_used_names_from_stmt(statements[*index].as_ref().expect("owned statement"), &mut used)
                    }
                    NextBodyItem::Audit(index) => collect_used_names_from_expr(&audits[*index].subject, &mut used),
                }
            }
            let mut optimized_body = Vec::new();
            let mut optimized_items = Vec::new();
            let mut optimized_dispositions = Vec::new();
            for chunk in chunks {
                match chunk {
                    NextBodyItem::Statement(index) => {
                        let statement = statements[index].take().expect("each statement has one source-order occurrence");
                        if this.diagnostics.enabled(OptimizationPass::DeadCode)
                            && !keep_used_statement(&statement, &used, &this.pure_functions)
                        {
                            continue;
                        }
                        let statement_index = optimized_body.len();
                        if dispositions.is_some() {
                            optimized_dispositions.extend(NextDisposition::for_statement(statement_index, &statement));
                        }
                        optimized_items.push(NextBodyItem::Statement(statement_index));
                        optimized_body.push(statement);
                    }
                    NextBodyItem::Audit(index) => optimized_items.push(NextBodyItem::Audit(index)),
                }
            }
            *items = optimized_items;
            if let Some(dispositions) = dispositions {
                *dispositions = optimized_dispositions;
            }
            Ok(optimized_body)
        })
    }

    fn optimize_stmts(&mut self, stmts: &[Stmt]) -> Result<Vec<Stmt>> {
        let mut optimized = Vec::new();
        for stmt in stmts {
            optimized.extend(self.optimize_stmt(stmt)?);
        }
        if self.diagnostics.enabled(OptimizationPass::DeadCode) {
            Ok(eliminate_unused_lets(optimized, &self.pure_functions))
        } else {
            Ok(optimized)
        }
    }

    fn optimize_stmt(&mut self, stmt: &Stmt) -> Result<Vec<Stmt>> {
        match stmt {
            Stmt::Lifecycle(value) => {
                let mut value = value.clone();
                for expression in value.value_exprs_mut() {
                    *expression = self.optimize_expr(expression)?;
                }
                Ok(vec![Stmt::Lifecycle(value)])
            }
            Stmt::Let(let_stmt) => Ok(vec![Stmt::Let(LetStmt {
                failure: let_stmt.failure.clone(),
                pattern: let_stmt.pattern.clone(),
                ty: let_stmt.ty.clone(),
                value: {
                    let value = self.optimize_expr(&let_stmt.value)?;
                    self.shadow_binding_pattern(&let_stmt.pattern);
                    if !let_stmt.is_mut
                        && let BindingPattern::Name(name) = &let_stmt.pattern
                        && let Some(constant) = self.propagatable_const(&value, let_stmt.ty.as_ref())
                    {
                        self.insert_const(name, constant);
                    }
                    value
                },
                is_mut: let_stmt.is_mut,
                span: let_stmt.span,
            })]),
            Stmt::Expr(expr) => Ok(vec![Stmt::Expr(self.optimize_expr(expr)?)]),
            Stmt::Discard(expr) => Ok(vec![Stmt::Discard(self.optimize_expr(expr)?)]),
            Stmt::Return(ReturnStmt { value: Some(expr), span }) => {
                Ok(vec![Stmt::Return(ReturnStmt { value: Some(self.optimize_expr(expr)?), span: *span })])
            }
            Stmt::Return(ReturnStmt { value: None, span }) => Ok(vec![Stmt::Return(ReturnStmt { value: None, span: *span })]),
            Stmt::If(if_stmt) => {
                let condition = self.optimize_expr(&if_stmt.condition)?;
                let then_branch = self.with_child_scope(|this| this.optimize_stmts(&if_stmt.then_branch))?;
                let else_branch = if let Some(branch) = &if_stmt.else_branch {
                    Some(self.with_child_scope(|this| this.optimize_stmts(branch))?)
                } else {
                    None
                };

                // A statement branch owns a lexical scope and the callable's
                // contextual return type. Splicing its statements into the
                // parent loses that scope; wrapping them in an expression
                // block changes how returns are lowered. Retain the scoped
                // statement even when its condition becomes a literal.
                Ok(vec![Stmt::If(IfStmt { condition, then_branch, else_branch, span: if_stmt.span })])
            }
            Stmt::For(for_stmt) => Ok(vec![Stmt::For(ForStmt {
                label: for_stmt.label.clone(),
                pattern: for_stmt.pattern.clone(),
                iterable: self.optimize_expr(&for_stmt.iterable)?,
                body: self.with_child_scope(|this| {
                    this.shadow_binding_pattern(&for_stmt.pattern);
                    this.optimize_stmts(&for_stmt.body)
                })?,
                span: for_stmt.span,
            })]),
            Stmt::While(while_stmt) => {
                let condition = self.optimize_expr(&while_stmt.condition)?;
                if self.diagnostics.enabled(OptimizationPass::ConstantFolding)
                    && matches!(self.try_eval_const(&condition), Some(ConstValue::Bool(false)))
                {
                    return Ok(Vec::new());
                }
                Ok(vec![Stmt::While(WhileStmt {
                    label: while_stmt.label.clone(),
                    condition,
                    body: self.with_child_scope(|this| this.optimize_stmts(&while_stmt.body))?,
                    span: while_stmt.span,
                })])
            }
            Stmt::Borrow(borrow_stmt) => Ok(vec![Stmt::Borrow(BorrowStmt {
                root: borrow_stmt.root.clone(),
                path: borrow_stmt.path.clone(),
                binding: borrow_stmt.binding.clone(),
                body: self.with_child_scope(|this| {
                    this.shadow_const(&borrow_stmt.binding);
                    this.optimize_stmts(&borrow_stmt.body)
                })?,
                span: borrow_stmt.span,
            })]),
            Stmt::Break(_) | Stmt::Continue(_) => Ok(vec![stmt.clone()]),
        }
    }

    fn optimize_expr(&mut self, expr: &Expr) -> Result<Expr> {
        // Inlining can take this walk deeper and longer than any parsed
        // expression. Past the depth limit the subtree is kept as written.
        if self.walk_depth >= MAX_OPTIMIZER_WALK_DEPTH {
            return Ok(expr.clone());
        }
        self.steps += 1;
        self.walk_depth += 1;
        let result = self.optimize_expr_within_walk(expr);
        self.walk_depth -= 1;
        result
    }

    fn optimize_expr_within_walk(&mut self, expr: &Expr) -> Result<Expr> {
        match expr {
            Expr::Integer(_) | Expr::Bool(_) | Expr::String(_) | Expr::ByteString(_) => Ok(expr.clone()),
            Expr::Identifier(name) => Ok(if self.diagnostics.enabled(OptimizationPass::ConstantFolding) {
                self.lookup_const(name).map(const_to_expr).unwrap_or_else(|| expr.clone())
            } else {
                expr.clone()
            }),
            Expr::Assign(assign) => Ok(Expr::Assign(AssignExpr {
                target: Box::new(self.optimize_assignment_target(&assign.target)?),
                op: assign.op,
                value: Box::new(self.optimize_expr(&assign.value)?),
                span: assign.span,
            })),
            Expr::Binary(bin) => {
                let left = self.optimize_expr(&bin.left)?;
                let right = self.optimize_expr(&bin.right)?;
                if let (Some(left_const), Some(right_const)) = (self.try_eval_const(&left), self.try_eval_const(&right))
                    && let Some(value) = fold_binary(bin.op, &left_const, &right_const)
                {
                    return Ok(const_to_expr(value));
                }
                if self.diagnostics.enabled(OptimizationPass::ConstantFolding)
                    && let Some(simplified) = simplify_binary(bin.op, &left, &right)
                {
                    return Ok(simplified);
                }
                Ok(Expr::Binary(BinaryExpr { op: bin.op, left: Box::new(left), right: Box::new(right), span: bin.span }))
            }
            Expr::Unary(unary) => {
                // Keep the operand for typed lowering when the expression
                // can have signed context or a checked, inferred wide type.
                // Folding here would encode an untyped wrapping U64 value.
                if unary.op == UnaryOp::Neg
                    && expr
                        .negated_integer_magnitude()
                        .is_none_or(|magnitude| crate::ast::checked_negative_i32(magnitude).is_some_and(|value| value != 0))
                {
                    return Ok(expr.clone());
                }
                let inner = self.optimize_expr(&unary.expr)?;
                if let Some(value) = self.try_eval_const(&inner).and_then(|value| fold_unary(unary.op, &value)) {
                    return Ok(const_to_expr(value));
                }
                if self.diagnostics.enabled(OptimizationPass::ConstantFolding)
                    && unary.op == UnaryOp::Not
                    && let Expr::Unary(nested) = &inner
                    && nested.op == UnaryOp::Not
                {
                    return Ok(*nested.expr.clone());
                }
                Ok(Expr::Unary(UnaryExpr { op: unary.op, expr: Box::new(inner), span: unary.span }))
            }
            Expr::Call(call) => {
                let mut args = Vec::with_capacity(call.args.len());
                for arg in &call.args {
                    args.push(self.optimize_expr(arg)?);
                }
                let func = self.optimize_expr(&call.func)?;
                if let Expr::Identifier(name) = &func
                    && let Some(inlined) = self.inline_call(name, &args)?
                {
                    return Ok(inlined);
                }
                Ok(Expr::Call(CallExpr {
                    func: Box::new(func),
                    type_args: call.type_args.clone(),
                    args,
                    arg_spans: call.arg_spans.clone(),
                    arg_labels: call.arg_labels.clone(),
                    span: call.span,
                }))
            }
            Expr::FieldAccess(field) => Ok(Expr::FieldAccess(FieldAccessExpr {
                expr: Box::new(self.optimize_expr(&field.expr)?),
                field: field.field.clone(),
                span: field.span,
            })),
            Expr::Index(index) => Ok(Expr::Index(IndexExpr {
                expr: Box::new(self.optimize_expr(&index.expr)?),
                index: Box::new(self.optimize_expr(&index.index)?),
                span: index.span,
            })),
            Expr::Create(create) => {
                let mut fields = Vec::with_capacity(create.fields.len());
                for (name, value) in &create.fields {
                    fields.push((name.clone(), self.optimize_expr(value)?));
                }
                let lock = create.lock.as_ref().map(|lock| self.optimize_expr(lock)).transpose()?.map(Box::new);
                Ok(Expr::Create(CreateExpr { target: create.target.clone(), ty: create.ty.clone(), fields, lock, span: create.span }))
            }
            Expr::Consume(consume) => {
                Ok(Expr::Consume(ConsumeExpr { expr: Box::new(self.optimize_expr(&consume.expr)?), span: consume.span }))
            }
            Expr::Destroy(destroy) => Ok(Expr::Destroy(DestroyExpr {
                expr: Box::new(self.optimize_expr(&destroy.expr)?),
                policy: destroy.policy.clone(),
                span: destroy.span,
            })),
            Expr::ReadRef(_) => Ok(expr.clone()),
            Expr::Claim(claim) => {
                Ok(Expr::Claim(ClaimExpr { receipt: Box::new(self.optimize_expr(&claim.receipt)?), span: claim.span }))
            }
            Expr::Settle(settle) => {
                Ok(Expr::Settle(SettleExpr { expr: Box::new(self.optimize_expr(&settle.expr)?), span: settle.span }))
            }
            Expr::CreateUnique(create) => Ok(Expr::CreateUnique(CreateUniqueExpr {
                target: create.target.clone(),
                ty: create.ty.clone(),
                type_args: create.type_args.clone(),
                fields: create
                    .fields
                    .iter()
                    .map(|(name, value)| Ok((name.clone(), self.optimize_expr(value)?)))
                    .collect::<Result<Vec<_>>>()?,
                lock: create.lock.as_ref().map(|value| self.optimize_expr(value)).transpose()?.map(Box::new),
                identity: create.identity.clone(),
                span: create.span,
            })),
            Expr::ReplaceUnique(replace) => Ok(Expr::ReplaceUnique(ReplaceUniqueExpr {
                expr: Box::new(self.optimize_expr(&replace.expr)?),
                ty: replace.ty.clone(),
                type_args: replace.type_args.clone(),
                fields: replace
                    .fields
                    .iter()
                    .map(|(name, value)| Ok((name.clone(), self.optimize_expr(value)?)))
                    .collect::<Result<Vec<_>>>()?,
                identity: replace.identity.clone(),
                span: replace.span,
            })),
            Expr::Assert(assert) => Ok(Expr::Assert(AssertExpr {
                condition: Box::new(self.optimize_expr(&assert.condition)?),
                message: Box::new(self.optimize_expr(&assert.message)?),
                span: assert.span,
            })),
            Expr::Require(require) => Ok(Expr::Require(RequireExpr {
                failure: require.failure.clone(),
                condition: Box::new(self.optimize_expr(&require.condition)?),
                message: require.message.as_ref().map(|message| self.optimize_expr(message)).transpose()?.map(Box::new),
                span: require.span,
            })),
            Expr::RequireBlock(require_block) => {
                let mut optimized = Vec::with_capacity(require_block.expressions.len());
                for expr in &require_block.expressions {
                    optimized.push(self.optimize_expr(expr)?);
                }
                Ok(Expr::RequireBlock(RequireBlockExpr { expressions: optimized, span: require_block.span }))
            }
            Expr::Preserve(preserve) => Ok(Expr::Preserve(preserve.clone())),
            Expr::ReplaceRelation(relation) => Ok(Expr::ReplaceRelation(relation.clone())),
            Expr::Block(stmts) => {
                let mut optimized = self.with_child_scope(|this| this.optimize_stmts(stmts))?;
                // Once all compiler captures fold away, retain the expression
                // itself for the second purity check. Source blocks keep their scope.
                if matches!(optimized.as_slice(), [Stmt::Expr(_)])
                    && crate::wire::captured_expressions(stmts).is_some()
                    && let Some(Stmt::Expr(value)) = optimized.pop()
                {
                    return Ok(value);
                }
                Ok(Expr::Block(optimized))
            }
            Expr::Tuple(items) => {
                let mut optimized = Vec::with_capacity(items.len());
                for item in items {
                    optimized.push(self.optimize_expr(item)?);
                }
                Ok(Expr::Tuple(optimized))
            }
            Expr::Array(items) => {
                let mut optimized = Vec::with_capacity(items.len());
                for item in items {
                    optimized.push(self.optimize_expr(item)?);
                }
                Ok(Expr::Array(optimized))
            }
            Expr::If(if_expr) => {
                let condition = self.optimize_expr(&if_expr.condition)?;
                let then_branch = self.optimize_expr(&if_expr.then_branch)?;
                let else_branch = self.optimize_expr(&if_expr.else_branch)?;
                if self.diagnostics.enabled(OptimizationPass::ConstantFolding)
                    && let Some(ConstValue::Bool(value)) = self.try_eval_const(&condition)
                {
                    return Ok(if value { then_branch } else { else_branch });
                }
                Ok(Expr::If(IfExpr {
                    condition: Box::new(condition),
                    then_branch: Box::new(then_branch),
                    else_branch: Box::new(else_branch),
                    span: if_expr.span,
                }))
            }
            Expr::Cast(cast) => {
                Ok(Expr::Cast(CastExpr { expr: Box::new(self.optimize_expr(&cast.expr)?), ty: cast.ty.clone(), span: cast.span }))
            }
            Expr::Range(range) => Ok(Expr::Range(RangeExpr {
                start: Box::new(self.optimize_expr(&range.start)?),
                end: Box::new(self.optimize_expr(&range.end)?),
                span: range.span,
            })),
            Expr::StructInit(init) => {
                let base = init.base.as_deref().map(|base| self.optimize_expr(base).map(Box::new)).transpose()?;
                let mut fields = Vec::with_capacity(init.fields.len());
                for (name, value) in &init.fields {
                    fields.push((name.clone(), self.optimize_expr(value)?));
                }
                Ok(Expr::StructInit(StructInitExpr {
                    ty: init.ty.clone(),
                    type_args: init.type_args.clone(),
                    base,
                    fields,
                    span: init.span,
                }))
            }
            Expr::Match(match_expr) => {
                let expr = self.optimize_expr(&match_expr.expr)?;
                let mut arms = Vec::with_capacity(match_expr.arms.len());
                for arm in &match_expr.arms {
                    let value = self.with_child_scope(|this| {
                        this.shadow_match_pattern(&arm.pattern);
                        this.optimize_expr(&arm.value)
                    })?;
                    arms.push(MatchArm { pattern: arm.pattern.clone(), value, span: arm.span });
                }
                Ok(Expr::Match(MatchExpr { expr: Box::new(expr), arms, span: match_expr.span }))
            }
            Expr::StdlibCall(_) => Ok(expr.clone()),
        }
    }

    fn optimize_assignment_target(&mut self, expr: &Expr) -> Result<Expr> {
        match expr {
            Expr::FieldAccess(field) => Ok(Expr::FieldAccess(FieldAccessExpr {
                expr: Box::new(self.optimize_assignment_target(&field.expr)?),
                field: field.field.clone(),
                span: field.span,
            })),
            Expr::Index(index) => Ok(Expr::Index(IndexExpr {
                expr: Box::new(self.optimize_assignment_target(&index.expr)?),
                index: Box::new(self.optimize_expr(&index.index)?),
                span: index.span,
            })),
            Expr::Unary(unary) if unary.op == UnaryOp::Deref => Ok(Expr::Unary(UnaryExpr {
                op: unary.op,
                expr: Box::new(self.optimize_assignment_target(&unary.expr)?),
                span: unary.span,
            })),
            _ => Ok(expr.clone()),
        }
    }

    fn try_eval_const(&self, expr: &Expr) -> Option<ConstValue> {
        if !self.diagnostics.enabled(OptimizationPass::ConstantFolding) {
            return None;
        }
        match expr {
            Expr::Integer(value) => Some(u64::try_from(*value).map(ConstValue::U64).unwrap_or(ConstValue::U128(*value))),
            Expr::Bool(value) => Some(ConstValue::Bool(*value)),
            Expr::String(value) => Some(ConstValue::String(value.clone())),
            Expr::ByteString(value) => Some(ConstValue::Bytes(value.clone())),
            _ => None,
        }
    }

    fn seed_top_level_constants(&mut self, module: &Module) {
        for item in &module.items {
            if let Item::Const(def) = item
                && let Some(value) = self.propagatable_const(&def.value, Some(&def.ty))
            {
                self.insert_const(&def.name, value);
            }
        }
    }

    fn seed_inline_functions(&mut self, module: &Module) {
        self.inline_functions.clear();
        // Candidates form an acyclic, module-local closure. A partial helper
        // may be specialized only for literal arguments and only when the
        // entire result becomes a literal. Its checked operations never move
        // into a caller's possibly narrower/wider contextual numeric type.
        loop {
            let mut changed = false;
            for item in &module.items {
                let Item::Function(function) = item else { continue };
                if self.inline_functions.contains_key(&function.name)
                    || !function.type_params.is_empty()
                    || function.params.iter().any(|param| param.is_mut || param.is_ref || param.is_read_ref)
                    || !matches!(function.return_type, Some(Type::U64 | Type::Bool))
                {
                    continue;
                }
                let Some(body) = inlineable_function_body(&function.body) else {
                    continue;
                };
                let params = function.params.iter().map(|param| param.name.clone()).collect::<Vec<_>>();
                if let [param] = function.params.as_slice()
                    && let Type::Array(element, len) = &param.ty
                    && **element == Type::U8
                    && function.return_type == Some(Type::U64)
                    && self.diagnostics.enabled(OptimizationPass::ConstantFolding)
                {
                    let mode = InlineMode::LiteralBytes(*len);
                    self.inline_functions.insert(function.name.clone(), InlineFunction { params, body, mode });
                    changed = true;
                    continue;
                }
                if function.params.iter().any(|param| !matches!(param.ty, Type::U64 | Type::Bool)) {
                    continue;
                }
                let captures = self.scopes[0]
                    .iter()
                    .filter(|(name, _)| !params.contains(name))
                    .filter_map(|(name, value)| value.clone().map(|value| (name.clone(), const_to_expr(value))))
                    .collect::<HashMap<_, _>>();
                let body = substitute_expr(&body, &captures);
                if !expr_is_closed_inline_candidate(&body, &params, &self.inline_functions) {
                    continue;
                }
                let constant_only =
                    !self.pure_functions.contains(&function.name) || !expr_is_pure_inlineable(&body, &self.pure_functions);
                if constant_only
                    && (function.return_type != Some(Type::U64) || function.params.iter().any(|param| param.ty != Type::U64))
                {
                    continue;
                }
                let mode = if constant_only { InlineMode::ConstantU64 } else { InlineMode::Total };
                self.inline_functions.insert(function.name.clone(), InlineFunction { params, body, mode });
                changed = true;
            }
            if !changed {
                break;
            }
        }
    }

    fn inline_call(&mut self, name: &str, args: &[Expr]) -> Result<Option<Expr>> {
        // A substituted body is walked again, so past the step budget a call
        // stays a call and the walk stays proportional to the module.
        if self.steps >= MAX_OPTIMIZER_STEPS {
            return Ok(None);
        }
        let Some(function) = self.inline_functions.get(name).cloned() else {
            return Ok(None);
        };
        // Substitution can discard an unused parameter or duplicate one. Both
        // would change evaluation of a deferred failure or an unresolved call.
        if function.params.len() != args.len() || args.iter().any(|arg| !expr_is_pure_inlineable(arg, &self.pure_functions)) {
            return Ok(None);
        }
        if let InlineMode::LiteralBytes(len) = function.mode {
            let [Expr::ByteString(bytes)] = args else { return Ok(None) };
            if bytes.len() != len {
                return Ok(None);
            }
            return Ok(fold_byte_reduction(&function.body, &function.params[0], bytes).map(|n| Expr::Integer(n.into())));
        }
        if function.mode == InlineMode::ConstantU64 {
            if args.iter().any(|arg| !matches!(self.try_eval_const(arg), Some(ConstValue::U64(_)))) {
                return Ok(None);
            }
            // Its parameters and result are declared `u64`, so no narrower or
            // signed context can wrap or trap: evaluate it in that width.
            // The generic fold below leaves such sums to typed lowering.
            if let Some(ConstValue::U64(value)) = self.fold_u64_body(&function, args) {
                return Ok(Some(Expr::Integer(u128::from(value))));
            }
        }
        let substitutions = function.params.into_iter().zip(args.iter().cloned()).collect::<HashMap<_, _>>();
        let substituted = substitute_expr(&function.body, &substitutions);
        let optimized = self.optimize_expr(&substituted)?;
        if function.mode == InlineMode::ConstantU64 && !matches!(self.try_eval_const(&optimized), Some(ConstValue::U64(_))) {
            return Ok(None);
        }
        Ok(Some(optimized))
    }

    /// A `u64` helper called with `u64` literals, evaluated as one `u64`
    /// expression. Closed bodies only name their parameters, literals, other
    /// such helpers and `if` on a literal condition; anything else is left to
    /// the caller's generic path. Each node costs a step like a visited one.
    fn fold_u64_body(&mut self, function: &InlineFunction, args: &[Expr]) -> Option<ConstValue> {
        let values = function
            .params
            .iter()
            .zip(args)
            .map(|(param, arg)| Some((param.clone(), self.try_eval_const(arg)?)))
            .collect::<Option<HashMap<_, _>>>()?;
        if values.values().any(|value| !matches!(value, ConstValue::U64(_))) {
            return None;
        }
        self.fold_u64_expression(&function.body, &values)
    }

    fn fold_u64_expression(&mut self, expr: &Expr, values: &HashMap<String, ConstValue>) -> Option<ConstValue> {
        self.steps += 1;
        if self.steps >= MAX_OPTIMIZER_STEPS {
            return None;
        }
        match expr {
            Expr::Integer(value) => u64::try_from(*value).ok().map(ConstValue::U64),
            Expr::Bool(value) => Some(ConstValue::Bool(*value)),
            Expr::Identifier(name) => values.get(name).cloned(),
            Expr::Unary(unary) if unary.op == UnaryOp::Not => match self.fold_u64_expression(&unary.expr, values)? {
                ConstValue::Bool(value) => Some(ConstValue::Bool(!value)),
                _ => None,
            },
            Expr::Binary(binary) => {
                let left = self.fold_u64_expression(&binary.left, values)?;
                let right = self.fold_u64_expression(&binary.right, values)?;
                fold_declared_u64(binary.op, &left, &right)
            }
            Expr::If(branch) => {
                let condition = self.fold_u64_expression(&branch.condition, values)?;
                match condition {
                    ConstValue::Bool(true) => self.fold_u64_expression(&branch.then_branch, values),
                    ConstValue::Bool(false) => self.fold_u64_expression(&branch.else_branch, values),
                    _ => None,
                }
            }
            Expr::Call(call) if call.type_args.is_empty() => {
                let Expr::Identifier(name) = call.func.as_ref() else { return None };
                let args = call
                    .args
                    .iter()
                    .map(|arg| self.fold_u64_expression(arg, values).map(const_to_expr))
                    .collect::<Option<Vec<_>>>()?;
                let inlined = self.inline_call(name, &args).ok()??;
                self.try_eval_const(&inlined)
            }
            _ => None,
        }
    }

    fn seed_pure_functions(&mut self, module: &Module) {
        self.pure_functions.clear();
        // The module-local optimizer has no imported callable body/effect
        // proof. Admit only the local call-graph closure of total bodies;
        // unknown, imported, recursive, and deferred calls retain evaluation.
        loop {
            let mut changed = false;
            for item in &module.items {
                let Item::Function(function) = item else { continue };
                if !self.pure_functions.contains(&function.name)
                    && function.params.iter().all(|param| !param.is_mut && !param.is_ref && !param.is_read_ref)
                    && function.body.iter().all(|stmt| stmt_is_pure_inlineable(stmt, &self.pure_functions))
                {
                    self.pure_functions.insert(function.name.clone());
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
    }

    fn insert_const(&mut self, name: &str, value: ConstValue) {
        if let Some(scope) = self.scopes.last_mut() {
            scope.insert(name.to_string(), Some(value));
        }
    }

    fn lookup_const(&self, name: &str) -> Option<ConstValue> {
        self.scopes.iter().rev().find_map(|scope| scope.get(name)).cloned().flatten()
    }

    fn propagatable_const(&self, expr: &Expr, ty: Option<&Type>) -> Option<ConstValue> {
        let value = self.try_eval_const(expr)?;
        // Replacing a typed local by an untyped literal must not erase its
        // width (notably a narrow shift's bound or signed interpretation).
        match (ty, &value) {
            (None, _)
            | (Some(Type::U64), ConstValue::U64(_))
            | (Some(Type::Bool), ConstValue::Bool(_))
            | (Some(Type::U128), ConstValue::U128(_)) => Some(value),
            _ => None,
        }
    }

    fn shadow_const(&mut self, name: &str) {
        self.scopes.last_mut().expect("optimizer scope").insert(name.to_string(), None);
    }

    fn shadow_binding_pattern(&mut self, pattern: &BindingPattern) {
        match pattern {
            BindingPattern::Name(name) => self.shadow_const(name),
            BindingPattern::Tuple(items) => items.iter().for_each(|item| self.shadow_binding_pattern(item)),
            BindingPattern::Wildcard => {}
            BindingPattern::Record(pattern) | BindingPattern::Required(pattern) => self.shadow_match_pattern(pattern),
        }
    }

    fn shadow_match_pattern(&mut self, pattern: &MatchPattern) {
        match pattern {
            MatchPattern::Binding(name) => self.shadow_const(name),
            MatchPattern::Tuple(items) | MatchPattern::Variant { fields: items, .. } | MatchPattern::Or(items) => {
                items.iter().for_each(|item| self.shadow_match_pattern(item));
            }
            MatchPattern::Struct { fields, .. } => fields.iter().for_each(|(_, item)| self.shadow_match_pattern(item)),
            MatchPattern::Integer(_) | MatchPattern::NegatedInteger(_) | MatchPattern::Wildcard => {}
        }
    }

    fn with_child_scope<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        self.scopes.push(HashMap::new());
        let result = f(self);
        self.scopes.pop();
        result
    }
}

fn inlineable_function_body(body: &[Stmt]) -> Option<Expr> {
    if let [Stmt::Expr(expr)] = body {
        return Some(expr.clone());
    }
    let (last, prefix) = body.split_last()?;
    let Stmt::Return(ReturnStmt { value: Some(final_value), .. }) = last else {
        return None;
    };
    let mut result = final_value.clone();
    for statement in prefix.iter().rev() {
        let Stmt::If(IfStmt { condition, then_branch, else_branch: None, span }) = statement else {
            return None;
        };
        let [Stmt::Return(ReturnStmt { value: Some(early_value), .. })] = then_branch.as_slice() else {
            return None;
        };
        result = Expr::If(IfExpr {
            condition: Box::new(condition.clone()),
            then_branch: Box::new(early_value.clone()),
            else_branch: Box::new(result),
            span: *span,
        });
    }
    Some(result)
}

fn expr_is_closed_inline_candidate(expr: &Expr, params: &[String], functions: &HashMap<String, InlineFunction>) -> bool {
    let closed = |expr: &Expr| expr_is_closed_inline_candidate(expr, params, functions);
    match expr {
        Expr::Integer(_) | Expr::Bool(_) => true,
        Expr::Identifier(name) => params.contains(name),
        Expr::Binary(binary) => closed(&binary.left) && closed(&binary.right),
        Expr::Unary(unary) => unary.op == UnaryOp::Not && closed(&unary.expr),
        Expr::If(branch) => closed(&branch.condition) && closed(&branch.then_branch) && closed(&branch.else_branch),
        Expr::Call(call) => {
            call.type_args.is_empty()
                && matches!(call.func.as_ref(), Expr::Identifier(name) if functions.contains_key(name))
                && call.args.iter().all(closed)
        }
        // Substitution does not implement alpha-renaming or local type
        // inference. Binding scopes, schema operations and casts stay calls.
        _ => false,
    }
}

// Evaluate the entire helper in its declared width. Do not substitute an
// untyped integer for an intermediate byte, or erase a checked failure.
fn fold_byte_reduction(expr: &Expr, param: &str, bytes: &[u8]) -> Option<u64> {
    match expr {
        Expr::Integer(n) => u64::try_from(*n).ok(),
        Expr::Cast(cast) if cast.ty == Type::U64 => {
            let Expr::Index(read) = cast.expr.as_ref() else { return None };
            let Expr::Identifier(name) = read.expr.as_ref() else { return None };
            let Expr::Integer(index) = read.index.as_ref() else { return None };
            if name != param {
                return None;
            }
            bytes.get(usize::try_from(*index).ok()?).copied().map(u64::from)
        }
        Expr::Binary(binary) => {
            let left = fold_byte_reduction(&binary.left, param, bytes)?;
            let right = fold_byte_reduction(&binary.right, param, bytes)?;
            Some(fold_u64_width(binary.op, left, right)?)
        }
        _ => None,
    }
}

/// Integer widths an untyped literal may take, with the signed one marked.
/// Every narrower or signed context can wrap or trap where u64 does not.
const LITERAL_CONTEXTS: [(u32, bool); 6] = [(8, false), (16, false), (32, false), (32, true), (64, false), (128, false)];

fn literal_fits(value: u128, width: u32, signed: bool) -> bool {
    if width == 128 {
        return !signed;
    }
    let limit = 1u128 << (if signed { width - 1 } else { width });
    value < limit
}

/// Arithmetic on two untyped literals in their exact u64 width. Used only
/// where the width is already known, such as a helper reduced in its declared
/// u64 type.
fn fold_u64_width(op: BinaryOp, left: u64, right: u64) -> Option<u64> {
    match op {
        BinaryOp::Add => left.checked_add(right),
        BinaryOp::Sub => left.checked_sub(right),
        BinaryOp::Mul => left.checked_mul(right),
        BinaryOp::Div => (right != 0).then(|| left / right),
        BinaryOp::Mod => (right != 0).then(|| left % right),
        BinaryOp::BitAnd => Some(left & right),
        BinaryOp::BitOr => Some(left | right),
        BinaryOp::BitXor => Some(left ^ right),
        BinaryOp::Shl if right < 64 && left <= (u64::MAX >> right) => Some(left << right),
        BinaryOp::Shr if right < 64 => Some(left >> right),
        _ => None,
    }
}

/// Arithmetic on two untyped integer literals, which runs before contextual
/// type inference. Fold only when every integer type the literals could take
/// evaluates to the same value without wrapping or trapping: a narrower or
/// signed context wraps, and a shift may exceed that width. Otherwise the
/// original expression stays for typed lowering, which keeps the trap or the
/// wrapped value. A result above u64 is likewise left to typed lowering,
/// where the same literals may be a checked u128 expression.
fn fold_untyped_literals(op: BinaryOp, left: u64, right: u64) -> Option<u64> {
    // The exact result; arithmetic that cannot be represented exactly is
    // left to typed lowering.
    let exact: u128 = match op {
        BinaryOp::Add => (left as u128).checked_add(right as u128)?,
        BinaryOp::Sub => (left as u128).checked_sub(right as u128)?,
        BinaryOp::Mul => (left as u128).checked_mul(right as u128)?,
        BinaryOp::Div if right != 0 => (left as u128) / (right as u128),
        BinaryOp::Mod if right != 0 => (left as u128) % (right as u128),
        BinaryOp::BitAnd => u128::from(left & right),
        BinaryOp::BitOr => u128::from(left | right),
        BinaryOp::BitXor => u128::from(left ^ right),
        BinaryOp::Shl if right < 128 => (left as u128).checked_shl(u32::try_from(right).ok()?)?,
        BinaryOp::Shr if right < 128 => (left as u128) >> right,
        _ => return None,
    };
    for (width, signed) in LITERAL_CONTEXTS {
        if literal_fits(u128::from(left), width, signed) && literal_fits(u128::from(right), width, signed) {
            // A type the surrounding expression may give these literals: a
            // shift traps at its width, and anything else wraps or overflows.
            let traps = matches!(op, BinaryOp::Shl | BinaryOp::Shr) && right >= u64::from(width);
            if traps || !literal_fits(exact, width, signed) {
                return None;
            }
        }
    }
    u64::try_from(exact).ok()
}

/// One operator of a closed expression whose integer operands are declared
/// `u64`. Checked arithmetic stays unfolded where it would wrap or trap.
fn fold_declared_u64(op: BinaryOp, left: &ConstValue, right: &ConstValue) -> Option<ConstValue> {
    use ConstValue::*;
    match (left, right) {
        (U64(left), U64(right)) => match op {
            BinaryOp::Eq => Some(Bool(left == right)),
            BinaryOp::Ne => Some(Bool(left != right)),
            BinaryOp::Lt => Some(Bool(left < right)),
            BinaryOp::Le => Some(Bool(left <= right)),
            BinaryOp::Gt => Some(Bool(left > right)),
            BinaryOp::Ge => Some(Bool(left >= right)),
            _ => fold_u64_width(op, *left, *right).map(U64),
        },
        (Bool(left), Bool(right)) => match op {
            BinaryOp::And => Some(Bool(*left && *right)),
            BinaryOp::Or => Some(Bool(*left || *right)),
            BinaryOp::Eq => Some(Bool(left == right)),
            BinaryOp::Ne => Some(Bool(left != right)),
            _ => None,
        },
        _ => None,
    }
}

fn fold_binary(op: BinaryOp, left: &ConstValue, right: &ConstValue) -> Option<ConstValue> {
    use ConstValue::*;

    match (op, left, right) {
        (
            BinaryOp::Add
            | BinaryOp::Sub
            | BinaryOp::Mul
            | BinaryOp::Div
            | BinaryOp::Mod
            | BinaryOp::Shl
            | BinaryOp::Shr
            | BinaryOp::BitAnd
            | BinaryOp::BitOr
            | BinaryOp::BitXor,
            U64(left),
            U64(right),
        ) => fold_untyped_literals(op, *left, *right).map(U64),
        // Both operands are non-negative in every type that can hold them, so
        // a comparison does not depend on the width or signedness.
        (BinaryOp::Eq, U64(left), U64(right)) => Some(Bool(left == right)),
        (BinaryOp::Ne, U64(left), U64(right)) => Some(Bool(left != right)),
        (BinaryOp::Lt, U64(left), U64(right)) => Some(Bool(left < right)),
        (BinaryOp::Le, U64(left), U64(right)) => Some(Bool(left <= right)),
        (BinaryOp::Gt, U64(left), U64(right)) => Some(Bool(left > right)),
        (BinaryOp::Ge, U64(left), U64(right)) => Some(Bool(left >= right)),
        // Runtime u128 arithmetic traps on overflow.  Folding must preserve
        // that behavior instead of replacing the expression with a wrapped
        // constant that can pass production code generation.
        (BinaryOp::Add, U128(left), U128(right)) => left.checked_add(*right).map(U128),
        (BinaryOp::Sub, U128(left), U128(right)) => left.checked_sub(*right).map(U128),
        (BinaryOp::Mul, U128(left), U128(right)) => left.checked_mul(*right).map(U128),
        (BinaryOp::Div, U128(_), U128(0)) | (BinaryOp::Mod, U128(_), U128(0)) => None,
        (BinaryOp::Div, U128(left), U128(right)) => Some(U128(left / right)),
        (BinaryOp::Mod, U128(left), U128(right)) => Some(U128(left % right)),
        (BinaryOp::Eq, U128(left), U128(right)) => Some(Bool(left == right)),
        (BinaryOp::Ne, U128(left), U128(right)) => Some(Bool(left != right)),
        (BinaryOp::Lt, U128(left), U128(right)) => Some(Bool(left < right)),
        (BinaryOp::Le, U128(left), U128(right)) => Some(Bool(left <= right)),
        (BinaryOp::Gt, U128(left), U128(right)) => Some(Bool(left > right)),
        (BinaryOp::Ge, U128(left), U128(right)) => Some(Bool(left >= right)),
        (BinaryOp::BitAnd, U128(left), U128(right)) => Some(U128(left & right)),
        (BinaryOp::BitOr, U128(left), U128(right)) => Some(U128(left | right)),
        (BinaryOp::BitXor, U128(left), U128(right)) => Some(U128(left ^ right)),
        (BinaryOp::Shl, U128(left), U64(right)) if *right < 128 => Some(U128(left << right)),
        (BinaryOp::Shr, U128(left), U64(right)) if *right < 128 => Some(U128(left >> right)),
        (BinaryOp::And, Bool(left), Bool(right)) => Some(Bool(*left && *right)),
        (BinaryOp::Or, Bool(left), Bool(right)) => Some(Bool(*left || *right)),
        (BinaryOp::Eq, Bool(left), Bool(right)) => Some(Bool(left == right)),
        (BinaryOp::Ne, Bool(left), Bool(right)) => Some(Bool(left != right)),
        (BinaryOp::Eq, String(left), String(right)) => Some(Bool(left == right)),
        (BinaryOp::Ne, String(left), String(right)) => Some(Bool(left != right)),
        (BinaryOp::Eq, Bytes(left), Bytes(right)) => Some(Bool(left == right)),
        (BinaryOp::Ne, Bytes(left), Bytes(right)) => Some(Bool(left != right)),
        _ => None,
    }
}

fn fold_unary(op: UnaryOp, value: &ConstValue) -> Option<ConstValue> {
    match (op, value) {
        (UnaryOp::Not, ConstValue::Bool(value)) => Some(ConstValue::Bool(!value)),
        // Unsigned negation is checked 0 - value in the backend on every
        // width. Only zero has a successful result; every nonzero value must
        // retain its failure instead of folding to its two's complement.
        (UnaryOp::Neg, ConstValue::U64(value)) => (*value == 0).then_some(ConstValue::U64(0)),
        (UnaryOp::Neg, ConstValue::U128(value)) => value.checked_neg().map(ConstValue::U128),
        _ => None,
    }
}

fn simplify_binary(op: BinaryOp, left: &Expr, right: &Expr) -> Option<Expr> {
    match (op, left, right) {
        (BinaryOp::Add, _, Expr::Integer(0))
        | (BinaryOp::Sub, _, Expr::Integer(0))
        | (BinaryOp::Mul, _, Expr::Integer(1))
        | (BinaryOp::Div, _, Expr::Integer(1)) => Some(left.clone()),
        (BinaryOp::Add, Expr::Integer(0), _) | (BinaryOp::Mul, Expr::Integer(1), _) => Some(right.clone()),
        _ => None,
    }
}

fn const_to_expr(value: ConstValue) -> Expr {
    match value {
        ConstValue::U64(value) => Expr::Integer(value.into()),
        ConstValue::U128(value) => Expr::Integer(value),
        ConstValue::Bool(value) => Expr::Bool(value),
        ConstValue::String(value) => Expr::String(value),
        ConstValue::Bytes(value) => Expr::ByteString(value),
    }
}

fn eliminate_unused_functions(module: &mut Module) {
    let mut reachable = HashSet::new();
    let mut pending = Vec::new();
    for item in &module.items {
        match item {
            Item::Action(action) => collect_call_names_from_stmts(&action.body, &mut pending),
            Item::Lock(lock) => collect_call_names_from_stmts(&lock.body, &mut pending),
            Item::Resource(resource) => collect_call_names_from_validity(resource.validity.as_ref(), &mut pending),
            Item::Struct(struct_def) => collect_call_names_from_validity(struct_def.validity.as_ref(), &mut pending),
            _ => {}
        }
    }

    let local_prefix = format!("{}::", module.name);
    while let Some(name) = pending.pop() {
        let name = name.strip_prefix(&local_prefix).unwrap_or(&name).to_string();
        if !reachable.insert(name.clone()) {
            continue;
        }
        if let Some(function) = module.items.iter().find_map(|item| match item {
            Item::Function(function) if function.name == name => Some(function),
            _ => None,
        }) {
            collect_call_names_from_stmts(&function.body, &mut pending);
        }
    }

    module.items.retain(|item| match item {
        Item::Function(function) => reachable.contains(&function.name),
        _ => true,
    });
}

fn collect_call_names_from_validity(validity: Option<&ValidityBlock>, names: &mut Vec<String>) {
    if let Some(validity) = validity {
        for predicate in &validity.predicates {
            collect_call_names_from_expr(predicate, names);
        }
    }
}

fn eliminate_unused_lets(stmts: Vec<Stmt>, pure_functions: &HashSet<String>) -> Vec<Stmt> {
    let mut used = HashSet::new();
    for stmt in &stmts {
        collect_used_names_from_stmt(stmt, &mut used);
    }

    stmts.into_iter().filter(|stmt| keep_used_statement(stmt, &used, pure_functions)).collect()
}

fn keep_used_statement(stmt: &Stmt, used: &HashSet<String>, pure_functions: &HashSet<String>) -> bool {
    match stmt {
        Stmt::Let(let_stmt) if !let_stmt.is_mut && expr_is_pure_inlineable(&let_stmt.value, pure_functions) => {
            match &let_stmt.pattern {
                BindingPattern::Name(name) => used.contains(name),
                BindingPattern::Wildcard => false,
                BindingPattern::Tuple(_) | BindingPattern::Record(_) | BindingPattern::Required(_) => true,
            }
        }
        _ => true,
    }
}

fn collect_call_names_from_stmts(stmts: &[Stmt], names: &mut Vec<String>) {
    for stmt in stmts {
        collect_call_names_from_stmt(stmt, names);
    }
}

fn collect_call_names_from_stmt(stmt: &Stmt, names: &mut Vec<String>) {
    match stmt {
        Stmt::Lifecycle(value) => {
            for expression in value.value_exprs() {
                collect_call_names_from_expr(expression, names);
            }
        }
        Stmt::Let(let_stmt) => collect_call_names_from_expr(&let_stmt.value, names),
        Stmt::Expr(expr) | Stmt::Discard(expr) | Stmt::Return(ReturnStmt { value: Some(expr), .. }) => {
            collect_call_names_from_expr(expr, names)
        }
        Stmt::Return(ReturnStmt { value: None, .. }) => {}
        Stmt::Break(_) | Stmt::Continue(_) => {}
        Stmt::If(if_stmt) => {
            collect_call_names_from_expr(&if_stmt.condition, names);
            collect_call_names_from_stmts(&if_stmt.then_branch, names);
            if let Some(branch) = &if_stmt.else_branch {
                collect_call_names_from_stmts(branch, names);
            }
        }
        Stmt::For(for_stmt) => {
            collect_call_names_from_expr(&for_stmt.iterable, names);
            collect_call_names_from_stmts(&for_stmt.body, names);
        }
        Stmt::While(while_stmt) => {
            collect_call_names_from_expr(&while_stmt.condition, names);
            collect_call_names_from_stmts(&while_stmt.body, names);
        }
        Stmt::Borrow(borrow_stmt) => collect_call_names_from_stmts(&borrow_stmt.body, names),
    }
}

fn collect_call_names_from_expr(expr: &Expr, names: &mut Vec<String>) {
    match expr {
        Expr::Call(call) => {
            if let Expr::Identifier(name) = call.func.as_ref() {
                names.push(name.clone());
            }
            collect_call_names_from_expr(&call.func, names);
            for arg in &call.args {
                collect_call_names_from_expr(arg, names);
            }
        }
        _ => walk_expr_children_for_calls(expr, names),
    }
}

fn walk_expr_children_for_calls(expr: &Expr, names: &mut Vec<String>) {
    match expr {
        Expr::ReplaceRelation(relation) => {
            for value in relation.value_exprs() {
                collect_call_names_from_expr(value, names);
            }
        }
        Expr::Assign(assign) => {
            collect_call_names_from_expr(&assign.target, names);
            collect_call_names_from_expr(&assign.value, names);
        }
        Expr::Binary(binary) => {
            collect_call_names_from_expr(&binary.left, names);
            collect_call_names_from_expr(&binary.right, names);
        }
        Expr::Unary(unary) => collect_call_names_from_expr(&unary.expr, names),
        Expr::FieldAccess(field) => collect_call_names_from_expr(&field.expr, names),
        Expr::Index(index) => {
            collect_call_names_from_expr(&index.expr, names);
            collect_call_names_from_expr(&index.index, names);
        }
        Expr::Create(create) => {
            for (_, value) in &create.fields {
                collect_call_names_from_expr(value, names);
            }
            if let Some(lock) = &create.lock {
                collect_call_names_from_expr(lock, names);
            }
        }
        Expr::Consume(consume) => collect_call_names_from_expr(&consume.expr, names),
        Expr::Destroy(destroy) => collect_call_names_from_expr(&destroy.expr, names),
        Expr::ReadRef(_) => {}
        Expr::Claim(claim) => collect_call_names_from_expr(&claim.receipt, names),
        Expr::Settle(settle) => collect_call_names_from_expr(&settle.expr, names),
        Expr::CreateUnique(value) => {
            for (_, field) in &value.fields {
                collect_call_names_from_expr(field, names);
            }
            if let Some(lock) = &value.lock {
                collect_call_names_from_expr(lock, names);
            }
        }
        Expr::ReplaceUnique(value) => {
            collect_call_names_from_expr(&value.expr, names);
            for (_, field) in &value.fields {
                collect_call_names_from_expr(field, names);
            }
        }
        Expr::Assert(assert) => {
            collect_call_names_from_expr(&assert.condition, names);
            collect_call_names_from_expr(&assert.message, names);
        }
        Expr::Require(require) => {
            collect_call_names_from_expr(&require.condition, names);
            if let Some(message) = &require.message {
                collect_call_names_from_expr(message, names);
            }
        }
        Expr::RequireBlock(require_block) => {
            for expr in &require_block.expressions {
                collect_call_names_from_expr(expr, names);
            }
        }
        Expr::Preserve(_) => {}
        Expr::Block(stmts) => collect_call_names_from_stmts(stmts, names),
        Expr::Tuple(items) | Expr::Array(items) => {
            for item in items {
                collect_call_names_from_expr(item, names);
            }
        }
        Expr::If(if_expr) => {
            collect_call_names_from_expr(&if_expr.condition, names);
            collect_call_names_from_expr(&if_expr.then_branch, names);
            collect_call_names_from_expr(&if_expr.else_branch, names);
        }
        Expr::Cast(cast) => collect_call_names_from_expr(&cast.expr, names),
        Expr::Range(range) => {
            collect_call_names_from_expr(&range.start, names);
            collect_call_names_from_expr(&range.end, names);
        }
        Expr::StructInit(init) => {
            for value in init.value_exprs() {
                collect_call_names_from_expr(value, names);
            }
        }
        Expr::Match(match_expr) => {
            collect_call_names_from_expr(&match_expr.expr, names);
            for arm in &match_expr.arms {
                collect_call_names_from_expr(&arm.value, names);
            }
        }
        Expr::Integer(_)
        | Expr::Bool(_)
        | Expr::String(_)
        | Expr::ByteString(_)
        | Expr::Identifier(_)
        | Expr::Call(_)
        | Expr::StdlibCall(_) => {}
    }
}

pub(crate) fn collect_used_names_from_stmt(stmt: &Stmt, names: &mut HashSet<String>) {
    match stmt {
        Stmt::Lifecycle(value) => {
            names.extend(value.input_bindings().iter().chain(value.output_bindings()).cloned());
            for expression in value.value_exprs() {
                collect_used_names_from_expr(expression, names);
            }
        }
        Stmt::Let(let_stmt) => collect_used_names_from_expr(&let_stmt.value, names),
        Stmt::Expr(expr) | Stmt::Discard(expr) | Stmt::Return(ReturnStmt { value: Some(expr), .. }) => {
            collect_used_names_from_expr(expr, names)
        }
        Stmt::Return(ReturnStmt { value: None, .. }) => {}
        Stmt::Break(_) | Stmt::Continue(_) => {}
        Stmt::If(if_stmt) => {
            collect_used_names_from_expr(&if_stmt.condition, names);
            for stmt in &if_stmt.then_branch {
                collect_used_names_from_stmt(stmt, names);
            }
            if let Some(branch) = &if_stmt.else_branch {
                for stmt in branch {
                    collect_used_names_from_stmt(stmt, names);
                }
            }
        }
        Stmt::For(for_stmt) => {
            collect_used_names_from_expr(&for_stmt.iterable, names);
            for stmt in &for_stmt.body {
                collect_used_names_from_stmt(stmt, names);
            }
        }
        Stmt::While(while_stmt) => {
            collect_used_names_from_expr(&while_stmt.condition, names);
            for stmt in &while_stmt.body {
                collect_used_names_from_stmt(stmt, names);
            }
        }
        Stmt::Borrow(borrow_stmt) => {
            names.insert(borrow_stmt.root.clone());
            for stmt in &borrow_stmt.body {
                collect_used_names_from_stmt(stmt, names);
            }
        }
    }
}

fn collect_used_names_from_expr(expr: &Expr, names: &mut HashSet<String>) {
    if let Expr::Identifier(name) = expr {
        names.insert(name.clone());
        return;
    }
    collect_names_by_walking_expr(expr, names);
}

fn collect_names_by_walking_expr(expr: &Expr, names: &mut HashSet<String>) {
    match expr {
        Expr::ReplaceRelation(relation) => {
            names.insert(relation.before.clone());
            names.insert(relation.after.clone());
            for value in relation.value_exprs() {
                collect_names_by_walking_expr(value, names);
            }
        }
        Expr::Identifier(name) => {
            names.insert(name.clone());
        }
        Expr::Assign(assign) => {
            collect_names_by_walking_expr(&assign.target, names);
            collect_names_by_walking_expr(&assign.value, names);
        }
        Expr::Binary(binary) => {
            collect_names_by_walking_expr(&binary.left, names);
            collect_names_by_walking_expr(&binary.right, names);
        }
        Expr::Unary(unary) => collect_names_by_walking_expr(&unary.expr, names),
        Expr::Call(call) => {
            collect_names_by_walking_expr(&call.func, names);
            for arg in &call.args {
                collect_names_by_walking_expr(arg, names);
            }
        }
        Expr::FieldAccess(field) => collect_names_by_walking_expr(&field.expr, names),
        Expr::Index(index) => {
            collect_names_by_walking_expr(&index.expr, names);
            collect_names_by_walking_expr(&index.index, names);
        }
        Expr::Create(create) => {
            for (_, value) in &create.fields {
                collect_names_by_walking_expr(value, names);
            }
            if let Some(lock) = &create.lock {
                collect_names_by_walking_expr(lock, names);
            }
        }
        Expr::Consume(consume) => collect_names_by_walking_expr(&consume.expr, names),
        Expr::Destroy(destroy) => collect_names_by_walking_expr(&destroy.expr, names),
        Expr::ReadRef(_) => {}
        Expr::Claim(claim) => collect_names_by_walking_expr(&claim.receipt, names),
        Expr::Settle(settle) => collect_names_by_walking_expr(&settle.expr, names),
        Expr::CreateUnique(value) => {
            for (_, field) in &value.fields {
                collect_names_by_walking_expr(field, names);
            }
            if let Some(lock) = &value.lock {
                collect_names_by_walking_expr(lock, names);
            }
        }
        Expr::ReplaceUnique(value) => {
            collect_names_by_walking_expr(&value.expr, names);
            for (_, field) in &value.fields {
                collect_names_by_walking_expr(field, names);
            }
        }
        Expr::Assert(assert) => {
            collect_names_by_walking_expr(&assert.condition, names);
            collect_names_by_walking_expr(&assert.message, names);
        }
        Expr::Require(require) => {
            collect_names_by_walking_expr(&require.condition, names);
            if let Some(message) = &require.message {
                collect_names_by_walking_expr(message, names);
            }
        }
        Expr::Block(stmts) => {
            for stmt in stmts {
                collect_used_names_from_stmt(stmt, names);
            }
        }
        Expr::Tuple(items) | Expr::Array(items) => {
            for item in items {
                collect_names_by_walking_expr(item, names);
            }
        }
        Expr::If(if_expr) => {
            collect_names_by_walking_expr(&if_expr.condition, names);
            collect_names_by_walking_expr(&if_expr.then_branch, names);
            collect_names_by_walking_expr(&if_expr.else_branch, names);
        }
        Expr::Cast(cast) => collect_names_by_walking_expr(&cast.expr, names),
        Expr::Range(range) => {
            collect_names_by_walking_expr(&range.start, names);
            collect_names_by_walking_expr(&range.end, names);
        }
        Expr::StructInit(init) => {
            for value in init.value_exprs() {
                collect_names_by_walking_expr(value, names);
            }
        }
        Expr::Match(match_expr) => {
            collect_names_by_walking_expr(&match_expr.expr, names);
            for arm in &match_expr.arms {
                collect_names_by_walking_expr(&arm.value, names);
            }
        }
        Expr::RequireBlock(require_block) => {
            for expr in &require_block.expressions {
                collect_names_by_walking_expr(expr, names);
            }
        }
        Expr::Preserve(preserve) => {
            names.insert(preserve.input_name.clone());
            names.insert(preserve.output_name.clone());
        }
        Expr::StdlibCall(call) => {
            for arg in &call.args {
                collect_names_by_walking_expr(arg, names);
            }
        }
        Expr::Integer(_) | Expr::Bool(_) | Expr::String(_) | Expr::ByteString(_) => {}
    }
}

fn expr_is_pure_inlineable(expr: &Expr, pure_functions: &HashSet<String>) -> bool {
    // This is stronger than "no mutation": every admitted evaluation must be
    // safe to discard or duplicate. Checked arithmetic, schema decoding and
    // bounds/conversion checks remain observable even when their value is not.
    let pure = |expr: &Expr| expr_is_pure_inlineable(expr, pure_functions);
    match expr {
        Expr::Integer(_) | Expr::Bool(_) | Expr::String(_) | Expr::ByteString(_) | Expr::Identifier(_) => true,
        // A relation consumes its predecessor and binds its successor; it is
        // never pure-inlineable even when its value is discarded.
        Expr::ReplaceRelation(_) => false,
        Expr::Binary(binary) => {
            matches!(
                binary.op,
                BinaryOp::Lt
                    | BinaryOp::Le
                    | BinaryOp::Gt
                    | BinaryOp::Ge
                    | BinaryOp::And
                    | BinaryOp::Or
                    | BinaryOp::BitAnd
                    | BinaryOp::BitOr
                    | BinaryOp::BitXor
            ) && pure(&binary.left)
                && pure(&binary.right)
        }
        Expr::Unary(unary) => unary.op == UnaryOp::Not && pure(&unary.expr),
        Expr::Call(call) => {
            matches!(call.func.as_ref(), Expr::Identifier(name)
                if crate::ir::IrDeferredRuntimeFeature::from_source_name(name).is_none() && pure_functions.contains(name))
                && call.args.iter().all(pure)
        }
        Expr::Tuple(items) | Expr::Array(items) => items.iter().all(pure),
        Expr::If(if_expr) => pure(&if_expr.condition) && pure(&if_expr.then_branch) && pure(&if_expr.else_branch),
        Expr::FieldAccess(_)
        | Expr::Index(_)
        | Expr::Cast(_)
        | Expr::Range(_)
        | Expr::StructInit(_)
        | Expr::Block(_)
        | Expr::Match(_)
        | Expr::Assign(_)
        | Expr::Create(_)
        | Expr::Consume(_)
        | Expr::Destroy(_)
        | Expr::ReadRef(_)
        | Expr::Claim(_)
        | Expr::Settle(_)
        | Expr::CreateUnique(_)
        | Expr::ReplaceUnique(_)
        | Expr::Assert(_)
        | Expr::Require(_)
        | Expr::RequireBlock(_)
        | Expr::Preserve(_)
        | Expr::StdlibCall(_) => false,
    }
}

fn stmt_is_pure_inlineable(stmt: &Stmt, pure_functions: &HashSet<String>) -> bool {
    let pure = |expr: &Expr| expr_is_pure_inlineable(expr, pure_functions);
    match stmt {
        Stmt::Lifecycle(_) => false,
        Stmt::Let(let_stmt) => !let_stmt.is_mut && pure(&let_stmt.value),
        Stmt::Expr(expr) | Stmt::Discard(expr) | Stmt::Return(ReturnStmt { value: Some(expr), .. }) => pure(expr),
        Stmt::Return(ReturnStmt { value: None, .. }) => true,
        Stmt::If(if_stmt) => {
            pure(&if_stmt.condition)
                && if_stmt.then_branch.iter().all(|stmt| stmt_is_pure_inlineable(stmt, pure_functions))
                && if_stmt
                    .else_branch
                    .as_ref()
                    .is_none_or(|branch| branch.iter().all(|stmt| stmt_is_pure_inlineable(stmt, pure_functions)))
        }
        Stmt::For(_) | Stmt::While(_) | Stmt::Break(_) | Stmt::Continue(_) | Stmt::Borrow(_) => false,
    }
}

fn substitute_expr(expr: &Expr, substitutions: &HashMap<String, Expr>) -> Expr {
    match expr {
        Expr::Identifier(name) => substitutions.get(name).cloned().unwrap_or_else(|| expr.clone()),
        Expr::Assign(assign) => Expr::Assign(AssignExpr {
            target: Box::new(substitute_expr(&assign.target, substitutions)),
            op: assign.op,
            value: Box::new(substitute_expr(&assign.value, substitutions)),
            span: assign.span,
        }),
        Expr::Binary(binary) => Expr::Binary(BinaryExpr {
            op: binary.op,
            left: Box::new(substitute_expr(&binary.left, substitutions)),
            right: Box::new(substitute_expr(&binary.right, substitutions)),
            span: binary.span,
        }),
        Expr::Unary(unary) => {
            Expr::Unary(UnaryExpr { op: unary.op, expr: Box::new(substitute_expr(&unary.expr, substitutions)), span: unary.span })
        }
        Expr::Call(call) => Expr::Call(CallExpr {
            func: Box::new(substitute_expr(&call.func, substitutions)),
            type_args: call.type_args.clone(),
            args: call.args.iter().map(|arg| substitute_expr(arg, substitutions)).collect(),
            arg_spans: call.arg_spans.clone(),
            arg_labels: call.arg_labels.clone(),
            span: call.span,
        }),
        Expr::FieldAccess(field) => Expr::FieldAccess(FieldAccessExpr {
            expr: Box::new(substitute_expr(&field.expr, substitutions)),
            field: field.field.clone(),
            span: field.span,
        }),
        Expr::Index(index) => Expr::Index(IndexExpr {
            expr: Box::new(substitute_expr(&index.expr, substitutions)),
            index: Box::new(substitute_expr(&index.index, substitutions)),
            span: index.span,
        }),
        Expr::Tuple(items) => Expr::Tuple(items.iter().map(|item| substitute_expr(item, substitutions)).collect()),
        Expr::Array(items) => Expr::Array(items.iter().map(|item| substitute_expr(item, substitutions)).collect()),
        Expr::If(if_expr) => Expr::If(IfExpr {
            condition: Box::new(substitute_expr(&if_expr.condition, substitutions)),
            then_branch: Box::new(substitute_expr(&if_expr.then_branch, substitutions)),
            else_branch: Box::new(substitute_expr(&if_expr.else_branch, substitutions)),
            span: if_expr.span,
        }),
        Expr::Cast(cast) => {
            Expr::Cast(CastExpr { expr: Box::new(substitute_expr(&cast.expr, substitutions)), ty: cast.ty.clone(), span: cast.span })
        }
        Expr::Range(range) => Expr::Range(RangeExpr {
            start: Box::new(substitute_expr(&range.start, substitutions)),
            end: Box::new(substitute_expr(&range.end, substitutions)),
            span: range.span,
        }),
        Expr::StructInit(init) => Expr::StructInit(StructInitExpr {
            ty: init.ty.clone(),
            type_args: init.type_args.clone(),
            base: init.base.as_deref().map(|base| Box::new(substitute_expr(base, substitutions))),
            fields: init.fields.iter().map(|(name, value)| (name.clone(), substitute_expr(value, substitutions))).collect(),
            span: init.span,
        }),
        Expr::Match(match_expr) => Expr::Match(MatchExpr {
            expr: Box::new(substitute_expr(&match_expr.expr, substitutions)),
            arms: match_expr
                .arms
                .iter()
                .map(|arm| MatchArm {
                    pattern: arm.pattern.clone(),
                    value: substitute_expr(&arm.value, substitutions),
                    span: arm.span,
                })
                .collect(),
            span: match_expr.span,
        }),
        Expr::Require(require) => Expr::Require(RequireExpr {
            failure: require.failure.clone(),
            condition: Box::new(substitute_expr(&require.condition, substitutions)),
            message: require.message.as_ref().map(|message| Box::new(substitute_expr(message, substitutions))),
            span: require.span,
        }),
        Expr::RequireBlock(require_block) => Expr::RequireBlock(RequireBlockExpr {
            expressions: require_block.expressions.iter().map(|e| substitute_expr(e, substitutions)).collect(),
            span: require_block.span,
        }),
        Expr::Preserve(preserve) => Expr::Preserve(PreserveExpr {
            output_name: preserve.output_name.clone(),
            input_name: preserve.input_name.clone(),
            fields: preserve.fields.clone(),
            span: preserve.span,
        }),
        Expr::ReplaceRelation(relation) => {
            let lock = match &relation.lock {
                ReplaceLockTreatment::Same => ReplaceLockTreatment::Same,
                ReplaceLockTreatment::Exact(lock) => ReplaceLockTreatment::Exact(Box::new(substitute_expr(lock, substitutions))),
                ReplaceLockTreatment::ExactHash(lock) => {
                    ReplaceLockTreatment::ExactHash(Box::new(substitute_expr(lock, substitutions)))
                }
            };
            let data = match &relation.data {
                ReplaceDataTreatment::Fields(treatments) => ReplaceDataTreatment::Fields(
                    treatments
                        .iter()
                        .map(|treatment| match treatment {
                            ReplaceFieldTreatment::Same(field) => ReplaceFieldTreatment::Same(field.clone()),
                            ReplaceFieldTreatment::Assign(field, value) => {
                                ReplaceFieldTreatment::Assign(field.clone(), substitute_expr(value, substitutions))
                            }
                        })
                        .collect(),
                ),
                ReplaceDataTreatment::SameExcept(assigned) => ReplaceDataTreatment::SameExcept(
                    assigned.iter().map(|(field, value)| (field.clone(), substitute_expr(value, substitutions))).collect(),
                ),
            };
            Expr::ReplaceRelation(ReplaceRelation {
                before: relation.before.clone(),
                after: relation.after.clone(),
                data,
                lock,
                capacity: relation.capacity,
                type_script: relation.type_script,
                span: relation.span,
            })
        }
        Expr::Create(_)
        | Expr::Consume(_)
        | Expr::Destroy(_)
        | Expr::ReadRef(_)
        | Expr::Claim(_)
        | Expr::Settle(_)
        | Expr::CreateUnique(_)
        | Expr::ReplaceUnique(_)
        | Expr::Assert(_)
        | Expr::Block(_)
        | Expr::Integer(_)
        | Expr::Bool(_)
        | Expr::String(_)
        | Expr::ByteString(_)
        | Expr::StdlibCall(_) => expr.clone(),
    }
}

#[cfg(test)]
mod evaluation_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::Span;

    #[test]
    fn folds_integer_arithmetic() {
        let mut optimizer = Optimizer::new(CompilerDiagnostics::default());
        let expr = Expr::Binary(BinaryExpr {
            op: BinaryOp::Add,
            left: Box::new(Expr::Integer(2)),
            right: Box::new(Expr::Integer(3)),
            span: Span::default(),
        });

        assert!(matches!(optimizer.optimize_expr(&expr).unwrap(), Expr::Integer(5)));
    }

    #[test]
    fn leaves_overflowing_integer_arithmetic_for_contextual_typed_lowering() {
        for (op, left, right) in [
            (BinaryOp::Add, u64::MAX as u128, 1),
            (BinaryOp::Sub, 0, 1),
            (BinaryOp::Mul, u64::MAX as u128, 2),
            (BinaryOp::Add, u128::MAX, u128::MAX),
            (BinaryOp::Sub, u64::MAX as u128 + 1, u128::MAX),
            (BinaryOp::Mul, u128::MAX, u128::MAX),
        ] {
            let mut optimizer = Optimizer::new(CompilerDiagnostics::default());
            let expr = Expr::Binary(BinaryExpr {
                op,
                left: Box::new(Expr::Integer(left)),
                right: Box::new(Expr::Integer(right)),
                span: Span::default(),
            });

            assert!(
                matches!(optimizer.optimize_expr(&expr).unwrap(), Expr::Binary(_)),
                "overflowing {left:?} {op:?} {right:?} must remain for typed runtime semantics"
            );
        }
    }

    #[test]
    fn folds_boolean_expressions() {
        let mut optimizer = Optimizer::new(CompilerDiagnostics::default());
        let expr = Expr::Unary(UnaryExpr {
            op: UnaryOp::Not,
            expr: Box::new(Expr::Binary(BinaryExpr {
                op: BinaryOp::And,
                left: Box::new(Expr::Bool(true)),
                right: Box::new(Expr::Bool(false)),
                span: Span::default(),
            })),
            span: Span::default(),
        });

        assert!(matches!(optimizer.optimize_expr(&expr).unwrap(), Expr::Bool(true)));
    }

    #[test]
    fn retains_literal_if_statement_scope_and_cell_operations() {
        let mut module = Module {
            name: "test".to_string(),
            failure_abi: Vec::new(),
            interface_templates: Vec::new(),
            specializations: Default::default(),
            visibilities: Default::default(),
            items: vec![Item::Action(ActionDef {
                name: "run".to_string(),
                params: Vec::new(),
                return_type: None,
                outputs: Vec::new(),
                state_edges: Vec::new(),
                body: vec![Stmt::If(IfStmt {
                    condition: Expr::Bool(false),
                    then_branch: vec![Stmt::Expr(Expr::Destroy(DestroyExpr {
                        expr: Box::new(Expr::Identifier("token".to_string())),
                        policy: DestructionPolicy::SingletonType,
                        span: Span::default(),
                    }))],
                    else_branch: Some(vec![Stmt::Expr(Expr::Integer(1))]),
                    span: Span::default(),
                })],
                scheduler_hint: None,
                next_surface: None,
                doc_comment: None,
                span: Span::default(),
            })],
            span: Span::default(),
        };

        optimize_module(&mut module, CompilerDiagnostics::default()).unwrap();

        let Item::Action(action) = &module.items[0] else {
            panic!("expected action");
        };
        let [Stmt::If(branch)] = action.body.as_slice() else {
            panic!("expected the scoped conditional statement");
        };
        assert!(matches!(branch.condition, Expr::Bool(false)));
        assert!(matches!(branch.then_branch.as_slice(), [Stmt::Expr(Expr::Destroy(_))]));
        assert!(matches!(branch.else_branch.as_deref(), Some([Stmt::Expr(Expr::Integer(1))])));
    }

    #[test]
    fn propagates_constants_inlines_small_functions_and_removes_dead_code() {
        let mut module = Module {
            name: "test".to_string(),
            failure_abi: Vec::new(),
            interface_templates: Vec::new(),
            specializations: Default::default(),
            visibilities: Default::default(),
            items: vec![
                Item::Const(ConstDef { name: "STEP".to_string(), ty: Type::U64, value: Expr::Integer(2), span: Span::default() }),
                Item::Function(FnDef {
                    origin: DefinitionOrigin::Source,
                    name: "add_step".to_string(),
                    type_params: Vec::new(),
                    params: vec![Param {
                        name: "x".to_string(),
                        ty: Type::U64,
                        is_mut: false,
                        is_ref: false,
                        is_read_ref: false,
                        source: ParamSource::Default,
                        span: Span::default(),
                    }],
                    return_type: Some(Type::U64),
                    body: vec![Stmt::Return(ReturnStmt {
                        value: Some(Expr::Binary(BinaryExpr {
                            op: BinaryOp::Add,
                            left: Box::new(Expr::Identifier("x".to_string())),
                            right: Box::new(Expr::Identifier("STEP".to_string())),
                            span: Span::default(),
                        })),
                        span: Span::default(),
                    })],
                    doc_comment: None,
                    span: Span::default(),
                }),
                Item::Function(FnDef {
                    origin: DefinitionOrigin::Source,
                    name: "unused".to_string(),
                    type_params: Vec::new(),
                    params: Vec::new(),
                    return_type: Some(Type::U64),
                    body: vec![Stmt::Return(ReturnStmt { value: Some(Expr::Integer(99)), span: Span::default() })],
                    doc_comment: None,
                    span: Span::default(),
                }),
                Item::Action(ActionDef {
                    name: "run".to_string(),
                    params: Vec::new(),
                    return_type: Some(Type::U64),
                    outputs: Vec::new(),
                    state_edges: Vec::new(),
                    body: vec![
                        Stmt::Let(LetStmt {
                            failure: None,
                            pattern: BindingPattern::Name("unused_local".to_string()),
                            ty: Some(Type::U64),
                            value: Expr::Integer(7),
                            is_mut: false,
                            span: Span::default(),
                        }),
                        Stmt::Return(ReturnStmt {
                            value: Some(Expr::Call(CallExpr {
                                func: Box::new(Expr::Identifier("add_step".to_string())),
                                type_args: Vec::new(),
                                args: vec![Expr::Integer(40)],
                                arg_labels: Vec::new(),
                                arg_spans: Vec::new(),
                                span: Span::default(),
                            })),
                            span: Span::default(),
                        }),
                    ],
                    scheduler_hint: None,
                    next_surface: None,
                    doc_comment: None,
                    span: Span::default(),
                }),
            ],
            span: Span::default(),
        };

        optimize_module(&mut module, CompilerDiagnostics::default()).unwrap();

        assert!(
            module.items.iter().all(|item| !matches!(item, Item::Function(function) if function.name == "unused")),
            "unused pure helper should be removed"
        );
        let action = module
            .items
            .iter()
            .find_map(|item| match item {
                Item::Action(action) => Some(action),
                _ => None,
            })
            .unwrap();
        assert_eq!(action.body.len(), 1, "unused local binding should be removed");
        assert!(matches!(action.body[0], Stmt::Return(ReturnStmt { value: Some(Expr::Integer(42)), .. })));
    }

    #[test]
    fn preserves_discarded_deferred_calls_and_transitive_helpers() {
        let source = r#"
module deferred_optimizer;
pub fn wrapper() -> Hash { return digest(); }
pub fn digest() -> Hash { return env::sighash_all(source::group_input(0)); }
pub action check() {

    let _ = env::sighash_all(source::group_input(0));
    let unused_digest = env::sighash_all(source::group_input(0));
    let _ = wrapper();
    let unused_wrapper = wrapper();
}
"#;
        for level in [CompilerDiagnostics::default(), CompilerDiagnostics::without_optimizations()] {
            let mut module = crate::frontend::parse(source, crate::CellScriptEdition::Edition2027).unwrap();
            optimize_module(&mut module, level).unwrap();
            let action = module
                .items
                .iter()
                .find_map(|item| match item {
                    Item::Action(action) => Some(action),
                    _ => None,
                })
                .unwrap();
            assert_eq!(action.body.len(), 4, "deferred calls disappeared at strategy {level}");
            let mut calls = Vec::new();
            collect_call_names_from_stmts(&action.body, &mut calls);
            assert_eq!(calls.iter().filter(|name| *name == "env::sighash_all").count(), 2);
            assert_eq!(calls.iter().filter(|name| *name == "wrapper").count(), 2);
            assert!(module.items.iter().any(|item| matches!(item, Item::Function(function) if function.name == "digest")));
            assert!(module.items.iter().any(|item| matches!(item, Item::Function(function) if function.name == "wrapper")));
        }
    }

    #[test]
    fn inline_substitution_cannot_erase_deferred_argument_evaluation() {
        let source = r#"
module deferred_arguments;
pub fn ignore(value: Hash) -> u64 { return 7; }
pub fn wrapper() -> Hash { return env::sighash_all(source::group_input(0)); }
pub action check() -> u64 {

    let _ = ignore(env::sighash_all(source::group_input(0)));
    return ignore(wrapper());
}
"#;
        for level in [crate::CompilerDiagnostics::default(), crate::CompilerDiagnostics::without_optimizations()] {
            let mut module = crate::frontend::parse(source, crate::CellScriptEdition::Edition2027).unwrap();
            optimize_module(&mut module, level).unwrap();
            let action = module
                .items
                .iter()
                .find_map(|item| match item {
                    Item::Action(action) => Some(action),
                    _ => None,
                })
                .unwrap();
            assert_eq!(action.body.len(), 2, "deferred argument disappeared at strategy {level}");
            let mut calls = Vec::new();
            collect_call_names_from_stmts(&action.body, &mut calls);
            assert!(calls.iter().any(|name| name == "env::sighash_all"));
            assert!(calls.iter().any(|name| name == "wrapper"));
            assert_eq!(calls.iter().filter(|name| *name == "ignore").count(), 2);
        }
    }

    #[test]
    fn imported_callable_effects_are_not_inferred_from_call_syntax() {
        let source = r#"
module imported_effects;
use dependency::digest as imported_digest;
pub fn wrapper() -> Hash { return imported_digest(); }
pub fn ignore(value: Hash) -> u64 { return 7; }
pub action check() {

    let _ = imported_digest();
    let unused = wrapper();
    let _ = ignore(imported_digest());
}
"#;
        for level in [crate::CompilerDiagnostics::default(), crate::CompilerDiagnostics::without_optimizations()] {
            let mut module = crate::frontend::parse(source, crate::CellScriptEdition::Edition2027).unwrap();
            optimize_module(&mut module, level).unwrap();
            let action = module
                .items
                .iter()
                .find_map(|item| match item {
                    Item::Action(action) => Some(action),
                    _ => None,
                })
                .unwrap();
            assert_eq!(action.body.len(), 3, "imported calls disappeared at strategy {level}");
            let mut calls = Vec::new();
            collect_call_names_from_stmts(&action.body, &mut calls);
            assert_eq!(calls.iter().filter(|name| *name == "imported_digest").count(), 2);
            assert!(calls.iter().any(|name| name == "wrapper"));
            assert!(calls.iter().any(|name| name == "ignore"));
        }
    }

    #[test]
    fn local_pure_call_closure_preserves_transitive_constant_optimizations() {
        let source = r#"
module pure_closure;
pub fn wrapper(value: u64) -> u64 { return add_two(value); }
pub fn add_two(value: u64) -> u64 { return value + 2; }
pub action check() -> u64 {

    let _ = wrapper(40);
    return wrapper(40);
}
"#;
        {
            let level = crate::CompilerDiagnostics::default();
            let mut module = crate::frontend::parse(source, crate::CellScriptEdition::Edition2027).unwrap();
            optimize_module(&mut module, level).unwrap();
            assert!(module.items.iter().all(|item| !matches!(item, Item::Function(_))));
            let action = module
                .items
                .iter()
                .find_map(|item| match item {
                    Item::Action(action) => Some(action),
                    _ => None,
                })
                .unwrap();
            assert_eq!(action.body.len(), 1);
            assert!(matches!(action.body[0], Stmt::Return(ReturnStmt { value: Some(Expr::Integer(42)), .. })));
        }
    }

    /// A deep walk needs far more than a test thread's stack in a debug build.
    fn on_a_wide_stack<T: Send + 'static>(body: impl FnOnce() -> T + Send + 'static) -> T {
        std::thread::Builder::new()
            .stack_size(64 * 1024 * 1024)
            .spawn(body)
            .expect("spawn the walk thread")
            .join()
            .expect("the walk does not panic")
    }

    fn optimized(source: &str, diagnostics: CompilerDiagnostics, prepare: impl FnOnce(&mut Optimizer)) -> Module {
        let mut module = crate::frontend::parse(source, crate::CellScriptEdition::Edition2027).unwrap();
        let mut optimizer = Optimizer::new(diagnostics);
        prepare(&mut optimizer);
        optimizer.optimize_module(&mut module).unwrap();
        module
    }

    fn returned_expression<'a>(module: &'a Module, name: &str) -> &'a Expr {
        let body = module
            .items
            .iter()
            .find_map(|item| match item {
                Item::Function(function) if function.name == name => Some(&function.body),
                Item::Action(action) if action.name == name => Some(&action.body),
                _ => None,
            })
            .unwrap_or_else(|| panic!("{name} is retained"));
        let [Stmt::Return(ReturnStmt { value: Some(value), .. })] = body.as_slice() else {
            panic!("{name} does not return one expression");
        };
        value
    }

    /// Nested operators along the deepest path: the recursion a later phase takes.
    fn operator_depth(expr: &Expr) -> usize {
        match expr {
            Expr::Binary(binary) => 1 + operator_depth(&binary.left).max(operator_depth(&binary.right)),
            Expr::Call(call) => 1 + operator_depth(&call.func),
            _ => 0,
        }
    }

    fn call_targets(expr: &Expr) -> Vec<String> {
        let mut names = Vec::new();
        collect_call_names_from_expr(expr, &mut names);
        names
    }

    #[test]
    fn a_chain_of_inlined_calls_stops_at_the_walk_limit() {
        on_a_wide_stack(|| {
            // Six hundred one-line functions, each returning the next one's result.
            let mut source = String::from("module call_chain;\n");
            for index in 0..600 {
                source.push_str(&format!("pub fn f{index}() -> u64 {{\n    return f{}();\n}}\n", index + 1));
            }
            source.push_str("pub fn f600() -> u64 {\n    return 0;\n}\n");
            let diagnostics = CompilerDiagnostics::default().without(OptimizationPass::DeadCode);
            let module = optimized(&source, diagnostics, |_| {});
            // One level for the call's own frame, then one per inlined function.
            let reach = MAX_OPTIMIZER_WALK_DEPTH + 1;
            let first_cut = format!("f{reach}");
            let second_cut = format!("f{}", 2 * reach);

            // The call past the limit stays a call, and each function starts its own walk from the top.
            assert_eq!(call_targets(returned_expression(&module, "f0")), [first_cut.as_str()]);
            assert_eq!(call_targets(returned_expression(&module, &first_cut)), [second_cut.as_str()]);
            assert!(matches!(returned_expression(&module, &second_cut), Expr::Integer(0)));
        });
    }

    #[test]
    fn an_inlined_expression_stays_near_the_walk_limit() {
        on_a_wide_stack(|| {
            // Sixty functions whose bodies are thirty-one `|` links ending in the
            // next call. Bitwise links are total, so the call is inlined for `x`.
            let mut source = String::from("module wide_chain;\n");
            for index in 0..60 {
                let links = " | 1".repeat(31);
                source.push_str(&format!("pub fn f{index}(x: u64) -> u64 {{\n    return f{}(x){links};\n}}\n", index + 1));
            }
            source.push_str("pub fn f60(x: u64) -> u64 {\n    return x;\n}\n");
            let diagnostics = CompilerDiagnostics::default().without(OptimizationPass::DeadCode);
            let module = optimized(&source, diagnostics, |_| ());

            // Inlined to the end this is a 1,860-link expression. The walk stops
            // at its limit, the rest of the chain stays calls, and no later phase
            // sees more than the limit plus one body.
            let first = returned_expression(&module, "f0");
            let depth = operator_depth(first);
            assert!(depth > MAX_OPTIMIZER_WALK_DEPTH, "the walk must reach its limit, not stop at depth {depth}");
            assert!(depth <= MAX_OPTIMIZER_WALK_DEPTH + 32, "an inlined body runs {depth} operators deep");
            assert_eq!(call_targets(first), ["f9".to_string()]);
            assert_eq!(call_targets(returned_expression(&module, "f9")), ["f18".to_string()]);
        });
    }

    #[test]
    fn inlining_stops_at_the_step_budget() {
        on_a_wide_stack(|| {
            // Ten functions that each call the next one twice. Checked links
            // are total only for a literal, so the diamond is walked in `go`:
            // 1,024 leaves once inlined.
            let mut source = String::from("module diamond;\n");
            for index in 0..10 {
                source.push_str(&format!(
                    "pub fn f{index}(x: u64) -> u64 {{\n    return f{}(x) + f{}(x);\n}}\n",
                    index + 1,
                    index + 1
                ));
            }
            source.push_str("pub fn f10(x: u64) -> u64 {\n    return x;\n}\n");
            source.push_str("pub action go() -> u64 {\n    return f0(1);\n}\n");
            let diagnostics = CompilerDiagnostics::default().without(OptimizationPass::DeadCode);

            let full = optimized(&source, diagnostics, |_| ());
            assert!(matches!(returned_expression(&full, "go"), Expr::Integer(1024)), "the whole diamond folds");

            let cut = optimized(&source, diagnostics, |optimizer| optimizer.steps = MAX_OPTIMIZER_STEPS - 1_000);
            assert_eq!(call_targets(returned_expression(&cut, "go")), ["f0".to_string()], "a call past the budget stays a call");
        });
    }
}
