//! Packed wire schemas are elaborated before type checking. A projection is
//! syntax for an ordered exact read, never a pointer or a storable view.
//! Use the existing witness primitives so source checks, bounded owners,
//! failure locations, effects and the independent checker see the same calls.
use crate::ast::{
    BinaryExpr, BinaryOp, BindingPattern, CallExpr, CastExpr, Expr, Item, LetStmt, Module, Stmt, StructDef, StructInitExpr, Type,
    ValueAbility,
};
use crate::error::{CompileError, Result, Span};
use std::collections::HashMap;

// Bound *expanded* fields as well as nesting: a small declaration DAG can
// describe an exponentially large decoder.
const MAX_NODES: usize = 1024;
const MAX_DEPTH: usize = 32;

pub(crate) const SIZE: &str = "encoded_size";
pub(crate) const VIEW: &str = "witness::view_at";
pub(crate) const DECODE: &str = "witness::decode_at";
pub(crate) const FITS: &str = "wire::fits_at";

// Expansion introduces immutable argument bindings before the resulting
// expression. Only the compiler can spell these names. Expose every operand
// to purity checking, including the offset even when the guard is false.
pub(crate) fn captured_expressions(block: &[Stmt]) -> Option<(&Expr, Option<&Expr>, &Expr)> {
    let (source, offset, result) = match block {
        [Stmt::Let(source), Stmt::Expr(result)] => (source, None, result),
        [Stmt::Let(source), Stmt::Let(offset), Stmt::Expr(result)] => (source, Some(offset), result),
        _ => return None,
    };
    let binding = |stmt: &LetStmt, suffix: &str| -> Option<usize> {
        let BindingPattern::Name(name) = &stmt.pattern else { return None };
        if stmt.is_mut || stmt.failure.is_some() {
            return None;
        }
        name.strip_prefix("$wire")?.strip_suffix(suffix)?.parse().ok()
    };
    if let Some(offset) = offset {
        if binding(source, "_source")? != binding(offset, "_offset")? {
            return None;
        }
    } else {
        // Constant propagation can remove either of the two bindings.
        binding(source, "_source").or_else(|| binding(source, "_offset"))?;
    }
    Some((&source.value, offset.map(|o| &o.value), result))
}

pub(crate) struct Schemas<'a> {
    records: HashMap<&'a str, &'a StructDef>,
    next_binding: usize,
    pub(crate) local_size: bool,
}

enum Layout<'a> {
    Scalar(&'a Type, usize),
    Record(&'a str, Vec<(&'a str, usize, Layout<'a>)>, usize),
    Composite(usize),
}

impl Layout<'_> {
    fn size(&self) -> usize {
        match self {
            Self::Scalar(_, size) | Self::Record(_, _, size) | Self::Composite(size) => *size,
        }
    }

    fn project(&self, path: &[String], span: Span) -> Result<(&Self, usize)> {
        let mut offset = 0;
        let mut layout = self;
        for name in path {
            let Self::Record(_, fields, _) = layout else {
                return Err(CompileError::new("wire projection requires a record field", span));
            };
            let Some((_, delta, child)) = fields.iter().find(|(field, _, _)| *field == name.as_str()) else {
                return Err(CompileError::new(format!("unknown wire field '{name}'"), span));
            };
            // All children lie within the already checked root extent.
            offset += delta;
            layout = child;
        }
        Ok((layout, offset))
    }
}

impl<'a> Schemas<'a> {
    pub(crate) fn new(module: &'a Module) -> Self {
        let records = module
            .items
            .iter()
            .filter_map(|item| match item {
                Item::Struct(def) if def.type_params.is_empty() => Some((def.name.as_str(), def)),
                _ => None,
            })
            .collect();
        let local_size = module.items.iter().any(|item| match item {
            Item::Use(stmt) => stmt.imports.iter().any(|import| import.alias.as_ref().unwrap_or(&import.name) == SIZE),
            _ => item.name() == Some(SIZE),
        });
        Self { records, next_binding: 0, local_size }
    }

    fn layout<'t>(
        &'t self,
        ty: &'t Type,
        span: Span,
        depth: usize,
        remaining: &mut usize,
        resolve: &mut dyn FnMut(&crate::ast::UnsignedBound, usize) -> Result<usize>,
    ) -> Result<Layout<'t>> {
        if depth > MAX_DEPTH || *remaining == 0 {
            return Err(CompileError::new("recursive or oversized fixed wire layout", span));
        }
        *remaining -= 1;
        let mut child = |ty: &'t Type, remaining: &mut usize| self.layout(ty, span, depth + 1, remaining, resolve);
        let extent = |value: Option<usize>| {
            crate::ir::checked_fixed_size(value).map_err(|mut error| {
                error.span = span;
                error
            })
        };
        match ty {
            Type::Named(name) => {
                let def = self.records.get(name.as_str()).ok_or_else(|| {
                    CompileError::new(format!("'{name}' must be a local concrete fixed, serializable wire struct"), span)
                })?;
                if !def.abilities.contains(&ValueAbility::Fixed)
                    || !def.abilities.contains(&ValueAbility::Serializable)
                    || def.validity.is_some()
                    || def.type_id.is_some()
                    || def.capacity_floor.is_some()
                    || def.default_hash_type.is_some()
                    || def.fields.is_empty()
                {
                    return Err(CompileError::new(format!("'{name}' must be a nonempty plain struct with fixed, serializable"), span));
                }
                let mut size = 0usize;
                let mut fields = Vec::new();
                for field in &def.fields {
                    let layout = child(&field.ty, remaining)?;
                    let offset = size;
                    size = extent(offset.checked_add(layout.size()))?;
                    fields.push((field.name.as_str(), offset, layout));
                }
                Ok(Layout::Record(&def.name, fields, size))
            }
            Type::ArrayBound(element, bound) => {
                // Only the constant resolver sees unnormalized arrays.
                // Executable decoders receive concrete Type::Array nodes.
                let size = child(element, remaining)?.size();
                let count = resolve(bound, depth + 1)?;
                Ok(Layout::Composite(extent(size.checked_mul(count))?))
            }
            Type::Array(element, count) => {
                let size = extent(child(element, remaining)?.size().checked_mul(*count))?;
                if **element == Type::U8 && *count == 32 {
                    Ok(Layout::Scalar(ty, size))
                } else {
                    Ok(Layout::Composite(size))
                }
            }
            Type::Tuple(items) => {
                let mut size = 0usize;
                for item in items {
                    size = extent(size.checked_add(child(item, remaining)?.size()))?;
                }
                Ok(Layout::Composite(size))
            }
            Type::U8
            | Type::U16
            | Type::U32
            | Type::U64
            | Type::U128
            | Type::Hash
            | Type::Address
            | Type::Bool
            | Type::I32
            | Type::Unit => {
                // The schema codec owns scalar widths. Never derive a wire
                // offset from the size of a frame slot or a native value.
                let size = crate::schema_metadata::ir_type_encoded_size(
                    &crate::ir::ast_type_to_ir(ty),
                    &Default::default(),
                    &mut Default::default(),
                )
                .ok_or_else(|| CompileError::new("unknown fixed wire width", span))?;
                Ok(Layout::Scalar(ty, size))
            }
            _ => Err(CompileError::new("wire access requires a fixed encoding, not a dynamic, borrowed or unresolved type", span)),
        }
    }

    fn resolved_layout<'t>(&'t self, ty: &'t Type, span: Span) -> Result<Layout<'t>> {
        let mut remaining = MAX_NODES;
        self.layout(ty, span, 0, &mut remaining, &mut |_, _| {
            Err(CompileError::new("wire access requires a resolved array length", span))
        })
    }

    pub(crate) fn expand(&mut self, name: &str, call: CallExpr, path: &[String], as_u64: Option<Span>) -> Result<Expr> {
        let span = call.span;
        let [ty] = call.type_args.as_slice() else {
            return Err(CompileError::new(format!("{name} requires exactly one explicit wire type"), span));
        };
        if !call.arg_labels.is_empty() {
            return Err(CompileError::new(format!("{name} takes positional arguments"), span));
        }
        if name == VIEW && path.is_empty() {
            return Err(CompileError::new("project a field directly from witness::view_at or use witness::decode_at", span));
        }
        let binding = self.next_binding;
        self.next_binding += 1;
        let root = self.resolved_layout(ty, span)?;
        if name == SIZE {
            if !call.args.is_empty() {
                return Err(CompileError::new("encoded_size takes no value arguments", span));
            }
            return Ok(Expr::Integer(root.size() as u128));
        }
        let (selected, start) = root.project(path, span)?;
        let [source, offset]: [Expr; 2] = call
            .args
            .try_into()
            .map_err(|_| CompileError::new(format!("{name} expects two arguments including a u64 byte offset"), span))?;
        // Capture each argument exactly once, in source order, before reading
        // any byte. '$' cannot occur in a user identifier.
        let mut prefix = Vec::new();
        let simple = name != FITS && matches!(offset, Expr::Integer(_) | Expr::Identifier(_)) && matches!(source, Expr::Identifier(_));
        let mut capture = |label: &str, value: Expr, ty: Option<Type>| {
            if simple {
                return value;
            }
            let name = format!("$wire{binding}_{label}");
            prefix.push(Stmt::Let(LetStmt {
                failure: None,
                pattern: BindingPattern::Name(name.clone()),
                ty,
                value,
                is_mut: false,
                span,
            }));
            Expr::Identifier(name)
        };
        let source = capture("source", source, (name == FITS).then_some(Type::U64));
        // A representable literal has no evaluation effects. Keep it visible
        // even when the owner or size query needs a temporary. A larger
        // literal must still go through ordinary u64 admission.
        let offset = match offset {
            Expr::Integer(base) if u64::try_from(base).is_ok() => Expr::Integer(base),
            value => capture("offset", value, Some(Type::U64)),
        };
        let reader = Reader { source, offset, span };
        let result = if name == FITS { reader.fits(start + selected.size()) } else { reader.read(selected, start)? };
        // Only the reader's own small unsigned conversions are redundant
        // under a direct widening. Exact byte/u32 reads already produce
        // zero-extended u64, and the two-byte assembly is at most 65535.
        // Never remove a user cast, a wide narrowing check or a cast of
        // the boolean extent predicate. Leave those to the type checker.
        let result = match (as_u64, name, selected, result) {
            (Some(_), VIEW, Layout::Scalar(Type::U8 | Type::U16 | Type::U32, _), Expr::Cast(inner)) => *inner.expr,
            (Some(span), _, _, value) => Expr::Cast(CastExpr { expr: Box::new(value), ty: Type::U64, span }),
            (None, _, _, value) => value,
        };
        if prefix.is_empty() {
            return Ok(result);
        }
        prefix.push(Stmt::Expr(result));
        Ok(Expr::Block(prefix))
    }
}

/// Array lengths in a size constant can themselves depend on a different
/// size constant. Resolve them through the active unsigned evaluator so
/// module ownership, cycles and work limits are shared across that edge.
pub(crate) fn bound_width(
    module: &Module,
    call: &CallExpr,
    resolve: &mut dyn FnMut(&crate::ast::UnsignedBound, usize) -> Result<usize>,
) -> Result<(u128, usize)> {
    let schemas = Schemas::new(module);
    let [ty] = call.type_args.as_slice() else {
        return Err(CompileError::new("encoded_size requires exactly one explicit wire type", call.span));
    };
    if schemas.local_size || !call.args.is_empty() || !call.arg_labels.is_empty() {
        return Err(CompileError::new("an unsigned bound requires the builtin encoded_size::<T>()", call.span));
    }
    let mut remaining = MAX_NODES;
    let width = schemas.layout(ty, call.span, 0, &mut remaining, resolve)?.size();
    Ok((width as u128, MAX_NODES - remaining))
}

struct Reader {
    source: Expr,
    offset: Expr,
    span: Span,
}

impl Reader {
    fn binary(&self, op: BinaryOp, left: Expr, right: Expr) -> Expr {
        Expr::Binary(BinaryExpr { op, left: Box::new(left), right: Box::new(right), span: self.span })
    }

    fn cast(&self, value: Expr, ty: Type) -> Expr {
        Expr::Cast(CastExpr { expr: Box::new(value), ty, span: self.span })
    }

    fn call(&self, name: &str, args: Vec<Expr>) -> Expr {
        Expr::Call(CallExpr {
            func: Box::new(Expr::Identifier(name.into())),
            type_args: Vec::new(),
            arg_spans: vec![self.span; args.len()],
            args,
            arg_labels: Vec::new(),
            span: self.span,
        })
    }

    fn literal_position(&self, displacement: usize) -> Option<Expr> {
        let Expr::Integer(base) = &self.offset else { return None };
        let position = u64::try_from(*base).ok()?.checked_add(u64::try_from(displacement).ok()?)?;
        Some(Expr::Integer(position.into()))
    }

    fn fits(&self, extent: usize) -> Expr {
        // The caller captures the size as u64 exactly once, including when
        // the selected end is unrepresentable. Never skip a fallible query.
        if let Some(end) = self.literal_position(extent) {
            return self.binary(BinaryOp::Ge, self.source.clone(), end);
        }
        // A dynamic or overflowing base must not wrap. The short-circuit
        // keeps subtraction unreachable when the selected extent is short.
        let width = Expr::Integer(extent as u128);
        let room = self.binary(BinaryOp::Ge, self.source.clone(), width.clone());
        let end = self.binary(BinaryOp::Sub, self.source.clone(), width);
        let within = self.binary(BinaryOp::Le, self.offset.clone(), end);
        self.binary(BinaryOp::And, room, within)
    }

    fn exact(&self, name: &str, start: usize) -> Expr {
        let offset = if start == 0 {
            self.offset.clone()
        } else if let Some(position) = self.literal_position(start) {
            // A literal base plus a schema displacement is the same u64
            // operand as a handwritten literal, even without optimization.
            // Leave out-of-range literals and sums on the checked path.
            position
        } else {
            self.binary(BinaryOp::Add, self.offset.clone(), Expr::Integer(start as u128))
        };
        self.call(name, vec![self.source.clone(), offset])
    }

    fn read(&self, layout: &Layout<'_>, start: usize) -> Result<Expr> {
        if let Layout::Record(name, fields, _) = layout {
            let mut values = Vec::with_capacity(fields.len());
            for (field, delta, child) in fields {
                values.push(((*field).to_owned(), self.read(child, start + delta)?));
            }
            return Ok(Expr::StructInit(StructInitExpr {
                ty: (*name).to_owned(),
                type_args: Vec::new(),
                base: None,
                fields: values,
                span: self.span,
            }));
        }
        Ok(match layout {
            Layout::Scalar(Type::U8, _) => self.cast(self.exact("witness::byte", start), Type::U8),
            Layout::Scalar(Type::U16, _) => {
                let lo = self.exact("witness::byte", start);
                let hi = self.exact("witness::byte", start + 1);
                let high = self.binary(BinaryOp::Mul, hi, Expr::Integer(256));
                self.cast(self.binary(BinaryOp::Add, lo, high), Type::U16)
            }
            Layout::Scalar(Type::U32, _) => self.cast(self.exact("witness::u32_le", start), Type::U32),
            Layout::Scalar(Type::U64, _) => self.exact("witness::u64_le", start),
            Layout::Scalar(Type::U128, _) => {
                let lo = self.cast(self.exact("witness::u64_le", start), Type::U128);
                let hi = self.cast(self.exact("witness::u64_le", start + 8), Type::U128);
                let high = self.binary(BinaryOp::Mul, hi, Expr::Integer(1u128 << 64));
                self.binary(BinaryOp::Add, lo, high)
            }
            Layout::Scalar(Type::Array(_, 32), _) => self.exact("witness::bytes32", start),
            Layout::Scalar(Type::Hash, _) => self.call("Hash::from_bytes", vec![self.exact("witness::bytes32", start)]),
            _ => {
                return Err(CompileError::new(
                    "wire reads support unsigned integers, Hash, [u8; 32] and nested wire records",
                    self.span,
                ))
            }
        })
    }
}

/// Keep the entire projection until its root has been identified. Lowering
/// the inner member first would eagerly read siblings of the selected leaf.
pub(crate) fn projection(expr: &Expr) -> Option<(&'static str, &CallExpr, Vec<String>)> {
    // A field of a decoded value must still read the entire record.
    access_path(expr).filter(|(operation, _, _)| *operation != DECODE)
}

pub(crate) fn access_path(expr: &Expr) -> Option<(&'static str, &CallExpr, Vec<String>)> {
    let mut current = expr;
    let mut depth = 0;
    while let Expr::FieldAccess(field) = current {
        if depth >= MAX_DEPTH {
            return None;
        }
        depth += 1;
        current = &field.expr;
    }
    let Expr::Call(call) = current else { return None };
    let Expr::Identifier(name) = call.func.as_ref() else { return None };
    let operation = match name.as_str() {
        VIEW => VIEW,
        FITS => FITS,
        DECODE => DECODE,
        _ => return None,
    };
    let mut path = Vec::with_capacity(depth);
    let mut current = expr;
    while let Expr::FieldAccess(field) = current {
        path.push(field.field.clone());
        current = &field.expr;
    }
    path.reverse();
    Some((operation, call, path))
}

pub(crate) struct Member<'a> {
    pub field: &'a crate::ast::Field,
    pub offset: usize,
    pub width: usize,
    pub record_width: usize,
}

/// Resolve editor hints from exactly the same local declarations, packed
/// offsets and reader restrictions as expansion. A fixed extent alone does
/// not imply that an executable reader exists for the selected type.
pub(crate) fn members<'a>(
    records: impl Iterator<Item = &'a StructDef>,
    operation: &str,
    root: &Type,
    path: &[String],
    span: Span,
) -> Option<Vec<Member<'a>>> {
    let records = records.filter(|def| def.type_params.is_empty()).map(|def| (def.name.as_str(), def)).collect();
    let schemas = Schemas { records, next_binding: 0, local_size: false };
    let layout = schemas.resolved_layout(root, span).ok()?;
    let (Layout::Record(name, children, _), start) = layout.project(path, span).ok()? else { return None };
    let record = schemas.records.get(*name).copied()?;
    let reader = Reader { source: Expr::Integer(0), offset: Expr::Integer(0), span };
    if operation == DECODE {
        reader.read(&layout, 0).ok()?;
    }
    Some(
        record
            .fields
            .iter()
            .zip(children)
            .filter_map(|(field, (_, delta, child))| {
                let offset = start + delta;
                if operation == VIEW {
                    reader.read(child, offset).ok()?;
                }
                Some(Member { field, offset, width: child.size(), record_width: layout.size() })
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_literal_guard_compares_the_exact_end_or_retains_the_checked_predicate() {
        let guard = |offset| {
            let reader = Reader { source: Expr::Identifier("size".into()), offset, span: Span::default() };
            let Expr::Binary(test) = reader.fits(40) else { panic!("expected a binary guard") };
            test
        };
        let max = u128::from(u64::MAX);
        for base in [0, 3, max - 40] {
            let test = guard(Expr::Integer(base));
            assert!(matches!(test.op, BinaryOp::Ge));
            assert!(matches!(*test.right, Expr::Integer(n) if n == base + 40));
        }
        for base in [Expr::Integer(max - 39), Expr::Integer(max), Expr::Identifier("start".into())] {
            assert!(matches!(guard(base).op, BinaryOp::And));
        }
    }

    #[test]
    fn folding_a_literal_displacement_never_wraps_the_base() {
        let offset = |base| {
            let reader = Reader { source: Expr::Identifier("tape".into()), offset: Expr::Integer(base), span: Span::default() };
            let Expr::Call(mut read) = reader.exact("witness::u64_le", 32) else { unreachable!() };
            read.args.pop().unwrap()
        };
        let max = u128::from(u64::MAX);
        assert!(matches!(offset(max - 32), Expr::Integer(value) if value == max));
        for base in [max - 31, max, max + 1, u128::MAX] {
            let Expr::Binary(add) = offset(base) else { panic!("folded out-of-range offset") };
            assert!(matches!(add.op, BinaryOp::Add));
            assert!(matches!(*add.left, Expr::Integer(value) if value == base));
            assert!(matches!(*add.right, Expr::Integer(32)));
        }
    }
}
