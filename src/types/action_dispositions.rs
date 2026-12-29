//! Per-path accounting of the Cell values an action consumes.
//!
//! A bare `consume` only records that an Input is spent. Whether that value
//! reaches an output is a property of each path through the action, not of the
//! action as a whole, so the check follows the source control flow. Before a
//! path reaches a successful exit, a type it consumed must meet one of three
//! dispositions:
//!
//! * it continues into an output of its type (a transfer);
//! * the path produces an output of another type, which converts the value and
//!   destroys it, so the type must declare `burn`;
//! * an explicit type-wide absence proof retires it (`destroy_singleton_type`,
//!   `retire`).
//!
//! The `burn` capability authorizes the second and third dispositions; on its
//! own it is none of them.
use super::{
    action_consumed_bindings, expr_span, output_field_constraint, stmt_span, ActionDisposition, ActionOutputBinding, TypeChecker,
};
use crate::ast::{
    ast_named_cell_type_name, expression_fails_closed, statement_fails_closed, ActionDef, BinaryOp, BindingPattern, Capability,
    DestructionPolicy, Expr, LetStmt, LifecycleStmt, Stmt,
};
use crate::error::{CompileError, Result, Span};
use std::collections::{BTreeMap, BTreeSet, HashMap};

type Sources = BTreeMap<String, BTreeSet<String>>;

/// Inputs contributing to the resulting value on every successful path.
/// A condition chooses a value. Merely reading an input to make that choice
/// does not transfer it into the result.
fn value_sources(expr: &Expr, bindings: &Sources) -> BTreeSet<String> {
    let sources = |expr: &Expr| value_sources(expr, bindings);
    let common = |left: BTreeSet<String>, right: BTreeSet<String>| left.intersection(&right).cloned().collect();
    match expr {
        Expr::Identifier(name) => bindings.get(name).cloned().unwrap_or_default(),
        Expr::If(value) => [value.then_branch.as_ref(), value.else_branch.as_ref()]
            .into_iter()
            .filter(|arm| !expression_fails_closed(arm))
            .map(sources)
            .reduce(common)
            .unwrap_or_default(),
        Expr::Match(value) => value
            .arms
            .iter()
            .filter(|arm| !expression_fails_closed(&arm.value))
            .map(|arm| sources(&arm.value))
            .reduce(common)
            .unwrap_or_default(),
        Expr::Block(stmts) => {
            let Some((Stmt::Expr(tail), body)) = stmts.split_last() else { return BTreeSet::new() };
            let mut local = std::borrow::Cow::Borrowed(bindings);
            for stmt in body {
                if let Stmt::Let(binding) = stmt {
                    bind_sources(local.to_mut(), binding);
                }
            }
            value_sources(tail, &local)
        }
        Expr::FieldAccess(field) => sources(&field.expr),
        Expr::Index(index) => sources(&index.expr),
        Expr::Cast(cast) => sources(&cast.expr),
        Expr::Unary(unary) => sources(&unary.expr),
        Expr::Binary(binary) => {
            let mut inputs = sources(&binary.left);
            if binary.op.short_circuit_value().is_none() {
                inputs.extend(sources(&binary.right));
            }
            inputs
        }
        Expr::Call(call) => {
            let mut inputs = BTreeSet::new();
            if let Expr::FieldAccess(method) = call.func.as_ref() {
                inputs.extend(sources(&method.expr));
            }
            inputs.extend(call.args.iter().flat_map(sources));
            inputs
        }
        Expr::StdlibCall(call) => call.args.iter().flat_map(sources).collect(),
        Expr::StructInit(init) => init.value_exprs().flat_map(sources).collect(),
        Expr::Tuple(items) | Expr::Array(items) => items.iter().flat_map(sources).collect(),
        _ => BTreeSet::new(),
    }
}

fn bind_sources(bindings: &mut Sources, binding: &LetStmt) {
    if let BindingPattern::Name(name) = &binding.pattern {
        let sources = value_sources(&binding.value, bindings);
        bindings.remove(name);
        if !binding.is_mut && !sources.is_empty() {
            bindings.insert(name.clone(), sources);
        }
    }
}

/// Dispositions are keyed by the source range of the statement that performed
/// it; `Span` itself is not a map key.
fn site(span: Span) -> (usize, usize) {
    (span.start, span.end)
}

/// A type this path consumed that no output of its type has continued yet.
#[derive(Clone)]
struct Pending {
    type_name: String,
    /// The site that consumed it.
    span: Span,
    /// Every way this path arrived here produced an output of another type,
    /// whose fields depend on this consumed binding.
    convertible: bool,
}

/// Where consumed Cell values stand on one path through an action.
///
/// `pending` holds what this path owes. `continued` holds the types whose
/// output this path has, which lets a `consume` of that type be a transfer.
/// `converted` holds the inputs used to construct or constrain output fields.
#[derive(Default, Clone)]
struct DispositionState {
    pending: BTreeMap<String, Pending>,
    continued: BTreeSet<String>,
    converted: BTreeSet<String>,
    /// Immutable bindings through which an input can reach an output.
    sources: Sources,
    /// The types whose outputs this path proved absent.
    absent: BTreeSet<String>,
}

impl DispositionState {
    /// A same-type output continues the type. An unrelated output alone
    /// gives no evidence about where a consumed value went.
    fn produces(&mut self, action: &str, type_name: &str, span: Span) -> Result<()> {
        if self.absent.contains(type_name) {
            return Err(CompileError::new(
                format!(
                    "action '{action}' proves that no output of type '{type_name}' exists and then produces one on the same path; \
                     to continue the value into that output, use `consume` in place of the absence proof"
                ),
                span,
            ));
        }
        self.continued.insert(type_name.to_string());
        self.pending.retain(|_, pending| pending.type_name != type_name);
        Ok(())
    }

    fn output_field(&mut self, expr: &Expr) {
        for source in value_sources(expr, &self.sources) {
            if let Some(pending) = self.pending.get_mut(&source) {
                pending.convertible = true;
            }
            self.converted.insert(source);
        }
    }

    /// The state after a join. A type is continued, produced or convertible
    /// only if every arriving path says so, and pending if any arriving path
    /// left it pending. A path that never arrives is `None`.
    fn join(paths: impl IntoIterator<Item = Option<Self>>) -> Option<Self> {
        let mut paths = paths.into_iter().flatten();
        let mut joined = paths.next()?;
        for path in paths {
            for (name, pending) in path.pending {
                match joined.pending.get_mut(&name) {
                    Some(waiting) => waiting.convertible &= pending.convertible,
                    None => {
                        joined.pending.insert(name, pending);
                    }
                }
            }
            joined.continued.retain(|type_name| path.continued.contains(type_name));
            joined.converted.retain(|binding| path.converted.contains(binding));
            joined.sources.retain(|binding, sources| path.sources.get(binding) == Some(sources));
            // What any arriving path proved absent stays proved: a later
            // output of that type contradicts that path.
            joined.absent.extend(path.absent);
        }
        Some(joined)
    }

    /// The types a path still owes, whether or not they could have converted.
    fn owed(&self) -> BTreeSet<String> {
        self.pending.keys().cloned().collect()
    }
}

/// What a loop entry already owed, and every way its body can end.
struct DispositionLoop {
    entry: BTreeSet<String>,
    breaks: Vec<DispositionState>,
    continues: Vec<DispositionState>,
}

struct DispositionWalk<'a> {
    action: &'a str,
    dispositions: &'a HashMap<(usize, usize), ActionDisposition>,
    outputs: HashMap<String, ActionOutputBinding>,
    /// Whether a type's declaration authorizes destroying it.
    burns: &'a dyn Fn(&str) -> bool,
    loops: Vec<DispositionLoop>,
}

impl TypeChecker<'_> {
    /// A `consume` only records that an Input is spent. On every path that
    /// succeeds, each type it consumed must continue into an output of its
    /// type, be converted into an output the path produces (which requires the
    /// `burn` capability), or be retired by an explicit absence proof. An
    /// output produced on one branch does not answer for a value consumed on
    /// another.
    pub(super) fn require_consumed_values_are_disposed(&self, action: &ActionDef) -> Result<()> {
        let mut initial = DispositionState::default();
        for name in action_consumed_bindings(action) {
            initial.sources.insert(name.clone(), BTreeSet::from([name]));
        }
        let outputs = super::action_output_binding_names(action);
        // An output the action declares, and a Cell it returns, exist by the
        // action's own contract: the binding plan verifies every declared role
        // before the body runs, and the conservation plan holds the body to
        // preserving the consumed values into them.
        for binding in outputs.values() {
            initial.continued.insert(binding.type_name.clone());
        }
        if let Some(type_name) = action.return_type.as_ref().and_then(ast_named_cell_type_name) {
            initial.continued.insert(type_name.to_string());
        }
        let mut walk = DispositionWalk {
            action: &action.name,
            dispositions: &self.action_dispositions,
            outputs,
            burns: &|type_name| {
                self.resolve_capabilities(type_name).is_some_and(|capabilities| capabilities.contains(&Capability::Burn))
            },
            loops: Vec::new(),
        };
        let exit = walk.stmts(&action.body, Some(initial))?;
        if let Some(exit) = &exit {
            walk.require_settled(exit)?;
        }
        Ok(())
    }

    pub(super) fn note_action_consume(&mut self, ty: &crate::ast::Type, span: Span) -> Result<()> {
        if !matches!(self.current_callable, Some(super::CallableKind::Action)) {
            return Err(CompileError::new(
                "consume is an action lifecycle operation; a function cannot own the disposition of a Cell-backed value",
                span,
            ));
        }
        if let Some(type_name) = Self::base_type_name(ty) {
            self.note_action_disposition(span, ActionDisposition::Consumed(type_name.to_string()));
        }
        Ok(())
    }

    /// Resolved dispositions are kept only for the action being checked; the
    /// per-path walk reads each one at the statement that performed it.
    pub(super) fn note_action_disposition(&mut self, span: Span, disposition: ActionDisposition) {
        if matches!(self.current_callable, Some(super::CallableKind::Action)) {
            self.action_dispositions.insert(site(span), disposition);
        }
    }
}

impl DispositionWalk<'_> {
    /// A successful exit. A value whose type declares `burn` may have been
    /// converted into an output this path produced; anything else the path
    /// consumed here has no destination at all.
    fn require_settled(&self, state: &DispositionState) -> Result<()> {
        for pending in state.pending.values() {
            let type_name = &pending.type_name;
            if pending.convertible && (self.burns)(type_name) {
                continue;
            }
            let remedy = if pending.convertible {
                format!(
                    "converting '{type_name}' into an output of another type destroys it, which requires the `burn` capability; declare `burn` on '{type_name}' or continue it into an output of its type"
                )
            } else {
                "every consumed value must continue into an output of its type on each success path or be converted into an output of another type the path produces; to destroy it without a successor, replace `consume` with an explicit absence proof such as `destroy_singleton_type` or `retire`; the `burn` capability authorizes conversion and retirement but is not itself a disposition".to_string()
            };
            return Err(CompileError::new(
                format!(
                    "action '{}' consumes '{type_name}' on a path that succeeds without a successor output: {remedy}",
                    self.action
                ),
                pending.span,
            ));
        }
        Ok(())
    }

    /// A loop body may run any number of times, so each way it ends must have
    /// settled every type it consumed itself.
    fn require_settled_in_iteration(&self, state: &DispositionState, entry: &BTreeSet<String>) -> Result<()> {
        let Some((_, pending)) = state.pending.iter().find(|(name, _)| !entry.contains(*name)) else {
            return Ok(());
        };
        let type_name = &pending.type_name;
        Err(CompileError::new(
            format!(
                "action '{}' consumes '{type_name}' inside a loop without settling it in the same iteration: every consumed value must continue into an output of its type or be converted into an output the iteration produces; to destroy it, replace `consume` with an explicit absence proof such as `destroy_singleton_type` or `retire`",
                self.action
            ),
            pending.span,
        ))
    }

    /// Only a required equality actually binds an output field to a value.
    /// A guard on an unrelated field or the text of an error cannot do so.
    fn constrains(&self, condition: &Expr, state: &mut DispositionState) {
        let Expr::Binary(binary) = condition else { return };
        if binary.op == BinaryOp::And {
            self.constrains(&binary.left, state);
            self.constrains(&binary.right, state);
        } else if binary.op == BinaryOp::Eq {
            for (field, value) in [(&binary.left, &binary.right), (&binary.right, &binary.left)] {
                if output_field_constraint(field, &self.outputs).is_some() {
                    state.output_field(value);
                }
            }
        }
    }

    fn stmts(&mut self, stmts: &[Stmt], mut state: Option<DispositionState>) -> Result<Option<DispositionState>> {
        for stmt in stmts {
            let Some(current) = state else { break };
            state = self.stmt(stmt, current)?;
            if statement_fails_closed(stmt) {
                state = None;
            }
        }
        // Names local to a block can be reused outside it. Only the effects
        // on consumed values survive leaving the scope.
        if let Some(state) = state.as_mut() {
            for stmt in stmts {
                if let Stmt::Let(LetStmt { pattern: BindingPattern::Name(name), .. }) = stmt {
                    state.sources.remove(name);
                }
            }
        }
        Ok(state)
    }

    fn stmt(&mut self, stmt: &Stmt, state: DispositionState) -> Result<Option<DispositionState>> {
        match stmt {
            Stmt::Lifecycle(value) => match value.as_ref() {
                // `fresh` and `pool` produce an output of their Cell type.
                LifecycleStmt::Fresh(fresh) => {
                    let state = self.each(value.value_exprs(), Some(state))?;
                    let state = match state {
                        Some(mut state) => {
                            for field in value.value_exprs() {
                                state.output_field(field);
                            }
                            state.produces(self.action, &fresh.ty, stmt_span(stmt))?;
                            Some(state)
                        }
                        None => None,
                    };
                    Ok(state)
                }
                LifecycleStmt::Pool(pool) => {
                    let state = self.each(value.value_exprs(), Some(state))?;
                    let state = match state {
                        Some(mut state) => {
                            for field in value.value_exprs() {
                                state.output_field(field);
                            }
                            state.produces(self.action, &pool.ty, stmt_span(stmt))?;
                            Some(state)
                        }
                        None => None,
                    };
                    Ok(state)
                }
                // `retire` is the structured spelling of an absence proof.
                LifecycleStmt::Retire(retire) => self.prove_absent(state, retire.span).map(Some),
            },
            Stmt::Let(let_stmt) => {
                let mut state = self.expr(&let_stmt.value, Some(state))?;
                if let Some(state) = state.as_mut() {
                    bind_sources(&mut state.sources, let_stmt);
                }
                Ok(state)
            }
            Stmt::Expr(expr) | Stmt::Discard(expr) => self.expr(expr, Some(state)),
            Stmt::Return(value) => {
                let state = match &value.value {
                    Some(expr) => self.expr(expr, Some(state))?,
                    None => Some(state),
                };
                if let Some(state) = &state {
                    self.require_settled(state)?;
                }
                Ok(None)
            }
            Stmt::If(if_stmt) => {
                let Some(entered) = self.expr(&if_stmt.condition, Some(state))? else {
                    return Ok(None);
                };
                let then_branch = self.stmts(&if_stmt.then_branch, Some(entered.clone()))?;
                // Without an `else`, a false condition continues from the state
                // the condition left.
                let else_branch = match &if_stmt.else_branch {
                    Some(body) => self.stmts(body, Some(entered))?,
                    None => Some(entered),
                };
                Ok(DispositionState::join([then_branch, else_branch]))
            }
            Stmt::For(for_stmt) => {
                let Some(entered) = self.expr(&for_stmt.iterable, Some(state))? else {
                    return Ok(None);
                };
                self.r#loop(&for_stmt.body, entered)
            }
            Stmt::While(while_stmt) => {
                let Some(entered) = self.expr(&while_stmt.condition, Some(state))? else {
                    return Ok(None);
                };
                self.r#loop(&while_stmt.body, entered)
            }
            Stmt::Break(_) => {
                if let Some(frame) = self.loops.last_mut() {
                    frame.breaks.push(state);
                }
                Ok(None)
            }
            Stmt::Continue(_) => {
                if let Some(frame) = self.loops.last_mut() {
                    frame.continues.push(state);
                }
                Ok(None)
            }
            Stmt::Borrow(borrow) => self.stmts(&borrow.body, Some(state)),
        }
    }

    /// A loop body may run any number of times. Every way it ends must have
    /// settled what it consumed itself, and the loop leaves exactly what its
    /// entry left pending, as after zero iterations.
    fn r#loop(&mut self, body: &[Stmt], entry: DispositionState) -> Result<Option<DispositionState>> {
        self.loops.push(DispositionLoop { entry: entry.owed(), breaks: Vec::new(), continues: Vec::new() });
        let end = self.stmts(body, Some(entry.clone()))?;
        let Some(frame) = self.loops.pop() else {
            return Err(CompileError::without_span("disposition loop frames are unbalanced"));
        };
        for state in end.into_iter().chain(frame.breaks).chain(frame.continues) {
            self.require_settled_in_iteration(&state, &frame.entry)?;
        }
        Ok(Some(entry))
    }

    /// A type-wide absence proof covers every value of that type consumed
    /// earlier on this path: no output of the type exists to continue into. A
    /// path that already has an output of the type, declared or created, cannot
    /// prove its absence: the runtime scan would refuse every such transaction.
    fn prove_absent(&self, mut state: DispositionState, span: Span) -> Result<DispositionState> {
        if let Some(ActionDisposition::Absent(type_name)) = self.dispositions.get(&site(span)) {
            if state.continued.contains(type_name) {
                return Err(CompileError::new(
                    format!(
                        "action '{}' proves that no output of type '{type_name}' exists on a path that already has one; \
                         to continue the value into that output, use `consume` in place of the absence proof",
                        self.action
                    ),
                    span,
                ));
            }
            state.pending.retain(|_, pending| pending.type_name != *type_name);
            state.absent.insert(type_name.clone());
        }
        Ok(state)
    }

    /// Thread the state through expressions evaluated in order.
    fn each<'e>(
        &mut self,
        expressions: impl IntoIterator<Item = &'e Expr>,
        mut state: Option<DispositionState>,
    ) -> Result<Option<DispositionState>> {
        for expression in expressions {
            let Some(current) = state else { break };
            state = self.expr(expression, Some(current))?;
        }
        Ok(state)
    }

    fn expr(&mut self, expr: &Expr, state: Option<DispositionState>) -> Result<Option<DispositionState>> {
        let Some(entered) = state else { return Ok(None) };
        let state = match expr {
            Expr::Require(require) => {
                let mut state = self.expr(&require.condition, Some(entered))?;
                if let Some(state) = state.as_mut() {
                    self.constrains(&require.condition, state);
                }
                state
            }
            Expr::If(if_expr) => {
                let Some(entered) = self.expr(&if_expr.condition, Some(entered))? else {
                    return Ok(None);
                };
                let then_branch = self.expr(&if_expr.then_branch, Some(entered.clone()))?;
                let else_branch = self.expr(&if_expr.else_branch, Some(entered))?;
                DispositionState::join([then_branch, else_branch])
            }
            Expr::Match(match_expr) => {
                let Some(entered) = self.expr(&match_expr.expr, Some(entered))? else {
                    return Ok(None);
                };
                let mut arms = Vec::with_capacity(match_expr.arms.len());
                for arm in &match_expr.arms {
                    arms.push(self.expr(&arm.value, Some(entered.clone()))?);
                }
                DispositionState::join(arms)
            }
            Expr::Block(stmts) => self.stmts(stmts, Some(entered))?,
            Expr::Assign(assign) => {
                let state = self.expr(&assign.value, Some(entered))?;
                self.expr(&assign.target, state)?
            }
            Expr::Binary(binary) => {
                let state = self.expr(&binary.left, Some(entered))?;
                if binary.op.short_circuit_value().is_some() {
                    // The right operand may never run.
                    let evaluated = self.expr(&binary.right, state.clone())?;
                    DispositionState::join([evaluated, state])
                } else {
                    self.expr(&binary.right, state)?
                }
            }
            Expr::Unary(unary) => self.expr(&unary.expr, Some(entered))?,
            Expr::Call(call) => {
                let state = self.expr(&call.func, Some(entered))?;
                self.each(&call.args, state)?
            }
            Expr::FieldAccess(field) => self.expr(&field.expr, Some(entered))?,
            Expr::Index(index) => {
                let state = self.expr(&index.expr, Some(entered))?;
                self.expr(&index.index, state)?
            }
            Expr::Create(create) => {
                let mut state = self.each(create.fields.iter().map(|(_, value)| value), Some(entered))?;
                state = self.each(create.lock.as_deref(), state)?;
                if let Some(state) = state.as_mut() {
                    for (_, field) in &create.fields {
                        state.output_field(field);
                    }
                    state.produces(self.action, &create.ty, expr_span(expr))?;
                }
                state
            }
            Expr::Consume(consume) => {
                let mut state = self.expr(&consume.expr, Some(entered))?;
                // Consuming a type whose output this path already has is a
                // transfer; otherwise the path owes that output.
                if let Some(state) = state.as_mut()
                    && let Some(ActionDisposition::Consumed(type_name)) = self.dispositions.get(&site(consume.span))
                    && let Expr::Identifier(name) = consume.expr.as_ref()
                    && !state.continued.contains(type_name)
                {
                    let convertible = state.converted.contains(name);
                    state.pending.entry(name.clone()).or_insert(Pending {
                        type_name: type_name.clone(),
                        span: consume.span,
                        convertible,
                    });
                }
                state
            }
            Expr::Destroy(destroy) => {
                let state = self.expr(&destroy.expr, Some(entered))?;
                // Only the type-wide absence proof covers values consumed
                // earlier; an identity or quantity policy speaks for its own
                // operand alone.
                if destroy.policy == DestructionPolicy::SingletonType {
                    return match state {
                        Some(state) => self.prove_absent(state, destroy.span).map(Some),
                        None => Ok(None),
                    };
                }
                state
            }
            Expr::ReplaceRelation(relation) => {
                let mut state = self.each(relation.value_exprs(), Some(entered))?;
                // The relation continues its Cell type into the successor.
                if let Some(state) = state.as_mut()
                    && let Some(ActionDisposition::Continued(type_name)) = self.dispositions.get(&site(relation.span))
                {
                    state.produces(self.action, type_name, expr_span(expr))?;
                }
                state
            }
            Expr::CreateUnique(create) => {
                let mut state = self.each(create.fields.iter().map(|(_, value)| value), Some(entered))?;
                state = self.each(create.lock.as_deref(), state)?;
                if let Some(state) = state.as_mut() {
                    for (_, field) in &create.fields {
                        state.output_field(field);
                    }
                    state.produces(self.action, &create.ty, expr_span(expr))?;
                }
                state
            }
            Expr::ReplaceUnique(replace) => {
                let state = self.expr(&replace.expr, Some(entered))?;
                let mut state = self.each(replace.fields.iter().map(|(_, value)| value), state)?;
                // The unique replacement continues its Cell type.
                if let Some(state) = state.as_mut() {
                    state.produces(self.action, &replace.ty, expr_span(expr))?;
                }
                state
            }
            Expr::Preserve(_) => Some(entered),
            Expr::RequireBlock(require_block) => {
                let mut state = self.each(&require_block.expressions, Some(entered))?;
                if let Some(state) = state.as_mut() {
                    for predicate in &require_block.expressions {
                        self.constrains(predicate, state);
                    }
                }
                state
            }
            Expr::Claim(claim) => self.expr(&claim.receipt, Some(entered))?,
            Expr::Settle(settle) => self.expr(&settle.expr, Some(entered))?,
            Expr::Assert(assert) => self.expr(&assert.condition, Some(entered))?,
            Expr::Tuple(elements) | Expr::Array(elements) => self.each(elements, Some(entered))?,
            Expr::Cast(cast) => self.expr(&cast.expr, Some(entered))?,
            Expr::Range(range) => {
                let state = self.expr(&range.start, Some(entered))?;
                self.expr(&range.end, state)?
            }
            Expr::StructInit(init) => self.each(init.value_exprs(), Some(entered))?,
            Expr::StdlibCall(call) => self.each(&call.args, Some(entered))?,
            Expr::Integer(_) | Expr::Bool(_) | Expr::String(_) | Expr::ByteString(_) | Expr::Identifier(_) | Expr::ReadRef(_) => {
                Some(entered)
            }
        };
        Ok(state.filter(|_| !expression_fails_closed(expr)))
    }
}
