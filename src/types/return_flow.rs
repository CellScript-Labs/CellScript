use super::{expr_span, stmt_span, TypeChecker, TypeEnv};
use crate::ast::{statements_fail_closed, BindingPattern, Expr, MatchPattern, ReturnStmt, Stmt, Type};
use crate::error::{CompileError, Result, Span};

impl TypeChecker<'_> {
    pub(super) fn bind_pattern(&self, env: &mut TypeEnv, pattern: &BindingPattern, ty: &Type, is_mut: bool, span: Span) -> Result<()> {
        match pattern {
            BindingPattern::Name(name) => {
                if name == "_" {
                    if self.is_linear_type(ty) {
                        return Err(CompileError::new("wildcard binding cannot discard a linear value", span));
                    }
                    return Ok(());
                }
                let is_linear = self.is_linear_type(ty);
                env.bind_new(name.clone(), ty.clone(), is_linear, is_mut, span)?;
                if self.collection_owner(ty).is_some() {
                    env.affine_owners.insert(name.clone());
                }
                Ok(())
            }
            BindingPattern::Wildcard => {
                if self.is_linear_type(ty) {
                    return Err(CompileError::new("wildcard binding cannot discard a linear value", span));
                }
                Ok(())
            }
            BindingPattern::Tuple(items) => {
                let Type::Tuple(types) = ty else {
                    return Err(CompileError::new("tuple binding requires a tuple value", span));
                };
                if items.len() != types.len() {
                    return Err(CompileError::new(
                        format!("tuple binding arity mismatch: pattern has {}, value has {}", items.len(), types.len()),
                        span,
                    ));
                }
                for (item, item_ty) in items.iter().zip(types.iter()) {
                    self.bind_pattern(env, item, item_ty, is_mut, span)?;
                }
                Ok(())
            }
            BindingPattern::Record(match_pattern) | BindingPattern::Required(match_pattern) => {
                if is_mut
                    || self.is_linear_type(ty)
                    || self.type_contains_reference(ty)
                    || self.collection_owner(ty).is_some()
                    || Self::base_type_name(ty).is_some_and(|name| self.resolve_resource_policy(name).is_some())
                {
                    return Err(CompileError::new(
                        "pattern bindings require an immutable binding of an owned, non-linear value",
                        span,
                    ));
                }
                match (pattern, match_pattern) {
                    (BindingPattern::Record(_), MatchPattern::Struct { .. }) => {}
                    (BindingPattern::Required(_), MatchPattern::Variant { fields, .. })
                        if fields.iter().all(|field| matches!(field, MatchPattern::Binding(_) | MatchPattern::Wildcard)) => {}
                    _ => {
                        return Err(CompileError::new(
                            "expected a record binding or a single enum variant with named or wildcard payload slots",
                            span,
                        ))
                    }
                }
                let analysis = self.analyze_match_pattern(ty, match_pattern, span)?;
                if matches!(pattern, BindingPattern::Record(_)) && !analysis.irrefutable {
                    return Err(CompileError::new("record binding must cover every value of the declared type", span));
                }
                for (name, field_ty) in analysis.bindings {
                    if self.is_linear_type(&field_ty)
                        || self.type_contains_reference(&field_ty)
                        || self.collection_owner(&field_ty).is_some()
                    {
                        return Err(CompileError::new("pattern bindings require owned, non-linear fields", span));
                    }
                    self.bind_pattern(env, &BindingPattern::Name(name), &field_ty, false, span)?;
                }
                Ok(())
            }
        }
    }

    /// Only a callable that yields a value has a tail value: in a void
    /// callable the last expression is an ordinary statement, and treating it
    /// as returned would silently discharge whatever it names. A trailing
    /// `if`/`else` yields the value of the branch taken.
    pub(super) fn tail_stmt_is_value(&self, stmt: &Stmt) -> bool {
        matches!(stmt, Stmt::Expr(_) | Stmt::If(_)) && matches!(self.current_return_type, Some(Some(_)))
    }

    pub(super) fn mark_stmt_as_returned(&mut self, env: &mut TypeEnv, tail_base: &TypeEnv, stmt: &Stmt) -> Result<()> {
        match stmt {
            // A void callable has no tail value: its last expression is an
            // ordinary statement, and moving it here would silently discharge
            // whatever it names.
            Stmt::Expr(expr) if self.tail_stmt_is_value(stmt) => self.mark_expr_as_moved(env, expr),
            Stmt::Return(ReturnStmt { value: Some(_), .. }) => Ok(()),
            Stmt::If(if_stmt) if matches!(self.current_return_type, Some(Some(_))) => {
                let Some(else_branch) = &if_stmt.else_branch else {
                    return Ok(());
                };
                let then_env = self.branch_env_with_tail_return(tail_base, &if_stmt.then_branch)?;
                let else_env = self.branch_env_with_tail_return(tail_base, else_branch)?;
                let mut merged = tail_base.clone();
                merged.merge_branch_linear_states(&then_env, true, Some(&else_env), true, if_stmt.span)?;
                *env = merged;
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn branch_env_with_tail_return(&mut self, base_env: &TypeEnv, branch: &[Stmt]) -> Result<TypeEnv> {
        let mut branch_env = base_env.child();
        let Some((last, prefix)) = branch.split_last() else {
            return Ok(branch_env);
        };
        for stmt in prefix {
            self.check_stmt(&mut branch_env, stmt)?;
        }
        let tail_base = branch_env.clone();
        self.check_stmt_at(&mut branch_env, last, true)?;
        self.mark_stmt_as_returned(&mut branch_env, &tail_base, last)?;
        // The yielded value has just left the branch; anything else the branch
        // introduced must already have been discharged.
        if !statements_fail_closed(branch) {
            branch_env.check_linear_complete()?;
        }
        Ok(branch_env)
    }

    pub(super) fn stmts_always_return(&self, stmts: &[Stmt]) -> bool {
        stmts.iter().any(|stmt| self.stmt_always_returns(stmt))
    }

    pub(super) fn stmt_always_returns(&self, stmt: &Stmt) -> bool {
        match stmt {
            Stmt::Return(_) => true,
            Stmt::If(if_stmt) => {
                let Some(else_branch) = &if_stmt.else_branch else {
                    return false;
                };
                self.stmts_always_return(&if_stmt.then_branch) && self.stmts_always_return(else_branch)
            }
            Stmt::Expr(Expr::Block(stmts)) | Stmt::Discard(Expr::Block(stmts)) => self.stmts_always_return(stmts),
            Stmt::Borrow(borrow_stmt) => self.stmts_always_return(&borrow_stmt.body),
            _ => false,
        }
    }

    pub(super) fn check_body_returns_or_tail_expr(
        &mut self,
        kind: &str,
        name: &str,
        body: &[Stmt],
        return_type: &Type,
        span: Span,
        env: &TypeEnv,
    ) -> Result<()> {
        if self.body_returns_or_tail_expr(body, return_type, env)? {
            return Ok(());
        }

        Err(CompileError::new(format!("{} '{}' with a return type must return a value on all paths", kind, name), span))
    }

    fn body_returns_or_tail_expr(&mut self, body: &[Stmt], return_type: &Type, env: &TypeEnv) -> Result<bool> {
        if self.stmts_always_return(body) {
            return Ok(true);
        }

        let Some((last, prefix)) = body.split_last() else {
            return Ok(false);
        };
        let mut tail_env = env.clone();
        for stmt in prefix {
            self.check_stmt(&mut tail_env, stmt)?;
        }

        if let Stmt::Expr(expr) = last {
            let tail_ty = self.infer_expr_with_expected_type(&mut tail_env, expr, return_type, expr_span(expr))?;
            if self.initializer_types_equal(&tail_ty, return_type) {
                return Ok(true);
            }
            return Err(CompileError::new(
                format!("tail expression type mismatch: expected {:?}, found {:?}", return_type, tail_ty),
                expr_span(expr),
            ));
        }

        if let Stmt::If(if_stmt) = last {
            let Some(else_branch) = &if_stmt.else_branch else {
                return Ok(false);
            };
            let then_ok = self.body_returns_or_tail_expr(&if_stmt.then_branch, return_type, &tail_env.child())?;
            let else_ok = self.body_returns_or_tail_expr(else_branch, return_type, &tail_env.child())?;
            return Ok(then_ok && else_ok);
        }

        Ok(false)
    }

    pub(super) fn infer_lock_terminal_stmt(&mut self, env: &mut TypeEnv, stmt: &Stmt) -> Result<Type> {
        match stmt {
            Stmt::Expr(expr) => self.infer_expr(env, expr),
            Stmt::Return(ReturnStmt { value: Some(expr), .. }) => self.infer_expr(env, expr),
            Stmt::If(if_stmt) => {
                let cond_ty = self.infer_expr(env, &if_stmt.condition)?;
                if !self.is_bool_type(&cond_ty) {
                    return Err(CompileError::new("if condition must be boolean", if_stmt.span));
                }
                let mut then_env = env.child();
                let then_ty = if let Some(stmt) = if_stmt.then_branch.last() {
                    for stmt in &if_stmt.then_branch[..if_stmt.then_branch.len().saturating_sub(1)] {
                        self.check_stmt(&mut then_env, stmt)?;
                    }
                    self.infer_lock_terminal_stmt(&mut then_env, stmt)?
                } else {
                    return Err(CompileError::new("lock if branch must end with a bool expression", if_stmt.span));
                };
                let else_branch = if_stmt
                    .else_branch
                    .as_ref()
                    .ok_or_else(|| CompileError::new("lock if statement must have an else branch", if_stmt.span))?;
                let mut else_env = env.child();
                let else_ty = if let Some(stmt) = else_branch.last() {
                    for stmt in &else_branch[..else_branch.len().saturating_sub(1)] {
                        self.check_stmt(&mut else_env, stmt)?;
                    }
                    self.infer_lock_terminal_stmt(&mut else_env, stmt)?
                } else {
                    return Err(CompileError::new("lock else branch must end with a bool expression", if_stmt.span));
                };
                if !self.types_equal(&then_ty, &else_ty) {
                    return Err(CompileError::new("lock branches must return matching types", if_stmt.span));
                }
                Ok(then_ty)
            }
            _ => Err(CompileError::new("lock body must end with an expression or explicit return", stmt_span(stmt))),
        }
    }
}
