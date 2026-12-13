use crate::ast::*;
use crate::error::{CompileError, Result, Span};
use std::collections::{HashMap, HashSet};

pub const FLOW_STATE_FIELD_NAME: &str = "state";

#[derive(Debug, Clone)]
struct FlowSpec {
    states: Vec<String>,
    edges: HashSet<(String, String)>,
    state_field_name: String,
    state_field_span: Option<Span>,
}

#[derive(Debug, Clone, Default)]
struct ActionStateContext {
    variable_flow_types: HashMap<String, String>,
    consumed_flow_types: HashSet<String>,
    integer_aliases: HashMap<String, u64>,
}

/// Validate declared flow transitions and statically check
/// flow-aware creates that can be decided from source.
pub fn check(module: &Module) -> Result<()> {
    let diagnostics = diagnostics(module);
    match diagnostics.into_iter().next() {
        Some(error) => Err(error),
        _ => Ok(()),
    }
}

/// Return all flow diagnostics that can be collected without parser recovery.
pub fn diagnostics(module: &Module) -> Vec<CompileError> {
    let mut diagnostics = Vec::new();
    let mut specs = HashMap::new();

    for item in &module.items {
        let Item::Flow(machine) = item else {
            continue;
        };
        let has_terminal_contract = !machine.initial_states.is_empty() || !machine.terminal_states.is_empty();
        if has_terminal_contract {
            if machine.initial_states.len() != 1 {
                diagnostics.push(CompileError::new(
                    format!("flow must declare exactly one initial state; found {}", machine.initial_states.len()),
                    machine.span,
                ));
                continue;
            }
            if machine.terminal_states.is_empty() {
                diagnostics.push(CompileError::new("flow must declare at least one terminal state", machine.span));
                continue;
            }
            let initial = normalise_flow_state_name(&machine.initial_states[0]);
            let terminals = machine.terminal_states.iter().map(|state| normalise_flow_state_name(state)).collect::<HashSet<_>>();
            if terminals.len() != machine.terminal_states.len() {
                diagnostics.push(CompileError::new("flow contains duplicate terminal states", machine.span));
                continue;
            }
            if terminals.contains(&initial) {
                diagnostics
                    .push(CompileError::new(format!("flow state '{}' cannot be both initial and terminal", initial), machine.span));
                continue;
            }
            if let Some(transition) =
                machine.transitions.iter().find(|transition| terminals.contains(&normalise_flow_state_name(&transition.from)))
            {
                diagnostics.push(CompileError::new(
                    format!("terminal state '{}' cannot have an outgoing transition", normalise_flow_state_name(&transition.from)),
                    transition.span,
                ));
                continue;
            }
        }
        let mut states = Vec::new();
        let mut edges = HashSet::new();
        for transition in &machine.transitions {
            let from = normalise_flow_state_name(&transition.from);
            let to = normalise_flow_state_name(&transition.to);
            for state in [&from, &to] {
                if !states.iter().any(|existing| existing == state) {
                    states.push(state.clone());
                }
            }
            edges.insert((from, to));
        }
        if states.len() < 2 {
            diagnostics.push(CompileError::new("flow must mention at least two states", machine.span));
            continue;
        }
        specs.insert(
            machine.target.base.clone(),
            FlowSpec { states, edges, state_field_name: machine.target.field.clone(), state_field_span: Some(machine.target.span) },
        );
    }

    for item in &module.items {
        match item {
            Item::Action(action) => {
                if let Err(error) = validate_action_state_edges(&specs, action) {
                    diagnostics.push(error);
                }
                let context = action_state_context(&specs, action);
                if let Err(error) = validate_stmt_list(&specs, &context, &action.body) {
                    diagnostics.push(error);
                }
            }
            Item::Function(function) => {
                if let Err(error) = validate_stmt_list(&specs, &ActionStateContext::default(), &function.body) {
                    diagnostics.push(error);
                }
            }
            Item::Lock(lock) => {
                if let Err(error) = validate_stmt_list(&specs, &ActionStateContext::default(), &lock.body) {
                    diagnostics.push(error);
                }
            }
            _ => {}
        }
    }

    diagnostics
}

fn normalise_flow_state_name(raw: &str) -> String {
    raw.rsplit_once("::").map_or(raw, |(_, state)| state).to_string()
}

fn action_state_context(specs: &HashMap<String, FlowSpec>, action: &ActionDef) -> ActionStateContext {
    let mut context = ActionStateContext::default();

    for param in &action.params {
        if let Type::Named(ty) = &param.ty
            && specs.contains_key(ty)
        {
            context.variable_flow_types.insert(param.name.clone(), ty.clone());
        }
    }

    collect_state_context_from_stmts(specs, &mut context, &action.body);
    context
}

fn validate_action_state_edges(specs: &HashMap<String, FlowSpec>, action: &ActionDef) -> Result<()> {
    for edge in &action.state_edges {
        if edge.from.is_empty() && edge.to.is_empty() {
            continue;
        }

        let Some(type_name) = action_param_flow_type(specs, action, &edge.path.base) else {
            continue;
        };
        let Some(output_type_name) = action_output_flow_type(specs, action, &edge.to_path.base) else {
            continue;
        };
        if type_name != output_type_name {
            continue;
        }
        let Some(spec) = specs.get(type_name) else {
            continue;
        };
        if edge.path.field != spec.state_field_name || edge.to_path.field != spec.state_field_name {
            continue;
        }

        let from = normalise_flow_state_name(&edge.from);
        let to = normalise_flow_state_name(&edge.to);
        if !spec.edges.contains(&(from.clone(), to.clone())) {
            return Err(CompileError::new(
                format!(
                    "action '{}' transition '{}.{} {} -> {}' is not declared in the flow",
                    action.name, type_name, spec.state_field_name, from, to
                ),
                edge.span,
            ));
        }
    }

    Ok(())
}

fn action_param_flow_type<'a>(specs: &HashMap<String, FlowSpec>, action: &'a ActionDef, binding: &str) -> Option<&'a str> {
    action.params.iter().find_map(|param| {
        if param.name == binding
            && let Type::Named(ty) = &param.ty
            && specs.contains_key(ty)
        {
            return Some(ty.as_str());
        }
        None
    })
}

fn action_output_flow_type<'a>(specs: &HashMap<String, FlowSpec>, action: &'a ActionDef, binding: &str) -> Option<&'a str> {
    action.outputs.iter().find_map(|output| {
        if output.name == binding
            && let Type::Named(ty) = &output.ty
            && specs.contains_key(ty)
        {
            return Some(ty.as_str());
        }
        None
    })
}

fn collect_state_context_from_stmts(specs: &HashMap<String, FlowSpec>, context: &mut ActionStateContext, stmts: &[Stmt]) {
    for stmt in stmts {
        match stmt {
            Stmt::Lifecycle(value) if matches!(value.as_ref(), LifecycleStmt::Fresh(_)) => {
                for expression in value.value_exprs() {
                    collect_state_context_from_expr(specs, context, expression);
                }
            }
            Stmt::Lifecycle(value) => {
                collect_state_context_from_stmts(specs, context, &value.kernel(None).expect("validated lifecycle policy"))
            }
            Stmt::Let(let_stmt) => {
                if let BindingPattern::Name(name) = &let_stmt.pattern {
                    if let Some(value) = integer_literal(&let_stmt.value) {
                        context.integer_aliases.insert(name.clone(), value);
                    }
                    if let Some(ty) = flow_expr_type(specs, context, &let_stmt.value) {
                        context.variable_flow_types.insert(name.clone(), ty);
                    } else if let Some(Type::Named(ty)) = &let_stmt.ty
                        && specs.contains_key(ty)
                    {
                        context.variable_flow_types.insert(name.clone(), ty.clone());
                    }
                }
                collect_state_context_from_expr(specs, context, &let_stmt.value);
            }
            Stmt::Expr(expr) | Stmt::Discard(expr) | Stmt::Return(ReturnStmt { value: Some(expr), .. }) => {
                collect_state_context_from_expr(specs, context, expr)
            }
            Stmt::Return(ReturnStmt { value: None, .. }) => {}
            Stmt::Break(_) | Stmt::Continue(_) => {}
            Stmt::If(if_stmt) => {
                collect_state_context_from_expr(specs, context, &if_stmt.condition);
                collect_state_context_from_stmts(specs, context, &if_stmt.then_branch);
                if let Some(else_branch) = &if_stmt.else_branch {
                    collect_state_context_from_stmts(specs, context, else_branch);
                }
            }
            Stmt::For(for_stmt) => {
                collect_state_context_from_expr(specs, context, &for_stmt.iterable);
                collect_state_context_from_stmts(specs, context, &for_stmt.body);
            }
            Stmt::While(while_stmt) => {
                collect_state_context_from_expr(specs, context, &while_stmt.condition);
                collect_state_context_from_stmts(specs, context, &while_stmt.body);
            }
            Stmt::Borrow(borrow_stmt) => collect_state_context_from_stmts(specs, context, &borrow_stmt.body),
        }
    }
}

fn collect_state_context_from_expr(specs: &HashMap<String, FlowSpec>, context: &mut ActionStateContext, expr: &Expr) {
    match expr {
        Expr::Consume(consume) => {
            if let Expr::Identifier(name) = consume.expr.as_ref()
                && let Some(ty) = context.variable_flow_types.get(name)
            {
                context.consumed_flow_types.insert(ty.clone());
            }
            collect_state_context_from_expr(specs, context, &consume.expr);
        }
        Expr::Create(create) => {
            for (_, value) in &create.fields {
                collect_state_context_from_expr(specs, context, value);
            }
            if let Some(lock) = &create.lock {
                collect_state_context_from_expr(specs, context, lock);
            }
        }
        Expr::CreateUnique(create) => {
            for (_, value) in &create.fields {
                collect_state_context_from_expr(specs, context, value);
            }
            if let Some(lock) = &create.lock {
                collect_state_context_from_expr(specs, context, lock);
            }
        }
        Expr::ReplaceUnique(replace) => {
            collect_state_context_from_expr(specs, context, &replace.expr);
            for (_, value) in &replace.fields {
                collect_state_context_from_expr(specs, context, value);
            }
        }
        Expr::Assign(assign) => {
            collect_state_context_from_expr(specs, context, &assign.target);
            collect_state_context_from_expr(specs, context, &assign.value);
        }
        Expr::Binary(bin) => {
            collect_state_context_from_expr(specs, context, &bin.left);
            collect_state_context_from_expr(specs, context, &bin.right);
        }
        Expr::Unary(unary) => collect_state_context_from_expr(specs, context, &unary.expr),
        Expr::Call(call) => {
            collect_state_context_from_expr(specs, context, &call.func);
            for arg in &call.args {
                collect_state_context_from_expr(specs, context, arg);
            }
        }
        Expr::FieldAccess(field) => collect_state_context_from_expr(specs, context, &field.expr),
        Expr::Index(index) => {
            collect_state_context_from_expr(specs, context, &index.expr);
            collect_state_context_from_expr(specs, context, &index.index);
        }
        Expr::Destroy(destroy) => collect_state_context_from_expr(specs, context, &destroy.expr),
        Expr::Claim(claim) => collect_state_context_from_expr(specs, context, &claim.receipt),
        Expr::Settle(settle) => collect_state_context_from_expr(specs, context, &settle.expr),
        Expr::Assert(assert_expr) => {
            collect_state_context_from_expr(specs, context, &assert_expr.condition);
            collect_state_context_from_expr(specs, context, &assert_expr.message);
        }
        Expr::Require(require_expr) => {
            collect_state_context_from_expr(specs, context, &require_expr.condition);
            if let Some(message) = &require_expr.message {
                collect_state_context_from_expr(specs, context, message);
            }
        }
        Expr::RequireBlock(require_block) => {
            for expr in &require_block.expressions {
                collect_state_context_from_expr(specs, context, expr);
            }
        }
        Expr::Preserve(_) => {}
        Expr::ReplaceRelation(_) => {}
        Expr::Block(stmts) => collect_state_context_from_stmts(specs, context, stmts),
        Expr::Tuple(items) | Expr::Array(items) => {
            for item in items {
                collect_state_context_from_expr(specs, context, item);
            }
        }
        Expr::If(if_expr) => {
            collect_state_context_from_expr(specs, context, &if_expr.condition);
            collect_state_context_from_expr(specs, context, &if_expr.then_branch);
            collect_state_context_from_expr(specs, context, &if_expr.else_branch);
        }
        Expr::Cast(cast) => collect_state_context_from_expr(specs, context, &cast.expr),
        Expr::Range(range) => {
            collect_state_context_from_expr(specs, context, &range.start);
            collect_state_context_from_expr(specs, context, &range.end);
        }
        Expr::StructInit(init) => {
            for value in init.value_exprs() {
                collect_state_context_from_expr(specs, context, value);
            }
        }
        Expr::Match(match_expr) => {
            collect_state_context_from_expr(specs, context, &match_expr.expr);
            for arm in &match_expr.arms {
                collect_state_context_from_expr(specs, context, &arm.value);
            }
        }
        Expr::Integer(_)
        | Expr::Bool(_)
        | Expr::String(_)
        | Expr::ByteString(_)
        | Expr::Identifier(_)
        | Expr::ReadRef(_)
        | Expr::StdlibCall(_) => {}
    }
}

fn flow_expr_type(specs: &HashMap<String, FlowSpec>, context: &ActionStateContext, expr: &Expr) -> Option<String> {
    match expr {
        Expr::Identifier(name) => context.variable_flow_types.get(name).cloned(),
        Expr::Create(create) if specs.contains_key(&create.ty) => Some(create.ty.clone()),
        Expr::Cast(cast) => flow_expr_type(specs, context, &cast.expr),
        _ => None,
    }
}

fn validate_stmt_list(specs: &HashMap<String, FlowSpec>, context: &ActionStateContext, stmts: &[Stmt]) -> Result<()> {
    for stmt in stmts {
        validate_state_transition_stmt(specs, context, stmt)?;
    }
    Ok(())
}

fn validate_state_transition_stmt(specs: &HashMap<String, FlowSpec>, context: &ActionStateContext, stmt: &Stmt) -> Result<()> {
    match stmt {
        Stmt::Lifecycle(value) => {
            if let LifecycleStmt::Fresh(fresh) = value.as_ref() {
                validate_state_transition_create(specs, context, &fresh.ty, &fresh.data_fields, fresh.span)?;
                for expression in value.value_exprs() {
                    validate_state_transition_expr(specs, context, expression)?;
                }
                Ok(())
            } else {
                validate_stmt_list(specs, context, &value.kernel(None)?)
            }
        }
        Stmt::Let(let_stmt) => validate_state_transition_expr(specs, context, &let_stmt.value),
        Stmt::Expr(expr) | Stmt::Discard(expr) => validate_state_transition_expr(specs, context, expr),
        Stmt::Return(ReturnStmt { value: Some(expr), .. }) => validate_state_transition_expr(specs, context, expr),
        Stmt::Return(ReturnStmt { value: None, .. }) => Ok(()),
        Stmt::Break(_) | Stmt::Continue(_) => Ok(()),
        Stmt::If(if_stmt) => {
            validate_state_transition_expr(specs, context, &if_stmt.condition)?;
            validate_stmt_list(specs, context, &if_stmt.then_branch)?;
            if let Some(else_branch) = &if_stmt.else_branch {
                validate_stmt_list(specs, context, else_branch)?;
            }
            Ok(())
        }
        Stmt::For(for_stmt) => {
            validate_state_transition_expr(specs, context, &for_stmt.iterable)?;
            validate_stmt_list(specs, context, &for_stmt.body)
        }
        Stmt::While(while_stmt) => {
            validate_state_transition_expr(specs, context, &while_stmt.condition)?;
            validate_stmt_list(specs, context, &while_stmt.body)
        }
        Stmt::Borrow(borrow_stmt) => validate_stmt_list(specs, context, &borrow_stmt.body),
    }
}

fn validate_state_transition_expr(specs: &HashMap<String, FlowSpec>, context: &ActionStateContext, expr: &Expr) -> Result<()> {
    match expr {
        Expr::Create(create) => {
            validate_state_transition_create(specs, context, &create.ty, &create.fields, create.span)?;
            for (_, value) in &create.fields {
                validate_state_transition_expr(specs, context, value)?;
            }
            if let Some(lock) = &create.lock {
                validate_state_transition_expr(specs, context, lock)?;
            }
            Ok(())
        }
        Expr::Assign(assign) => {
            validate_state_transition_expr(specs, context, &assign.target)?;
            validate_state_transition_expr(specs, context, &assign.value)
        }
        Expr::Binary(bin) => {
            validate_state_transition_expr(specs, context, &bin.left)?;
            validate_state_transition_expr(specs, context, &bin.right)
        }
        Expr::Unary(unary) => validate_state_transition_expr(specs, context, &unary.expr),
        Expr::Call(call) => {
            validate_state_transition_expr(specs, context, &call.func)?;
            for arg in &call.args {
                validate_state_transition_expr(specs, context, arg)?;
            }
            Ok(())
        }
        Expr::FieldAccess(field) => validate_state_transition_expr(specs, context, &field.expr),
        Expr::Index(index) => {
            validate_state_transition_expr(specs, context, &index.expr)?;
            validate_state_transition_expr(specs, context, &index.index)
        }
        Expr::Consume(consume) => validate_state_transition_expr(specs, context, &consume.expr),
        Expr::Destroy(destroy) => validate_state_transition_expr(specs, context, &destroy.expr),
        Expr::Claim(claim) => validate_state_transition_expr(specs, context, &claim.receipt),
        Expr::Settle(settle) => validate_state_transition_expr(specs, context, &settle.expr),
        Expr::CreateUnique(create) => {
            for (_, value) in &create.fields {
                validate_state_transition_expr(specs, context, value)?;
            }
            if let Some(lock) = &create.lock {
                validate_state_transition_expr(specs, context, lock)?;
            }
            Ok(())
        }
        Expr::ReplaceUnique(replace) => {
            validate_state_transition_expr(specs, context, &replace.expr)?;
            for (_, value) in &replace.fields {
                validate_state_transition_expr(specs, context, value)?;
            }
            Ok(())
        }
        Expr::Assert(assert_expr) => {
            validate_state_transition_expr(specs, context, &assert_expr.condition)?;
            validate_state_transition_expr(specs, context, &assert_expr.message)
        }
        Expr::Require(require_expr) => {
            validate_state_transition_expr(specs, context, &require_expr.condition)?;
            if let Some(message) = &require_expr.message {
                validate_state_transition_expr(specs, context, message)?;
            }
            Ok(())
        }
        Expr::RequireBlock(require_block) => {
            for expr in &require_block.expressions {
                validate_state_transition_expr(specs, context, expr)?;
            }
            Ok(())
        }
        Expr::Preserve(_) => Ok(()),
        Expr::ReplaceRelation(_) => Ok(()),
        Expr::Block(stmts) => validate_stmt_list(specs, context, stmts),
        Expr::Tuple(items) | Expr::Array(items) => {
            for item in items {
                validate_state_transition_expr(specs, context, item)?;
            }
            Ok(())
        }
        Expr::If(if_expr) => {
            validate_state_transition_expr(specs, context, &if_expr.condition)?;
            validate_state_transition_expr(specs, context, &if_expr.then_branch)?;
            validate_state_transition_expr(specs, context, &if_expr.else_branch)
        }
        Expr::Cast(cast) => validate_state_transition_expr(specs, context, &cast.expr),
        Expr::Range(range) => {
            validate_state_transition_expr(specs, context, &range.start)?;
            validate_state_transition_expr(specs, context, &range.end)
        }
        Expr::StructInit(init) => {
            for value in init.value_exprs() {
                validate_state_transition_expr(specs, context, value)?;
            }
            Ok(())
        }
        Expr::Match(match_expr) => {
            validate_state_transition_expr(specs, context, &match_expr.expr)?;
            for arm in &match_expr.arms {
                validate_state_transition_expr(specs, context, &arm.value)?;
            }
            Ok(())
        }
        Expr::Integer(_)
        | Expr::Bool(_)
        | Expr::String(_)
        | Expr::ByteString(_)
        | Expr::Identifier(_)
        | Expr::ReadRef(_)
        | Expr::StdlibCall(_) => Ok(()),
    }
}

fn validate_state_transition_create(
    specs: &HashMap<String, FlowSpec>,
    context: &ActionStateContext,
    ty: &str,
    fields: &[(String, Expr)],
    span: Span,
) -> Result<()> {
    let Some(spec) = specs.get(ty) else {
        return Ok(());
    };

    if spec.state_field_span.is_none() {
        return Ok(());
    }

    let Some((_, state_expr)) = fields.iter().find(|(name, _)| name == &spec.state_field_name) else {
        return Err(CompileError::new(format!("create of flow type '{ty}' must set its state field"), span));
    };

    let updates_existing = context.consumed_flow_types.contains(ty);
    let Some(state_index) = static_flow_state_value(state_expr, context, ty, &spec.states) else {
        if !updates_existing {
            return Err(CompileError::new(
                format!("initial create of flow type '{ty}' must use a statically known declared state"),
                span,
            ));
        }
        return Ok(());
    };

    if state_index as usize >= spec.states.len() {
        return Err(CompileError::new(
            format!("flow state index {} is out of range for '{}' with {} states", state_index, ty, spec.states.len()),
            span,
        ));
    }

    Ok(())
}

fn integer_literal(expr: &Expr) -> Option<u64> {
    match expr {
        Expr::Integer(value) => u64::try_from(*value).ok(),
        Expr::Cast(cast) => integer_literal(&cast.expr),
        _ => None,
    }
}

fn static_integer_value(expr: &Expr, context: &ActionStateContext) -> Option<u64> {
    match expr {
        Expr::Identifier(name) => context.integer_aliases.get(name).copied(),
        _ => integer_literal(expr),
    }
}

fn static_flow_state_value(expr: &Expr, context: &ActionStateContext, _type_name: &str, states: &[String]) -> Option<u64> {
    static_integer_value(expr, context).or_else(|| match expr {
        Expr::Identifier(name) => {
            let state_name = if let Some((qualified_type, state_name)) = name.rsplit_once("::") {
                let _ = qualified_type;
                state_name
            } else {
                name.as_str()
            };
            states.iter().position(|state| state == state_name).map(|index| index as u64)
        }
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{lexer, parser::Parser};

    fn parse_module(source: &str) -> Module {
        let tokens = lexer::lex(source.trim_start()).expect("lex source");
        Parser::new(&tokens).parse_module().expect("parse source")
    }

    #[test]
    fn fresh_state_validation_does_not_depend_on_an_explicit_identity_request() {
        for identity in ["", "identity(field(id))"] {
            let source = format!("module fresh_states; pub resource Note has store,create {identity} {{id:u64,state:u64,}} flow Note.state {{Live -> Closed;}} pub action mint(witness owner:Address,output next:Note) {{fresh next {{data {{id=7,state=0,}};lock=exact(owner);}}}}");
            assert!(super::diagnostics(&parse_module(&source)).is_empty());
            let invalid = source.replace("state=0", "state=99");
            assert!(super::diagnostics(&parse_module(&invalid)).iter().any(|error| error.message.contains("out of range")));
        }
    }

    #[test]
    fn diagnostics_reject_action_edge_absent_from_declared_flow() {
        let module = parse_module(
            r#"
module test;

pub enum OfferState {
    Live,
    Filled,
    Cancelled,
}

pub resource Offer has store {
    state: OfferState,
    amount: u64,
}

flow Offer.state {
    Live -> Filled;
}

pub action cancel(input input: Offer,  output output: Offer) {
    transition input.state: Live -> output.state: Cancelled;

        require input.amount == output.amount;
}
"#,
        );

        let diagnostics = super::diagnostics(&module);

        assert!(
            diagnostics.iter().any(|diagnostic| {
                diagnostic.message.contains("action 'cancel' transition 'Offer.state Live -> Cancelled' is not declared")
            }),
            "expected undeclared flow edge diagnostic, got: {diagnostics:?}"
        );
    }

    #[test]
    fn diagnostics_accept_declared_cyclic_flow_edge() {
        let module = parse_module(
            r#"
module test;

pub enum OfferState {
    Created,
    Live,
}

pub resource Offer has store {
    state: OfferState,
    amount: u64,
}

flow Offer.state {
    Created -> Live;
    Live -> Created;
}

pub action reset(input input: Offer,  output output: Offer) {
    transition input.state: Live -> output.state: Created;

        require input.amount == output.amount;
}
"#,
        );

        let diagnostics = super::diagnostics(&module);

        assert!(diagnostics.is_empty(), "declared cyclic flow edge should be accepted, got: {diagnostics:?}");
    }
}
