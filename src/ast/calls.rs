//! Complete source call traversal, shared by inference and lowering.
use super::*;
use std::collections::HashSet;

impl Expr {
    /// An optional third span element is a literal format attached to
    /// that read. A zero tag is reserved for the end of the format list.
    pub(crate) fn transaction_span_frame(&self) -> Option<u64> {
        let Expr::Tuple(fields) = self else { return None };
        let [_, _, Expr::String(label)] = fields.as_slice() else { return None };
        match label.as_str() {
            "raw" => Some(1),
            "u32-le" => Some(2),
            "u64-le" => Some(3),
            _ => None,
        }
    }
}

pub(crate) fn replace_relation_inner_exprs(relation: &ReplaceRelation) -> Vec<&Expr> {
    let mut inner = Vec::new();
    if let ReplaceLockTreatment::Exact(lock) | ReplaceLockTreatment::ExactHash(lock) = &relation.lock {
        inner.push(lock.as_ref());
    }
    match &relation.data {
        ReplaceDataTreatment::Fields(treatments) => {
            for treatment in treatments {
                if let ReplaceFieldTreatment::Assign(_, value) = treatment {
                    inner.push(value);
                }
            }
        }
        ReplaceDataTreatment::SameExcept(assigned) => {
            for (_, value) in assigned {
                inner.push(value);
            }
        }
    }
    inner
}

pub(crate) fn collect_call_names_from_stmts(stmts: &[Stmt], names: &mut HashSet<String>) {
    visit_calls_in_stmts(stmts, &mut |call| record_call_name(call, names));
}

pub(crate) fn collect_call_names_from_expr(expr: &Expr, names: &mut HashSet<String>) {
    visit_calls_in_expr(expr, &mut |call| record_call_name(call, names));
}

fn record_call_name(call: &CallExpr, names: &mut HashSet<String>) {
    if let Expr::Identifier(name) = call.func.as_ref() {
        names.insert(name.clone());
    }
}

pub(crate) fn visit_calls_in_stmts(stmts: &[Stmt], visit: &mut impl FnMut(&CallExpr)) {
    for stmt in stmts {
        visit_calls_in_stmt(stmt, visit);
    }
}

pub(crate) fn visit_calls_in_stmt(stmt: &Stmt, visit: &mut impl FnMut(&CallExpr)) {
    match stmt {
        Stmt::Lifecycle(value) => {
            for expression in value.value_exprs() {
                visit_calls_in_expr(expression, visit);
            }
        }
        Stmt::Expr(expr)
        | Stmt::Discard(expr)
        | Stmt::Let(LetStmt { value: expr, .. })
        | Stmt::Return(ReturnStmt { value: Some(expr), .. }) => {
            visit_calls_in_expr(expr, visit);
        }
        Stmt::If(if_stmt) => {
            visit_calls_in_expr(&if_stmt.condition, visit);
            visit_calls_in_stmts(&if_stmt.then_branch, visit);
            if let Some(else_branch) = &if_stmt.else_branch {
                visit_calls_in_stmts(else_branch, visit);
            }
        }
        Stmt::For(for_stmt) => {
            visit_calls_in_expr(&for_stmt.iterable, visit);
            visit_calls_in_stmts(&for_stmt.body, visit);
        }
        Stmt::While(while_stmt) => {
            visit_calls_in_expr(&while_stmt.condition, visit);
            visit_calls_in_stmts(&while_stmt.body, visit);
        }
        Stmt::Borrow(borrow_stmt) => visit_calls_in_stmts(&borrow_stmt.body, visit),
        Stmt::Return(ReturnStmt { value: None, .. }) => {}
        Stmt::Break(_) | Stmt::Continue(_) => {}
    }
}

pub(crate) fn visit_calls_in_expr(expr: &Expr, visit: &mut impl FnMut(&CallExpr)) {
    match expr {
        Expr::ReplaceRelation(relation) => {
            for value in replace_relation_inner_exprs(relation) {
                visit_calls_in_expr(value, visit);
            }
        }
        Expr::Call(call) => {
            visit(call);
            visit_calls_in_expr(&call.func, visit);
            for arg in &call.args {
                visit_calls_in_expr(arg, visit);
            }
        }
        Expr::Assign(assign) => {
            visit_calls_in_expr(&assign.target, visit);
            visit_calls_in_expr(&assign.value, visit);
        }
        Expr::Binary(binary) => {
            visit_calls_in_expr(&binary.left, visit);
            visit_calls_in_expr(&binary.right, visit);
        }
        Expr::Unary(unary) => visit_calls_in_expr(&unary.expr, visit),
        Expr::FieldAccess(field) => visit_calls_in_expr(&field.expr, visit),
        Expr::Index(index) => {
            visit_calls_in_expr(&index.expr, visit);
            visit_calls_in_expr(&index.index, visit);
        }
        Expr::Create(create) => {
            for (_, value) in &create.fields {
                visit_calls_in_expr(value, visit);
            }
            if let Some(lock) = &create.lock {
                visit_calls_in_expr(lock, visit);
            }
        }
        Expr::Consume(consume) => visit_calls_in_expr(&consume.expr, visit),
        Expr::Destroy(destroy) => visit_calls_in_expr(&destroy.expr, visit),
        Expr::Claim(claim) => visit_calls_in_expr(&claim.receipt, visit),
        Expr::Settle(settle) => visit_calls_in_expr(&settle.expr, visit),
        Expr::CreateUnique(cu) => {
            for (_, value) in &cu.fields {
                visit_calls_in_expr(value, visit);
            }
            if let Some(lock) = &cu.lock {
                visit_calls_in_expr(lock, visit);
            }
        }
        Expr::ReplaceUnique(ru) => {
            visit_calls_in_expr(&ru.expr, visit);
            for (_, value) in &ru.fields {
                visit_calls_in_expr(value, visit);
            }
        }
        Expr::Assert(assert_expr) => {
            visit_calls_in_expr(&assert_expr.condition, visit);
            visit_calls_in_expr(&assert_expr.message, visit);
        }
        Expr::Require(require_expr) => {
            visit_calls_in_expr(&require_expr.condition, visit);
            if let Some(message) = &require_expr.message {
                visit_calls_in_expr(message, visit);
            }
        }
        Expr::RequireBlock(require_block) => {
            for expr in &require_block.expressions {
                visit_calls_in_expr(expr, visit);
            }
        }
        Expr::Preserve(_) => {}
        Expr::Block(stmts) => visit_calls_in_stmts(stmts, visit),
        Expr::Tuple(items) | Expr::Array(items) => {
            for item in items {
                visit_calls_in_expr(item, visit);
            }
        }
        Expr::If(if_expr) => {
            visit_calls_in_expr(&if_expr.condition, visit);
            visit_calls_in_expr(&if_expr.then_branch, visit);
            visit_calls_in_expr(&if_expr.else_branch, visit);
        }
        Expr::Cast(cast) => visit_calls_in_expr(&cast.expr, visit),
        Expr::Range(range) => {
            visit_calls_in_expr(&range.start, visit);
            visit_calls_in_expr(&range.end, visit);
        }
        Expr::StructInit(init) => {
            for value in init.value_exprs() {
                visit_calls_in_expr(value, visit);
            }
        }
        Expr::Match(match_expr) => {
            visit_calls_in_expr(&match_expr.expr, visit);
            for arm in &match_expr.arms {
                visit_calls_in_expr(&arm.value, visit);
            }
        }
        Expr::Integer(_) | Expr::Bool(_) | Expr::String(_) | Expr::ByteString(_) | Expr::Identifier(_) | Expr::ReadRef(_) => {}
        Expr::StdlibCall(call) => {
            for arg in &call.args {
                visit_calls_in_expr(arg, visit);
            }
        }
    }
}
