//! Structural invariants, separate from source and independent machine checks.
//! Locals are mutable locations; this is not SSA or a dominance proof.
use super::*;
use crate::error::DiagnosticCode;

fn invalid(detail: impl std::fmt::Display) -> CompileError {
    CompileError::without_span(format!("invalid executable IR: {detail}")).with_code(DiagnosticCode::E2105)
}

// Each artifact emits one implementation of the status-only transport. Mixing
// policies would silently change the meaning of another call to the same
// helper. A future per-call ABI could relax this restriction.
pub(crate) fn spawn_rejection(module: &IrModule) -> Result<Option<&crate::ast::ProtocolFailure>> {
    use cellscript_artifact_checker::runtime_contract::RuntimeHelper;
    let mut policy = None;
    let mut mapped = 0;
    let mut sites = 0;
    let mut names = HashMap::new();
    let mut codes = HashMap::new();
    let mut register = |failure: &crate::ast::ProtocolFailure| -> Result<()> {
        let name = failure.qualified_name();
        if failure.exit == 0
            || names.insert(name.clone(), failure.exit).is_some_and(|prior| prior != failure.exit)
            || codes.insert(failure.exit, name.clone()).is_some_and(|prior| prior != name)
        {
            return Err(invalid("zero or conflicting protocol failure assignment"));
        }
        Ok(())
    };
    for item in &module.items {
        let body = match item {
            IrItem::Function(value) => &value.body,
            IrItem::Action(value) => &value.body,
            IrItem::Lock(value) => &value.body,
            _ => continue,
        };
        for block in &body.blocks {
            if let Some(IrFailure::Protocol(failure)) = &block.failure {
                register(failure)?;
                if !block.instructions.is_empty() || !matches!(block.terminator, IrTerminator::Return(_)) {
                    return Err(invalid("a protocol rejection must be a terminal block"));
                }
            }
            sites += block
                .instructions
                .iter()
                .filter(|op| {
                    matches!(op, IrInstruction::Call { func, .. } if matches!(func.runtime_helper(),Some(RuntimeHelper::CkbSpawnWaitCellDepHex4 | RuntimeHelper::CkbSpawnWaitCellDepNoArgs)))
                })
                .count();
        }
        let mut has_mapping = false;
        for call in &body.trusted_external_calls {
            let Some(rejection) = &call.child_rejection else { continue };
            if has_mapping {
                return Err(invalid("expected one mapped status-only invocation per callable"));
            }
            has_mapping = true;
            register(rejection)?;
            if call.operation != "spawn-wait"
                || !matches!(call.adapter.as_str(), "hex4-v1" | "no-args-v1")
                || rejection.code() == CellScriptRuntimeError::SyscallFailed.code()
                || policy.replace(rejection).is_some_and(|prior| prior != rejection)
            {
                return Err(invalid("child rejection requires one uniform nonzero status-only mapping distinct from syscall failure"));
            }
            mapped += 1;
        }
    }
    if mapped != 0 && sites != mapped {
        return Err(invalid("all status-only SPAWN/WAIT calls must use the same explicit child mapping"));
    }
    Ok(policy)
}

pub(crate) fn validate_structure(module: &IrModule) -> Result<()> {
    spawn_rejection(module)?;
    let declarations = module
        .items
        .iter()
        .filter_map(|item| match item {
            IrItem::TypeDef(value) => Some(value.name.as_str()),
            _ => None,
        })
        .chain(module.external_type_defs.iter().map(|value| value.name.as_str()))
        .chain(module.source_type_origins.keys().map(String::as_str));
    for name in declarations {
        if is_reserved_builtin_type_name(name) {
            return Err(invalid(format!("declaration '{name}' conflicts with a reserved builtin representation")));
        }
    }
    for (name, identity) in &module.nominal_identities {
        if is_reserved_builtin_type_name(name) && matches!(identity, Some(crate::resolve::ResolvedTypeIdentity::Nominal { .. })) {
            return Err(invalid(format!("nominal alias '{name}' conflicts with a reserved builtin representation")));
        }
    }
    for item in &module.items {
        let (name, params, body) = match item {
            IrItem::Action(value) => (&value.name, &value.params, &value.body),
            IrItem::Function(value) => (&value.name, &value.params, &value.body),
            IrItem::Lock(value) => (&value.name, &value.params, &value.body),
            _ => continue,
        };
        validate_body(module, name, params, body)?;
    }
    Ok(())
}

fn validate_body(module: &IrModule, name: &str, params: &[IrParam], body: &IrBody) -> Result<()> {
    if body.blocks.is_empty() {
        return Err(invalid(format!("callable '{name}' has no entry block")));
    }
    let mut blocks = HashSet::new();
    for block in &body.blocks {
        if !blocks.insert(block.id) {
            return Err(invalid(format!("callable '{name}' repeats block {}", block.id.0)));
        }
    }
    let mut locals = HashMap::<usize, IrType>::new();
    let mut variable = |var: &IrVar| {
        // Borrow views share backing storage. Empty vectors may acquire an
        // element type; two concrete types must still agree by declaration.
        let ty = backing_type(&var.ty);
        match locals.get(&var.id) {
            Some(old) if matches!(old, IrType::Vector(None)) && matches!(ty, IrType::Vector(Some(_))) => {
                locals.insert(var.id, ty.clone());
            }
            Some(old) if matches!(old, IrType::Vector(Some(_))) && matches!(ty, IrType::Vector(None)) => {}
            Some(old) if !resolved_types_equal(old, ty, &module.nominal_identities) => {
                return Err(invalid(format!(
                    "callable '{name}' gives local {} conflicting types '{}' and '{}'",
                    var.id,
                    old.source_text(),
                    ty.source_text()
                )));
            }
            None => {
                locals.insert(var.id, ty.clone());
            }
            _ => {}
        }
        Ok(())
    };
    let mut param_ids = HashSet::new();
    for param in params {
        if !param_ids.insert(param.binding.id) || param.ty != param.binding.ty {
            return Err(invalid(format!("callable '{name}' has an inconsistent parameter binding '{}'", param.name)));
        }
        variable(&param.binding)?;
    }
    for block in &body.blocks {
        for instruction in &block.instructions {
            super::visit_instruction_variables(instruction, &mut variable)?;
            if let IrInstruction::Unary { dest, op, operand } = instruction {
                validate_reference_result(module, name, dest, *op, operand)?;
            }
        }
        let target = |target: BlockId| {
            if !blocks.contains(&target) {
                return Err(invalid(format!("callable '{name}' block {} targets missing block {}", block.id.0, target.0)));
            }
            Ok(())
        };
        match &block.terminator {
            IrTerminator::Jump(id) => target(*id)?,
            IrTerminator::Branch { cond, then_block, else_block } => {
                target(*then_block)?;
                target(*else_block)?;
                match cond {
                    IrOperand::Var(var) if var.ty == IrType::Bool => variable(var)?,
                    IrOperand::Const(IrConst::Bool(_)) => {}
                    _ => return Err(invalid(format!("callable '{name}' block {} has a non-boolean branch", block.id.0))),
                }
            }
            IrTerminator::Return(Some(IrOperand::Var(var))) => variable(var)?,
            IrTerminator::Return(_) => {}
        }
    }
    validate_checked_casts(name, body)
}

fn validate_checked_casts(callable: &str, body: &IrBody) -> Result<()> {
    let moves = body
        .blocks
        .iter()
        .enumerate()
        .flat_map(|(block, value)| {
            value.instructions.iter().enumerate().filter_map(move |(index, instruction)| {
                let IrInstruction::Move { dest, src } = instruction else { return None };
                let source = src.ty();
                let range = checked_cast_range(&source, &dest.ty);
                let signed_source = source == IrType::I32 && unsigned_ir_bits(&dest.ty).is_some();
                if !signed_source && source != IrType::U128 && dest.ty != IrType::I32 {
                    return None;
                }
                (signed_source || range.is_some()).then_some((block, index, src, range))
            })
        })
        .collect::<Vec<_>>();
    if moves.is_empty() {
        return Ok(());
    }
    let graph = super::condition_fusion::ControlFlowGraph::new(&body.blocks);
    let mut incoming = vec![Vec::new(); body.blocks.len()];
    for (predecessor, targets) in graph.edges.iter().enumerate() {
        for target in targets.iter().flatten() {
            incoming[*target].push(predecessor);
        }
    }
    for (block, index, source, range) in moves {
        let fail = || invalid(format!("callable '{callable}' performs a numeric cast without its checked range branch"));
        // The move must immediately follow the successful check. Entry and
        // alternate edges could otherwise reach it with a different value.
        let [predecessor] = incoming[block].as_slice() else { return Err(fail()) };
        if block == 0 || index != 0 || !matches!(source, IrOperand::Var(_)) {
            return Err(fail());
        }
        let predecessor = &body.blocks[*predecessor];
        let IrTerminator::Branch { cond: IrOperand::Var(cond), then_block, else_block } = &predecessor.terminator else {
            return Err(fail());
        };
        let failure = &body.blocks[graph.indices[else_block]];
        if *then_block != body.blocks[block].id
            || failure.failure != Some(CellScriptRuntimeError::NumericOrDiscriminantInvalid.into())
            || !matches!(&failure.terminator, IrTerminator::Return(_))
        {
            return Err(fail());
        }
        let [prefix @ .., IrInstruction::Binary { dest, op, left, right }] = predecessor.instructions.as_slice() else {
            return Err(fail());
        };
        if dest.id != cond.id || left != source {
            return Err(fail());
        }
        let matches_range = match range {
            Some(CheckedCastRange::AtMost(maximum)) => *op == BinaryOp::Le && *right == IrOperand::Const(maximum),
            Some(CheckedCastRange::Nonnegative) => {
                *op == BinaryOp::Ge
                    && matches!(prefix.last(),
                        Some(IrInstruction::LoadConst { dest: zero, value: IrConst::U32(0) })
                            if zero.ty == IrType::I32 && matches!(right, IrOperand::Var(var) if var.id == zero.id))
            }
            None => false,
        };
        if !matches_range {
            return Err(fail());
        }
    }
    Ok(())
}

fn validate_reference_result(module: &IrModule, callable: &str, dest: &IrVar, op: UnaryOp, operand: &IrOperand) -> Result<()> {
    if !matches!(op, UnaryOp::Ref | UnaryOp::Deref) {
        return Ok(());
    }
    let input = match operand {
        IrOperand::Var(value) => value.ty.clone(),
        IrOperand::Const(value) => match value {
            IrConst::Unit => IrType::Unit,
            IrConst::U8(_) => IrType::U8,
            IrConst::U16(_) => IrType::U16,
            IrConst::U32(_) => IrType::U32,
            IrConst::U64(_) => IrType::U64,
            IrConst::U128(_) => IrType::U128,
            IrConst::Bool(_) => IrType::Bool,
            IrConst::Address(_) => IrType::Address,
            IrConst::Hash(_) => IrType::Hash,
            IrConst::Array(values) => IrType::Array(Box::new(IrType::U8), values.len()),
        },
    };
    let expected = match op {
        UnaryOp::Ref => IrType::Ref(Box::new(input)),
        UnaryOp::Deref => match input {
            IrType::Ref(inner) | IrType::MutRef(inner) => *inner,
            _ => return Err(invalid(format!("callable '{callable}' dereferences a non-reference operand"))),
        },
        _ => unreachable!("only reference operations are admitted above"),
    };
    if !resolved_types_equal(&dest.ty, &expected, &module.nominal_identities) {
        return Err(invalid(format!(
            "callable '{callable}' has a reference conversion result '{}', expected '{}'",
            dest.ty.source_text(),
            expected.source_text()
        )));
    }
    Ok(())
}

fn backing_type(ty: &IrType) -> &IrType {
    match ty {
        IrType::Ref(inner) | IrType::MutRef(inner) => backing_type(inner),
        ty => ty,
    }
}

#[cfg(test)]
mod tests;
