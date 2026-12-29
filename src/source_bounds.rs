//! Checked unsigned arithmetic for source bounds and named scalar constants.
use crate::ast::{
    BinaryOp, BoundExpr, BoundOp, BoundReference, CallExpr, ConstDef, Expr, Item, Module, Type, TypeArgument, UnsignedBound,
    ValueCollectionKind,
};
use crate::error::{CompileError, DiagnosticCode, Result, Span};
use crate::resolve::{ConstantDef, ModuleResolver};
use std::collections::HashMap;

const MAX_BOUND_REFERENCE_DEPTH: usize = 32;

pub(crate) fn resolve(bound: &UnsignedBound, module: &str, resolver: &ModuleResolver) -> Result<u128> {
    match bound {
        UnsignedBound::Literal(value) => Ok(*value),
        UnsignedBound::Reference(reference) => {
            resolve_reference(reference, module, &|scope, path| resolver.resolve_constant_with_module(scope, path), Some(resolver))
                .map(|(_, value)| value)
        }
    }
}

pub(crate) fn witness_maximum(
    name: &str,
    call: &CallExpr,
    module: &str,
    resolver: Option<&ModuleResolver>,
    local_constants: &HashMap<String, ConstDef>,
    is_local_binding: impl Fn(&str) -> bool,
) -> Result<u64> {
    let maximum = unsigned_argument(name, call, (1, "maximum_bytes"), module, resolver, local_constants, is_local_binding)?;
    let limit = crate::ast::MAX_WITNESS_BYTES_VIEW;
    if maximum > u128::from(limit) {
        return Err(error(format!("{name} maximum_bytes must be in 0..={limit}"), call.span));
    }
    Ok(maximum as u64)
}

pub(crate) fn witness_policy_tag(
    call: &CallExpr,
    module: &str,
    resolver: Option<&ModuleResolver>,
    local_constants: &HashMap<String, ConstDef>,
    is_local_binding: impl Fn(&str) -> bool,
) -> Result<u64> {
    const NAME: &str = "witness::type_policy_args_blake2b";
    let tag = unsigned_argument(NAME, call, (1, "tag"), module, resolver, local_constants, is_local_binding)?;
    if tag > u128::from(u32::MAX) {
        return Err(error(format!("{NAME} tag exceeds the policy witness u32 range"), call.span));
    }
    Ok(tag as u64)
}

pub(crate) fn child_result_width(
    name: &str,
    call: &CallExpr,
    module: &str,
    resolver: Option<&ModuleResolver>,
    local_constants: &HashMap<String, ConstDef>,
    is_local_binding: impl Fn(&str) -> bool,
) -> Result<u64> {
    let maximum = u128::from(cellscript_artifact_checker::runtime_contract::MAX_CHILD_RESULT_BYTES);
    let width = unsigned_argument(name, call, (2, "result_bytes"), module, resolver, local_constants, is_local_binding)?;
    if !(1..=maximum).contains(&width) {
        return Err(error(format!("{name} result_bytes must be in 1..={maximum}"), call.span));
    }
    Ok(width as u64)
}

pub(crate) fn bip340_dep_index(
    call: &CallExpr,
    module: &str,
    resolver: Option<&ModuleResolver>,
    local_constants: &HashMap<String, ConstDef>,
    is_local_binding: impl Fn(&str) -> bool,
) -> Result<u64> {
    const NAME: &str = "verifier::btc::bip340::require_signature_from_cell_dep";
    let index = unsigned_argument(NAME, call, (0, "dep_index"), module, resolver, local_constants, is_local_binding)?;
    if index > 63 {
        return Err(error(format!("{NAME} dep_index must be in 0..=63"), call.span));
    }
    Ok(index as u64)
}

/// The bytes of a hash the compiler can see: `Hash::zero()`,
/// `Hash::from_bytes(<32-byte literal>)`, or a module constant of either.
/// A hash the transaction supplies never qualifies: the spender writes the
/// transaction, so a check against it would name whatever verifier the
/// spender prefers.
pub(crate) fn compile_time_hash(
    expr: &Expr,
    label: &str,
    module: &str,
    resolver: Option<&ModuleResolver>,
    local_constants: &HashMap<String, ConstDef>,
    is_local_binding: impl Fn(&str) -> bool,
) -> Result<[u8; 32]> {
    let mut active = Vec::new();
    compile_time_hash_in(expr, label, module, resolver, local_constants, &is_local_binding, &mut active)
}

fn compile_time_hash_in(
    expr: &Expr,
    label: &str,
    owner: &str,
    resolver: Option<&ModuleResolver>,
    local_constants: &HashMap<String, ConstDef>,
    is_local_binding: &impl Fn(&str) -> bool,
    active: &mut Vec<(String, String)>,
) -> Result<[u8; 32]> {
    let unsupported = || {
        error(
            format!(
                "{label} must be a compile-time hash: Hash::zero(), Hash::from_bytes(<32-byte literal>) or a Hash module constant; \
                 a hash read from the transaction would let the spender name what is checked"
            ),
            expr.span(),
        )
    };
    match expr {
        Expr::Call(call) => match call.func.as_ref() {
            Expr::Identifier(name) if name == "Hash::zero" && call.args.is_empty() => Ok([0; 32]),
            Expr::Identifier(name) if name == "Hash::from_bytes" && call.args.len() == 1 => {
                let Expr::ByteString(bytes) = &call.args[0] else { return Err(unsupported()) };
                bytes.as_slice().try_into().map_err(|_| error(format!("{label} must be a 32-byte hash literal"), call.span))
            }
            _ => Err(unsupported()),
        },
        Expr::Identifier(path) => {
            if is_local_binding(path) {
                return Err(unsupported());
            }
            let identity = (owner.to_string(), path.clone());
            if active.contains(&identity) || active.len() >= MAX_BOUND_REFERENCE_DEPTH {
                return Err(error(format!("cyclic hash constant reference to '{path}'"), expr.span()));
            }
            let (defining_module, constant) =
                constant_definition(owner, resolver, local_constants, owner, path).ok_or_else(unsupported)?;
            if constant.ty != Type::Hash {
                return Err(error(format!("{label} constant '{path}' must have type Hash"), expr.span()));
            }
            active.push(identity);
            let bytes =
                compile_time_hash_in(&constant.value, label, &defining_module, resolver, local_constants, is_local_binding, active);
            active.pop();
            bytes
        }
        _ => Err(unsupported()),
    }
}

/// Resolve local declarations before following imports in their defining scope.
/// The type checker and IR must see the same aliases as bound evaluation.
pub(crate) fn constant_definition(
    module: &str,
    resolver: Option<&ModuleResolver>,
    local_constants: &HashMap<String, ConstDef>,
    scope: &str,
    path: &str,
) -> Option<(String, ConstantDef)> {
    if scope == module {
        let local = path.strip_prefix(module).and_then(|suffix| suffix.strip_prefix("::")).unwrap_or(path);
        if let Some(constant) = local_constants.get(local) {
            return Some((
                module.to_string(),
                ConstantDef { name: constant.name.clone(), ty: constant.ty.clone(), value: constant.value.clone() },
            ));
        }
    }
    resolver?.resolve_constant_with_module(scope, path)
}

fn unsigned_argument(
    name: &str,
    call: &CallExpr,
    (index, label): (usize, &str),
    module: &str,
    resolver: Option<&ModuleResolver>,
    local_constants: &HashMap<String, ConstDef>,
    is_local_binding: impl Fn(&str) -> bool,
) -> Result<u128> {
    Ok(match call.args.get(index) {
        Some(Expr::Integer(value)) => *value,
        Some(Expr::Identifier(path)) if !is_local_binding(path) => {
            let lookup = |scope: &str, path: &str| constant_definition(module, resolver, local_constants, scope, path);
            let reference = BoundReference { expr: BoundExpr::Name(path.clone()), span: call.span };
            let (ty, value) = resolve_reference(&reference, module, &lookup, resolver)
                .map_err(|cause| error(format!("{name} {label}: {}", cause.message), call.span))?;
            if ty != Type::U64 {
                return Err(error(format!("{name} {label} constant must have type u64"), call.span));
            }
            value
        }
        _ => return Err(error(format!("{name} {label} must be an integer literal or a u64 module constant"), call.span)),
    })
}

fn error(message: impl Into<String>, span: Span) -> CompileError {
    CompileError::new(message, span).with_code(DiagnosticCode::E2111)
}

fn resolve_reference(
    reference: &BoundReference,
    module: &str,
    lookup: &impl Fn(&str, &str) -> Option<(String, ConstantDef)>,
    resolver: Option<&ModuleResolver>,
) -> Result<(Type, u128)> {
    let mut evaluator = Evaluator { lookup, resolver, active: Vec::new(), span: reference.span, remaining: 4096 };
    evaluator.evaluate(&reference.expr, module, u128::MAX, 0)
}

pub(crate) fn unsigned_constant(
    name: &str,
    module: &str,
    span: Span,
    lookup: impl Fn(&str, &str) -> Option<(String, ConstantDef)>,
) -> Result<u128> {
    let reference = BoundReference { expr: BoundExpr::Name(name.into()), span };
    // Type checking and lowering receive already elaborated constant expressions.
    resolve_reference(&reference, module, &lookup, None).map(|(_, n)| n)
}

struct Evaluator<'a, F> {
    lookup: &'a F,
    resolver: Option<&'a ModuleResolver>,
    active: Vec<(String, String)>,
    span: Span,
    remaining: usize,
}

fn constant_expr(value: &Expr, span: Span, depth: usize, size: &mut dyn FnMut(&CallExpr, usize) -> Result<u128>) -> Result<BoundExpr> {
    if depth > 64 {
        return Err(error("unsigned constant expression exceeds its depth limit", span));
    }
    let unsupported = || error("only unsigned arithmetic is supported. Other expressions are not evaluated", span);
    Ok(match value {
        Expr::Integer(value) => BoundExpr::Literal(*value),
        Expr::Cast(_) => {
            return Err(error("casts are unavailable in unsigned constants. Use a literal or arithmetic at the declared width", span))
        }
        Expr::Identifier(name) => BoundExpr::Name(name.clone()),
        Expr::Call(call) if matches!(call.func.as_ref(), Expr::Identifier(name) if name == crate::wire::SIZE) => {
            BoundExpr::Literal(size(call, depth)?)
        }
        Expr::Binary(binary) => {
            let op = match binary.op {
                BinaryOp::Add => BoundOp::Add,
                BinaryOp::Sub => BoundOp::Sub,
                BinaryOp::Mul => BoundOp::Mul,
                BinaryOp::Div => BoundOp::Div,
                BinaryOp::Mod => BoundOp::Rem,
                _ => return Err(unsupported()),
            };
            BoundExpr::Binary(
                op,
                Box::new(constant_expr(&binary.left, span, depth + 1, size)?),
                Box::new(constant_expr(&binary.right, span, depth + 1, size)?),
            )
        }
        _ => return Err(unsupported()),
    })
}

impl<F: Fn(&str, &str) -> Option<(String, ConstantDef)>> Evaluator<'_, F> {
    fn evaluate(&mut self, expr: &BoundExpr, module: &str, limit: u128, depth: usize) -> Result<(Type, u128)> {
        if depth > 96 || self.remaining == 0 {
            return Err(error("unsigned bound arithmetic exceeds its evaluation budget", self.span));
        }
        self.remaining -= 1;
        let pair = match expr {
            BoundExpr::Literal(n) => (Type::U128, *n),
            BoundExpr::Name(path) => self.named(path, module, depth)?,
            BoundExpr::Binary(op, left, right) => {
                let (_, a) = self.evaluate(left, module, limit, depth + 1)?;
                let (_, b) = self.evaluate(right, module, limit, depth + 1)?;
                let value = op.checked(a, b).ok_or_else(|| {
                    error(
                        match op {
                            BoundOp::Div | BoundOp::Rem => "division or remainder by zero in unsigned bound",
                            BoundOp::Sub => "unsigned bound subtraction underflow",
                            _ => "unsigned bound arithmetic overflow",
                        },
                        self.span,
                    )
                })?;
                (Type::U128, value)
            }
        };
        if pair.1 > limit {
            return Err(error("unsigned bound exceeds its declared scalar type", self.span));
        }
        Ok(pair)
    }

    fn named(&mut self, path: &str, module: &str, depth: usize) -> Result<(Type, u128)> {
        if self.active.len() >= MAX_BOUND_REFERENCE_DEPTH {
            return Err(error(format!("unsigned bound references exceed the depth limit of {MAX_BOUND_REFERENCE_DEPTH}"), self.span));
        }
        let (owner, constant) = (self.lookup)(module, path)
            .ok_or_else(|| error(format!("unsigned bound '{path}' must name an accessible constant"), self.span))?;
        let identity = (owner.clone(), constant.name.clone());
        if self.active.contains(&identity) {
            return Err(error(format!("cyclic unsigned bound reference to '{}::{}'", owner, constant.name), self.span));
        }
        let maximum = match constant.ty {
            Type::U8 => u8::MAX as u128,
            Type::U16 => u16::MAX as u128,
            Type::U32 => u32::MAX as u128,
            Type::U64 => u64::MAX as u128,
            Type::U128 => u128::MAX,
            _ => {
                return Err(error(
                    format!("unsigned bound '{owner}::{}' requires an unsigned scalar constant", constant.name),
                    self.span,
                ))
            }
        };
        self.active.push(identity);
        let result =
            constant_expr(&constant.value, self.span, 0, &mut |call, offset| self.wire_size(call, &owner, depth + offset + 1))
                .and_then(|value| self.evaluate(&value, &owner, maximum, depth + 1));
        self.active.pop();
        Ok((constant.ty, result?.1))
    }

    fn wire_size(&mut self, call: &CallExpr, owner: &str, depth: usize) -> Result<u128> {
        let module = self
            .resolver
            .and_then(|resolver| resolver.module(owner))
            .ok_or_else(|| error("encoded_size requires the declaring module", call.span))?;
        let (size, work) = crate::wire::bound_width(module, call, &mut |bound, nesting| {
            let value = match bound {
                UnsignedBound::Literal(n) => *n,
                UnsignedBound::Reference(reference) => self.evaluate(&reference.expr, owner, u128::MAX, depth + nesting)?.1,
            };
            usize::try_from(value).map_err(|_| error("array size exceeds the supported platform range", call.span))
        })?;
        self.remaining = self
            .remaining
            .checked_sub(work)
            .ok_or_else(|| error("unsigned bound arithmetic exceeds its evaluation budget", call.span))?;
        Ok(size)
    }
}

/// The constructor owns its argument kinds. Ordinary nominal applications
/// retain type arguments, even when a type happens to share a constant's name.
pub(crate) fn is_unsigned_argument(constructor: &str, index: usize) -> bool {
    matches!(
        (constructor, index),
        ("NestedValues", 1..=3)
            | ("NestedBytesView", 0)
            | ("NestedRecordView", 1)
            | ("BoundedCellSet" | "BoundedList" | "WitnessBytesView", 1)
    )
}

pub(crate) fn resolve_policies(module: &Module, resolver: &ModuleResolver) -> Result<Module> {
    let mut normalized = module.clone();
    for item in &mut normalized.items {
        if let Item::BoundPolicy(policy) = item {
            let span = policy.span();
            *item = policy.clone().resolve(|bound| {
                let value = resolve(bound, &module.name, resolver)?;
                u32::try_from(value).map_err(|_| {
                    error(
                        "named policy bound must fit in u32",
                        match bound {
                            UnsignedBound::Reference(reference) => reference.span,
                            UnsignedBound::Literal(_) => span,
                        },
                    )
                })
            })?;
            validate_policy_bounds(item)?;
        }
        normalize_declaration_types(item, &module.name, resolver)?;
    }
    Ok(normalized)
}

pub(crate) fn validate_policy_bounds(item: &Item) -> Result<()> {
    match item {
        Item::DataShape(def) => crate::nested_values::validate_limits(def),
        Item::Collections(def) => {
            if !(64..=65536).contains(&def.bytes) || !def.bytes.is_multiple_of(16) || !(1..=256).contains(&def.allocations) {
                return Err(CompileError::new("collections requires 64–65536 aligned bytes and 1–256 allocation events", def.span));
            }
            if def.members.iter().any(|member| !(1..=1024).contains(&member.items)) {
                return Err(CompileError::new("collections member items must be between 1 and 1024", def.span));
            }
            Ok(())
        }
        Item::CellRoles(def) => {
            for (name, value, maximum) in [
                ("input_scan", def.limits.input_scan, 64),
                ("output_scan", def.limits.output_scan, 64),
                ("selected_per_side", def.limits.selected_per_side, 32),
                ("aggregate_bytes", def.limits.aggregate_bytes, 32768),
            ] {
                if !(1..=maximum).contains(&value) {
                    return Err(CompileError::new(format!("{name} must be within 1..={maximum}"), def.span));
                }
            }
            for role in &def.roles {
                if [role.inputs, role.outputs].into_iter().any(|(min, max)| min > max || max > 32) {
                    return Err(CompileError::new("role count interval must be ordered within 0..=32", role.span));
                }
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

pub(crate) fn unresolved_type(ty: &Type) -> bool {
    match ty {
        Type::ArrayBound(_, _) => true,
        Type::Array(inner, _) | Type::Ref(inner) | Type::MutRef(inner) => unresolved_type(inner),
        Type::Tuple(items) => items.iter().any(unresolved_type),
        Type::Applied(application) => application.arguments.iter().any(|argument| match argument {
            TypeArgument::UnsignedReference(_) => true,
            TypeArgument::Type(ty) => unresolved_type(ty),
            TypeArgument::UnsignedConstant(_) => false,
        }),
        Type::U8
        | Type::U16
        | Type::U32
        | Type::I32
        | Type::U64
        | Type::U128
        | Type::Bool
        | Type::Unit
        | Type::Address
        | Type::Hash
        | Type::Named(_)
        | Type::Selection(_) => false,
    }
}

pub(crate) fn collection_has_unresolved_types(def: &crate::ast::CollectionsDef) -> bool {
    def.members.iter().any(|member| match &member.kind {
        ValueCollectionKind::Vec(ty) | ValueCollectionKind::OrderedSet(ty) => unresolved_type(ty),
        ValueCollectionKind::OrderedMap { key, value } => unresolved_type(key) || unresolved_type(value),
    })
}

/// Normalize type nodes before template catalogs retain public signatures or
/// move a declaration into a requester's scope. This changes no wire identity:
/// the resulting nodes are the same literal types used by existing consumers.
pub(crate) fn normalize_type(ty: &Type, scope: &str, resolver: &ModuleResolver) -> Result<Type> {
    Ok(match ty {
        Type::ArrayBound(inner, bound) => {
            let value = resolve(bound, scope, resolver)?;
            let span = match bound {
                UnsignedBound::Reference(reference) => reference.span,
                UnsignedBound::Literal(_) => Span::default(),
            };
            let length = usize::try_from(value).map_err(|_| error("array size exceeds the supported platform range", span))?;
            Type::Array(Box::new(normalize_type(inner, scope, resolver)?), length)
        }
        Type::Array(inner, length) => Type::Array(Box::new(normalize_type(inner, scope, resolver)?), *length),
        Type::Tuple(items) => Type::Tuple(items.iter().map(|ty| normalize_type(ty, scope, resolver)).collect::<Result<Vec<_>>>()?),
        Type::Ref(inner) => Type::Ref(Box::new(normalize_type(inner, scope, resolver)?)),
        Type::MutRef(inner) => Type::MutRef(Box::new(normalize_type(inner, scope, resolver)?)),
        Type::Applied(application) => {
            let mut application = application.try_map_types(|ty| normalize_type(ty, scope, resolver))?;
            for argument in &mut application.arguments {
                if let TypeArgument::UnsignedReference(reference) = argument {
                    *argument =
                        TypeArgument::UnsignedConstant(resolve(&UnsignedBound::Reference(reference.clone()), scope, resolver)?);
                }
            }
            Type::Applied(Box::new(application))
        }
        Type::U8
        | Type::U16
        | Type::U32
        | Type::I32
        | Type::U64
        | Type::U128
        | Type::Bool
        | Type::Unit
        | Type::Address
        | Type::Hash
        | Type::Named(_)
        | Type::Selection(_) => ty.clone(),
    })
}

pub(crate) fn normalize_declaration_types(item: &mut Item, scope: &str, resolver: &ModuleResolver) -> Result<()> {
    use crate::ast::{Field, Param};
    let normalize = |ty: &mut Type| -> Result<()> {
        *ty = normalize_type(ty, scope, resolver)?;
        Ok(())
    };
    let fields = |fields: &mut [Field]| -> Result<()> { fields.iter_mut().try_for_each(|field| normalize(&mut field.ty)) };
    let params = |params: &mut [Param]| -> Result<()> { params.iter_mut().try_for_each(|param| normalize(&mut param.ty)) };
    match item {
        Item::Resource(def) => {
            fields(&mut def.fields)?;
            if let Some(ty) = &mut def.claim_output {
                normalize(ty)?;
            }
        }
        Item::Struct(def) => fields(&mut def.fields)?,
        Item::Enum(def) => {
            for variant in &mut def.variants {
                for ty in &mut variant.fields {
                    normalize(ty)?;
                }
            }
        }
        Item::Const(def) => normalize(&mut def.ty)?,
        Item::Action(def) => {
            params(&mut def.params)?;
            if let Some(ty) = &mut def.return_type {
                normalize(ty)?;
            }
            for output in &mut def.outputs {
                normalize(&mut output.ty)?;
            }
        }
        Item::Function(def) => {
            params(&mut def.params)?;
            if let Some(ty) = &mut def.return_type {
                normalize(ty)?;
            }
        }
        Item::Lock(def) => {
            params(&mut def.params)?;
            normalize(&mut def.return_type)?;
        }
        Item::DataShape(def) => normalize(&mut def.element)?,
        Item::Collections(def) => {
            for member in &mut def.members {
                match &mut member.kind {
                    ValueCollectionKind::Vec(ty) | ValueCollectionKind::OrderedSet(ty) => normalize(ty)?,
                    ValueCollectionKind::OrderedMap { key, value } => {
                        normalize(key)?;
                        normalize(value)?;
                    }
                }
            }
        }
        Item::CellRoles(def) => {
            for role in &mut def.roles {
                normalize(&mut role.schema)?;
            }
        }
        Item::BoundPolicy(_) | Item::Flow(_) | Item::Invariant(_) | Item::Use(_) => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{frontend, generics, CellScriptEdition, CompileOptions};
    const EDITION: CellScriptEdition = CellScriptEdition::Edition2027;

    fn options() -> CompileOptions {
        CompileOptions { edition: EDITION, target: Some("riscv64-elf".into()), ..Default::default() }
    }

    fn inject(source: &str, declarations: &str) -> String {
        let end = source.find("module ").unwrap();
        let end = end + source[end..].find(';').unwrap() + 1;
        format!("{}\n{declarations}\n{}", &source[..end], &source[end..])
    }

    #[test]
    fn unsigned_declarations_reject_invalid_values_before_ir_or_use() {
        for (statement, expected) in [
            ("const TAG: u8 = 0 as u8;", "declared width"),
            ("const TAG: u64 = 4 / 0;", "zero"),
            ("const TAG: u64 = 0 - 1;", "underflow"),
            ("const TAG: u64 = TAG;", "cyclic"),
        ] {
            for body in ["", "require TAG == TAG;"] {
                let source = format!("module limits;\n{statement}\npub action inspect() {{ {body} }}");
                let err = crate::compile(&source, options()).unwrap_err();
                assert_eq!(err.code, Some(DiagnosticCode::E2111), "{source}: {err:?}");
                assert_eq!(err.span.line, 2, "{source}: {err:?}");
                assert!(err.message.contains(expected), "{source}: {err:?}");
            }
        }
    }

    #[test]
    fn checked_layout_arithmetic_preserves_precedence_and_literal_identity() {
        let source = "module widths; const HEADER: u64 = 2; const BODY: u64 = 3 * 2;
            action inspect(witness bytes: [u8; HEADER + BODY / 2 * (4 - 2) % 5]) {
                require bytes.len() == BODY - 3;
            }";
        let parsed = frontend::parse(source, EDITION).unwrap();
        let formatted = crate::fmt::format_default(&parsed).unwrap();
        let reparsed = frontend::parse(&formatted, EDITION).unwrap();
        assert!(crate::ast::semantic_shape::SemanticEq::same_semantics(&parsed, &reparsed));
        let checked = crate::compile(source, options()).unwrap();
        let literal = crate::compile(&source.replace("HEADER + BODY / 2 * (4 - 2) % 5", "3"), options()).unwrap();
        checked.validate().unwrap();
        assert_eq!(checked.artifact_bytes, literal.artifact_bytes);
        assert_eq!(checked.metadata.interface_hash, literal.metadata.interface_hash);
    }

    #[test]
    fn named_sizes_compose_across_records_and_checked_array_arithmetic() {
        let source = "module widths;
            const SIZE: u64 = 2 * encoded_size::<Frame>() + 1;
            struct Frame has fixed, serializable { tag: u16, bytes: [u8; PREFIX + 3], }
            const PREFIX: u64 = encoded_size::<Prefix>();
            struct Prefix has fixed, serializable { index: u64, flags: u8, }
            pub action inspect(witness data: [u8; SIZE]) { require data[28] == 7; }";
        let literal = source
            .replace("2 * encoded_size::<Frame>() + 1", "29")
            .replace("encoded_size::<Prefix>()", "9")
            .replace("PREFIX + 3", "12")
            .replace("[u8; SIZE]", "[u8; 29]");
        let parsed = frontend::parse(source, EDITION).unwrap();
        let formatted = crate::fmt::format_default(&parsed).unwrap();
        let reparsed = frontend::parse(&formatted, EDITION).unwrap();
        assert!(crate::ast::semantic_shape::SemanticEq::same_semantics(&parsed, &reparsed));
        let inferred = crate::compile(source, options()).unwrap();
        let explicit = crate::compile(&literal, options()).unwrap();
        inferred.validate().unwrap();
        explicit.validate().unwrap();
        assert_eq!(inferred.artifact_bytes, explicit.artifact_bytes);
        assert_eq!(inferred.metadata.interface_hash, explicit.metadata.interface_hash);
    }

    #[test]
    fn named_sizes_use_the_schema_owners_private_and_imported_lengths() {
        let sources = [
            (
                "src/main.cell",
                "module main; use packets::WIDTH as N;
                const PAYLOAD: u64 = 30;
                pub action inspect(witness data: [u8; N]) { require data.len() == 11; }",
            ),
            (
                "src/packets.cell",
                "module packets; use fields::BODY as PAYLOAD;
                const FLAGS: u64 = 1;
                struct Frame has fixed, serializable { tag: u16, bytes: [u8; FLAGS + PAYLOAD], }
                pub const WIDTH: u64 = encoded_size::<Frame>();",
            ),
            ("src/fields.cell", "module fields; pub const BODY: u64 = encoded_size::<u64>();"),
        ]
        .into_iter()
        .map(|(path, source)| crate::InMemorySource { path: path.into(), source: source.into(), role: None })
        .collect::<Vec<_>>();
        let project = crate::source_loading::load_virtual_project_for_entry_diagnostics(&sources, "src/main.cell", EDITION).unwrap();
        let action = project
            .modules
            .iter()
            .flat_map(|m| &m.ast.items)
            .find_map(|item| match item {
                Item::Action(action) => Some(action),
                _ => None,
            })
            .unwrap();
        assert_eq!(action.params[0].ty, Type::Array(Box::new(Type::U8), 11));
        let report = crate::compile_sources_metadata_with_diagnostics(&sources, "src/main.cell", EDITION, None);
        assert!(report.metadata.is_some(), "{:?}", report.diagnostics);
    }

    #[test]
    fn size_and_array_dependencies_share_cycle_and_width_checks() {
        for (length, width, reason) in [
            ("SIZE", "u64", "cyclic"),
            ("SIZE + 1", "u64", "cyclic"),
            ("255", "u8", "declared scalar type"),
            ("4294967295", "u64", "addressable extent"),
            ("4 / 0", "u64", "zero"),
            ("MISSING", "u64", "accessible constant"),
        ] {
            let source = format!(
                "module widths;
                const SIZE: {width} = encoded_size::<Frame>();
                struct Frame has fixed, serializable {{ tag: u8, bytes: [u8; {length}], }}
                pub action inspect(witness data: [u8; SIZE]) {{}}"
            );
            let mut resolver = ModuleResolver::new();
            resolver.register_module(frontend::parse(&source, EDITION).unwrap()).unwrap();
            let bound = UnsignedBound::Reference(BoundReference { expr: BoundExpr::Name("SIZE".into()), span: Span::default() });
            let failure = resolve(&bound, "widths", &resolver).unwrap_err();
            assert!(failure.message.contains(reason), "{source}: {failure:?}");
        }
    }

    #[test]
    fn repeated_size_queries_charge_the_enclosing_bound_budget() {
        let mut source = String::from("module limits; struct L0 has fixed, serializable { value: u8, }");
        // Each L8 expands to 511 records and 256 scalar leaves. A single
        // query fits. Six queries in one expression exceed 4096 nodes.
        for level in 1..=8 {
            let child = level - 1;
            source.push_str(&format!("struct L{level} has fixed, serializable {{ left: L{child}, right: L{child}, }}"));
        }
        source.push_str("const WIDTH: u64 = encoded_size::<L8>();");
        let mut resolver = ModuleResolver::new();
        resolver.register_module(frontend::parse(&source, EDITION).unwrap()).unwrap();
        let width = BoundExpr::Name("WIDTH".into());
        let repeated = |n| {
            let expr = (1..n).fold(width.clone(), |left, _| BoundExpr::Binary(BoundOp::Add, Box::new(left), Box::new(width.clone())));
            resolve(&UnsignedBound::Reference(BoundReference { expr, span: Span::default() }), "limits", &resolver)
        };
        assert_eq!(repeated(5).unwrap(), 1280);
        assert!(repeated(6).unwrap_err().message.contains("evaluation budget"));
    }

    #[test]
    fn named_unsigned_bounds_arrays_preserve_normalized_types_and_executable_bytes() {
        for scalar in ["u8", "u16", "u32", "u64", "u128"] {
            let source = format!(
                "module bounds; pub const WIDTH: {scalar} = 4; pub action inspect(witness value: [u8; WIDTH]) {{ require value[0] == 7; }}"
            );
            let ast = frontend::parse(&source, EDITION).unwrap();
            let formatted = crate::fmt::format_default(&ast).unwrap();
            let reparsed = frontend::parse(&formatted, EDITION).unwrap();
            assert!(crate::ast::semantic_shape::SemanticEq::same_semantics(&ast, &reparsed));
            assert_eq!(formatted, crate::fmt::format_default(&reparsed).unwrap());
            let normalized = generics::monomorphize_for_edition(&ast, EDITION).unwrap();
            let Item::Action(action) = normalized.items.last().unwrap() else { panic!("missing action") };
            assert_eq!(action.params[0].ty, Type::Array(Box::new(Type::U8), 4));
            let named = crate::compile(&source, options()).unwrap();
            let literal = crate::compile(&source.replace("[u8; WIDTH]", "[u8; 4]"), options()).unwrap();
            named.validate().unwrap();
            literal.validate().unwrap();
            assert_eq!(named.artifact_bytes, literal.artifact_bytes, "{scalar}");
            assert_eq!(named.metadata.interface_hash, literal.metadata.interface_hash);
        }
    }

    #[test]
    fn named_unsigned_bounds_all_named_policy_families_keep_literal_execution() {
        let fixtures = [
            (
                include_str!("../tests/syntax_combo/seeds/named-data-shapes.cell"),
                "const ITEMS: u32 = 3; const PAYLOAD: u32 = 8; const ENCODED: u32 = 128;",
                vec![
                    ("items: 3", "items: ITEMS"),
                    ("payload_bytes: 8", "payload_bytes: PAYLOAD"),
                    ("encoded_bytes: 128", "encoded_bytes: ENCODED"),
                ],
            ),
            (
                include_str!("../tests/syntax_combo/seeds/named-collections.cell"),
                "const BYTES: u32 = 8192; const EVENTS: u32 = 32; const ITEMS: u32 = 64;",
                vec![("bytes: 8192", "bytes: BYTES"), ("allocations: 32", "allocations: EVENTS"), ("items: 64", "items: ITEMS")],
            ),
            (
                include_str!("../tests/syntax_combo/seeds/named-role-selection.cell"),
                "const SCAN: u32 = 64; const SELECTED: u32 = 32; const BYTES: u32 = 32768; const MIN: u32 = 1; const COUNT: u32 = 16;",
                vec![
                    ("input_scan: 64", "input_scan: SCAN"),
                    ("output_scan: 64", "output_scan: SCAN"),
                    ("selected_per_side: 32", "selected_per_side: SELECTED"),
                    ("aggregate_bytes: 32768", "aggregate_bytes: BYTES"),
                    ("1..=16", "MIN..=COUNT"),
                    ("0..=16", "0..=COUNT"),
                ],
            ),
        ];
        for (fixture, constants, replacements) in fixtures {
            let literal_source = inject(fixture, constants);
            let mut source = literal_source.clone();
            for (before, after) in replacements {
                assert!(source.contains(before));
                source = source.replace(before, after);
            }
            let ast = frontend::parse(&source, EDITION).unwrap();
            assert!(ast.items.iter().any(|item| matches!(item, Item::BoundPolicy(_))));
            let formatted = crate::fmt::format_default(&ast).unwrap();
            let reparsed = frontend::parse(&formatted, EDITION).unwrap();
            assert!(crate::ast::semantic_shape::SemanticEq::same_semantics(&ast, &reparsed));
            let named = crate::compile(&source, options()).unwrap();
            let literal = crate::compile(&literal_source, options()).unwrap();
            named.validate().unwrap();
            literal.validate().unwrap();
            assert_eq!(named.artifact_bytes, literal.artifact_bytes);
            assert_eq!(named.metadata.interface_hash, literal.metadata.interface_hash);
        }
    }

    #[test]
    fn named_unsigned_bounds_builtin_argument_kinds_normalize_without_nominal_guessing() {
        let source = "module bounds; const N: u32 = 3; const P: u32 = 8; const B: u32 = 128;
            struct Entry { id: u64, payload: Vec<u8>, }
            resource Note has store { id: u64, }
            struct Shapes { values: NestedValues<Vec<u8>, N, P, B>, bytes: NestedBytesView<P>,
                record: NestedRecordView<Entry, P>, inputs: BoundedCellSet<Note, N>,
                outputs: BoundedList<Note, N>, witness: WitnessBytesView<lock, B>, }
            action inspect() {}";
        let parsed = frontend::parse(source, EDITION).unwrap();
        let ast = generics::monomorphize_for_edition(&parsed, EDITION).unwrap();
        let Item::Struct(shapes) = &ast.items[5] else { panic!("missing shapes") };
        for field in &shapes.fields {
            assert!(!unresolved_type(&field.ty));
        }
        assert_eq!(shapes.fields[0].ty.source_text(), "NestedValues<Vec<u8>, 3, 8, 128>");
        // An ordinary generic declaration's parameter still denotes a type.
        let nominal = "module nominal; pub const N: u32 = 4; pub struct N { value: u64, } pub action inspect() {}";
        assert!(crate::compile(nominal, options()).is_err(), "same-name declarations must retain symbol checks");
    }

    #[test]
    fn named_unsigned_bounds_reject_non_scalar_expressions_cycles_overflow_and_unknown_names() {
        for (declarations, name, expected) in [
            ("const N: bool = true;", "N", "unsigned scalar"),
            ("const N: i32 = 4;", "N", "unsigned scalar"),
            ("const N: u8 = 256;", "N", "declared scalar type"),
            ("const N: u8 = 255 + 1 - 1;", "N", "declared scalar type"),
            ("", "1 - 2", "underflow"),
            ("", "3 / (1 - 1)", "zero"),
            ("", "4 % 0", "zero"),
            ("", "340282366920938463463374607431768211455 + 1", "overflow"),
            ("const N: u32 = f(); fn f() -> u32 { return 4; }", "N", "expressions are not evaluated"),
            ("const N: u32 = M; const M: u32 = N;", "N", "cyclic"),
            ("", "MISSING", "accessible constant"),
            ("const N: u128 = 18446744073709551616;", "N", "platform range"),
        ] {
            let source = format!("module invalid; {declarations} pub action inspect(witness bytes: [u8; {name}]) {{}} ");
            let error = crate::compile(&source, options()).unwrap_err();
            assert!(error.message.contains(expected), "{source}: {error:?}");
        }
        for expression in ["N << 1", "-1", "f()"] {
            let source = format!("module invalid; pub const N: u32 = 4; pub action inspect(witness bytes: [u8; {expression}]) {{}} ");
            assert!(frontend::parse(&source, EDITION).is_err(), "{source}");
        }
    }

    #[test]
    fn named_unsigned_bounds_resolve_accessible_aliases_in_the_defining_constant_scope() {
        let mut resolver = ModuleResolver::new();
        for source in [
            "module library; private const PRIVATE: u32 = 4; pub const WIDTH: u32 = PRIVATE;",
            "module consumer; use library::WIDTH as IMPORTED; pub const PRIVATE: u32 = 9; pub action inspect() {}",
        ] {
            resolver.register_module(frontend::parse(source, EDITION).unwrap()).unwrap();
        }
        let reference = |path: &str| {
            UnsignedBound::Reference(BoundReference { expr: BoundExpr::Name(path.into()), span: Span::new(20, 25, 2, 1) })
        };
        assert_eq!(resolve(&reference("IMPORTED"), "consumer", &resolver).unwrap(), 4);
        assert_eq!(resolve(&reference("library::WIDTH"), "consumer", &resolver).unwrap(), 4);
        assert!(resolve(&reference("library::PRIVATE"), "consumer", &resolver).is_err());
    }

    #[test]
    fn named_unsigned_bounds_imported_templates_keep_the_defining_private_constant() {
        let sources = [
            (
                "src/library.cell",
                "module library; private const WIDTH: u32 = 4;
                pub struct Packet<T: fixed_value> { value: T, bytes: [u8; WIDTH], }
                pub fn size<T: fixed_value>(value: T) -> u64 {
                    let bytes: [u8; WIDTH] = b\"1234\";
                    return bytes.len();
                }",
            ),
            (
                "src/main.cell",
                "module consumer; use library::Packet as Parcel; use library::size;
                const WIDTH: u32 = 9;
                action inspect(witness packet: Parcel<u64>) -> u64 {
                    require packet.bytes.len() == 4;
                    return size::<u64>(7);
                }",
            ),
        ]
        .into_iter()
        .map(|(path, source)| crate::InMemorySource { path: path.into(), source: source.into(), role: None })
        .collect::<Vec<_>>();
        let project = crate::source_loading::load_virtual_project_for_entry_diagnostics(&sources, "src/main.cell", EDITION).unwrap();
        let mut widths = 0;
        for module in &project.modules {
            for item in module.ast.items.iter().chain(&module.ast.interface_templates) {
                if let Item::Struct(def) = item {
                    for field in &def.fields {
                        if field.name == "bytes" {
                            assert_eq!(field.ty, Type::Array(Box::new(Type::U8), 4));
                            widths += 1;
                        }
                    }
                }
            }
        }
        assert!(widths >= 2, "both template and concrete signatures must normalize");
        let report = crate::compile_sources_metadata_with_diagnostics(&sources, "src/main.cell", EDITION, None);
        assert!(report.metadata.is_some(), "{:?}", report.diagnostics);
    }

    #[test]
    fn named_unsigned_bounds_contextual_names_and_reference_depth_share_the_same_rule() {
        for name in ["size", "store", "lock"] {
            let source = format!(
                "module contextual; const {name}: u32 = 4; pub action inspect(witness bytes: [u8; {name}]) {{ require bytes[0] == 0; }}"
            );
            let result = crate::compile(&source, options()).unwrap();
            result.validate().unwrap();
        }
        for (levels, accepted) in [(32, true), (33, false)] {
            let mut source = "module depth;".to_string();
            for index in 0..levels {
                let value = if index + 1 == levels { "4".to_string() } else { format!("N{}", index + 1) };
                source.push_str(&format!("const N{index}: u32 = {value};"));
            }
            let mut resolver = ModuleResolver::new();
            resolver.register_module(frontend::parse(&source, EDITION).unwrap()).unwrap();
            let span = Span::new(10, 12, 1, 11);
            let result =
                resolve(&UnsignedBound::Reference(BoundReference { expr: BoundExpr::Name("N0".into()), span }), "depth", &resolver);
            if accepted {
                assert_eq!(result.unwrap(), 4);
            } else {
                let error = result.unwrap_err();
                assert!(error.message.contains("depth limit of 32"));
                assert_eq!(error.span, span);
            }
        }
    }
}
