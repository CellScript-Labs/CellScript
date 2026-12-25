use crate::ast::*;
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq)]
pub enum SimValue {
    Integer(u128),
    I32(i32),
    Bool(bool),
    String(String),
    Unit,
    Simulated { ty: String, description: String },
    Struct { name: String, fields: Vec<(String, SimValue)> },
    Array(Vec<SimValue>),
    Tuple(Vec<SimValue>),
    LoopBreak(Option<String>),
    LoopContinue(Option<String>),
}

impl std::fmt::Display for SimValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SimValue::Integer(n) => write!(f, "{}", n),
            SimValue::I32(n) => write!(f, "{}", n),
            SimValue::Bool(b) => write!(f, "{}", b),
            SimValue::String(s) => write!(f, "\"{}\"", s),
            SimValue::Unit => write!(f, "()"),
            SimValue::Simulated { ty, description } => write!(f, "<simulated {} ({})>", ty, description),
            SimValue::Struct { name, fields } => {
                write!(f, "{} {{ ", name)?;
                let parts: Vec<String> = fields.iter().map(|(n, v)| format!("{}: {}", n, v)).collect();
                write!(f, "{}", parts.join(", "))?;
                write!(f, " }}")
            }
            SimValue::Array(items) => {
                write!(f, "[")?;
                let parts: Vec<String> = items.iter().map(|v| v.to_string()).collect();
                write!(f, "{}", parts.join(", "))?;
                write!(f, "]")
            }
            SimValue::Tuple(items) => {
                write!(f, "(")?;
                let parts: Vec<String> = items.iter().map(|v| v.to_string()).collect();
                write!(f, "{}", parts.join(", "))?;
                write!(f, ")")
            }
            SimValue::LoopBreak(label) => write!(f, "<break{}>", label.as_ref().map_or(String::new(), |label| format!(" {label}"))),
            SimValue::LoopContinue(label) => {
                write!(f, "<continue{}>", label.as_ref().map_or(String::new(), |label| format!(" {label}")))
            }
        }
    }
}

#[derive(Debug, Clone)]
pub enum TraceEvent {
    Bind { name: String, value: SimValue },
    Create { ty: String, fields: Vec<(String, String)> },
    Consume { description: String },
    Destroy { description: String },
    ReadRef { ty: String },
    Claim { description: String },
    Settle { description: String },
    Call { name: String, args: Vec<String> },
    Return { value: SimValue },
    Branch { condition: SimValue, taken: bool },
    Assert { condition: SimValue, message: String },
}

impl std::fmt::Display for TraceEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TraceEvent::Bind { name, value } => write!(f, "  let {} = {}", name, value),
            TraceEvent::Create { ty, fields } => {
                write!(f, "  create {} {{ ", ty)?;
                let parts: Vec<String> = fields.iter().map(|(n, v)| format!("{}: {}", n, v)).collect();
                write!(f, "{}", parts.join(", "))?;
                write!(f, " }}")
            }
            TraceEvent::Consume { description } => write!(f, "  consume {}", description),
            TraceEvent::Destroy { description } => write!(f, "  destroy {}", description),
            TraceEvent::ReadRef { ty } => write!(f, "  read_ref::<{}>()", ty),
            TraceEvent::Claim { description } => write!(f, "  claim {}", description),
            TraceEvent::Settle { description } => write!(f, "  settle {}", description),
            TraceEvent::Call { name, args } => write!(f, "  call {}({})", name, args.join(", ")),
            TraceEvent::Return { value } => write!(f, "  return {}", value),
            TraceEvent::Branch { condition, taken } => write!(f, "  if {} -> {}", condition, if *taken { "then" } else { "else" }),
            TraceEvent::Assert { condition, message } => write!(f, "  assert!({}, \"{}\")", condition, message),
        }
    }
}

#[derive(Debug, Clone)]
pub struct SimulateResult {
    pub entry_name: String,
    pub return_value: SimValue,
    pub trace: Vec<TraceEvent>,
    pub has_cell_ops: bool,
    pub steps: u64,
}

impl std::fmt::Display for SimulateResult {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(f, "Simulated entry: {}", self.entry_name)?;
        writeln!(f, "Steps: {}", self.steps)?;
        if self.has_cell_ops {
            writeln!(f, "Cell operations: yes (simulated)")?;
        } else {
            writeln!(f, "Cell operations: none (pure computation)")?;
        }
        writeln!(f, "Trace:")?;
        for event in &self.trace {
            writeln!(f, "{}", event)?;
        }
        write!(f, "Result: {}", self.return_value)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TailValue {
    Discard,
    Value(Context),
}

enum AssignmentProjection<'a> {
    Field(&'a str),
    Index(usize),
}

impl TailValue {
    fn callable(return_type: Option<&Type>) -> Self {
        match return_type {
            None => Self::Discard,
            Some(_) => Self::Value(Context::of(return_type)),
        }
    }
}

/// The integer type a binding, parameter, field or return states for the
/// expression it holds. An expression of undecided width takes it from the
/// context, as it does for the VM.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Context {
    signed: bool,
    width: Option<u8>,
}

impl Context {
    fn of(ty: Option<&Type>) -> Self {
        match ty {
            Some(Type::I32) => Self { signed: true, width: None },
            Some(ty) => Self { signed: false, width: unsigned_width(ty) },
            None => Self::default(),
        }
    }
}

/// Bits of an unsigned type, `usize` included.
fn unsigned_width(ty: &Type) -> Option<u8> {
    match ty {
        Type::U8 => Some(8),
        Type::U16 => Some(16),
        Type::U32 => Some(32),
        Type::U64 => Some(64),
        Type::U128 => Some(128),
        Type::Named(name) => (name == "usize").then_some(64),
        _ => None,
    }
}

fn mask(width: u8) -> u128 {
    if width >= 128 {
        u128::MAX
    } else {
        u128::MAX >> (128 - width)
    }
}

/// An arithmetic result at the width its operands state. The VM wraps a
/// result to that width and exits on a `u128` overflow. A result above 64
/// bits of undecided width could be either, so it is not decided here.
fn wrapped((value, overflow): (u128, bool), width: Option<u8>) -> Result<u128, SimulateError> {
    match width {
        // A borrow is an error for checked u128 subtraction. Narrower
        // operations keep the low bits of the difference, even on borrow.
        Some(128) if overflow => Err(SimulateInterpreter::numeric_range_error()),
        Some(width) => Ok(value & mask(width)),
        None if overflow => Err(SimulateError::Unsupported {
            description: "arithmetic overflow with no operand width to decide whether to wrap or reject".into(),
        }),
        None if value <= u128::from(u64::MAX) => Ok(value),
        None => Err(SimulateError::Unsupported {
            description: format!("result {value} exceeds 64 bits and no operand states whether the VM wraps or rejects it"),
        }),
    }
}

/// The types kept for a binding: the unsigned widths, records, and the arrays
/// and tuples that state their elements' types.
fn tracks_type(ty: &Type) -> bool {
    unsigned_width(ty).is_some() || matches!(ty, Type::Named(_) | Type::Array(..) | Type::Tuple(_))
}

/// What indexing a value of type `ty` reads, or what a loop over it binds:
/// the element of an array, through a reference as the compiler's projection
/// rule states it.
fn element_type(ty: &Type) -> Option<Type> {
    match ty {
        Type::Array(element, _) => Some((**element).clone()),
        Type::Ref(inner) | Type::MutRef(inner) => element_type(inner),
        _ => None,
    }
}

/// The type of a binary expression from the types of its operands.
fn binary_result_type(op: BinaryOp, left: Option<Type>, right: Option<Type>) -> Option<Type> {
    match op {
        BinaryOp::Eq | BinaryOp::Ne | BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge | BinaryOp::And | BinaryOp::Or => {
            Some(Type::Bool)
        }
        BinaryOp::Shl | BinaryOp::Shr => left,
        _ => match (left, right) {
            (Some(Type::I32), _) | (_, Some(Type::I32)) => Some(Type::I32),
            (Some(left), Some(right)) => Some(if unsigned_width(&left) >= unsigned_width(&right) { left } else { right }),
            (left, right) => left.or(right),
        },
    }
}

pub struct SimulateInterpreter {
    env: HashMap<String, SimValue>,
    /// Declared or inferred types of unsigned, record and Cell bindings. Arithmetic is
    /// wrapped to the width of its operands, as the VM wraps it.
    binding_types: HashMap<String, Type>,
    return_types: HashMap<String, Type>,
    struct_fields: HashMap<String, HashMap<String, Type>>,
    bounded_collection_limits: HashMap<String, usize>,
    trace: Vec<TraceEvent>,
    functions: HashMap<String, (Vec<Param>, Vec<Stmt>, TailValue)>,
    signed_constants: HashMap<String, i32>,
    /// The type the current callable states for the value it returns.
    returns: Context,
    enum_variants: HashMap<String, usize>,
    cell_identities: HashMap<String, IdentityPolicy>,
    has_cell_ops: bool,
    steps: u64,
    max_steps: u64,
}

#[derive(Debug, Clone)]
pub enum SimulateError {
    StepLimitExceeded { max: u64 },
    UndefinedVariable { name: String },
    UndefinedFunction { name: String },
    TypeError { expected: String, got: String },
    Unsupported { description: String },
    RuntimeError { code: u64, name: String },
}

impl std::fmt::Display for SimulateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SimulateError::StepLimitExceeded { max } => write!(f, "simulation exceeded maximum step limit ({})", max),
            SimulateError::UndefinedVariable { name } => write!(f, "undefined variable '{}'", name),
            SimulateError::UndefinedFunction { name } => write!(f, "undefined function '{}'", name),
            SimulateError::TypeError { expected, got } => write!(f, "type error: expected {}, got {}", expected, got),
            SimulateError::Unsupported { description } => write!(f, "unsupported: {}", description),
            SimulateError::RuntimeError { code, name } => write!(f, "CellScript runtime error {} ({})", code, name),
        }
    }
}

impl SimulateInterpreter {
    pub fn new(module: &Module, max_steps: u64) -> Self {
        let mut functions = HashMap::new();

        for item in &module.items {
            match item {
                Item::Function(f) => {
                    functions.insert(f.name.clone(), (f.params.clone(), f.body.clone(), TailValue::callable(f.return_type.as_ref())));
                }
                Item::Action(a) => {
                    // Output ports follow the parameters: a caller supplies the
                    // candidate output Cells for the body's checks to decide on.
                    let mut params = a.params.clone();
                    params.extend(a.outputs.iter().map(|output| Param {
                        name: output.name.clone(),
                        ty: output.ty.clone(),
                        is_mut: false,
                        is_ref: false,
                        is_read_ref: false,
                        source: ParamSource::Output,
                        span: output.span,
                    }));
                    functions
                        .insert(format!("action::{}", a.name), (params, a.body.clone(), TailValue::callable(a.return_type.as_ref())));
                }
                Item::Lock(l) => {
                    functions
                        .insert(format!("lock::{}", l.name), (l.params.clone(), l.body.clone(), TailValue::Value(Context::default())));
                }
                _ => {}
            }
        }

        let mut enum_variants = HashMap::from([("Option::None".to_string(), 0), ("Option::Some".to_string(), 1)]);
        let mut return_types = HashMap::new();
        let mut struct_fields = HashMap::new();
        for item in &module.items {
            match item {
                Item::Function(f) => return_types.extend(f.return_type.as_ref().map(|ty| (f.name.clone(), ty.clone()))),
                Item::Action(a) => {
                    return_types.extend(a.return_type.as_ref().map(|ty| (format!("action::{}", a.name), ty.clone())));
                }
                Item::Struct(def) => {
                    struct_fields
                        .insert(def.name.clone(), def.fields.iter().map(|field| (field.name.clone(), field.ty.clone())).collect());
                }
                Item::Resource(def) => {
                    struct_fields
                        .insert(def.name.clone(), def.fields.iter().map(|field| (field.name.clone(), field.ty.clone())).collect());
                }
                Item::Enum(definition) => {
                    for variant in &definition.variants {
                        enum_variants.insert(format!("{}::{}", definition.name, variant.name), variant.fields.len());
                    }
                }
                _ => {}
            }
        }
        Self {
            env: HashMap::new(),
            binding_types: HashMap::new(),
            return_types,
            struct_fields,
            bounded_collection_limits: HashMap::new(),
            trace: Vec::new(),
            functions,
            signed_constants: module
                .items
                .iter()
                .filter_map(|item| match item {
                    Item::Const(value) if value.ty == Type::I32 => {
                        Self::signed_literal(&value.value).map(|number| (value.name.clone(), number))
                    }
                    _ => None,
                })
                .collect(),
            returns: Context::default(),
            enum_variants,
            cell_identities: module
                .items
                .iter()
                .filter_map(|item| match item {
                    Item::Resource(definition) => Some((definition.name.clone(), definition.identity.clone())),
                    _ => None,
                })
                .collect(),
            has_cell_ops: false,
            steps: 0,
            max_steps,
        }
    }

    pub fn simulate_action(&mut self, name: &str, args: &[SimValue]) -> Result<SimulateResult, SimulateError> {
        self.simulate_entry("action", name, args)
    }

    pub fn simulate_lock(&mut self, name: &str, args: &[SimValue]) -> Result<SimulateResult, SimulateError> {
        self.simulate_entry("lock", name, args)
    }

    #[cfg(feature = "cli")]
    pub(crate) fn failure_observation(&self) -> (u64, Vec<String>) {
        (self.steps, self.trace.last().iter().map(ToString::to_string).collect())
    }

    fn simulate_entry(&mut self, kind: &str, name: &str, args: &[SimValue]) -> Result<SimulateResult, SimulateError> {
        let key = format!("{}::{}", kind, name);
        let (params, body, tail) =
            self.functions.get(&key).cloned().ok_or_else(|| SimulateError::UndefinedFunction { name: key.clone() })?;

        let return_value = self.eval_callable(&key, &params, &body, tail, args)?;

        Ok(SimulateResult {
            entry_name: name.to_string(),
            return_value: return_value.clone(),
            trace: self.trace.clone(),
            has_cell_ops: self.has_cell_ops,
            steps: self.steps,
        })
    }

    pub fn simulate_function(&mut self, name: &str, args: &[SimValue]) -> Result<SimValue, SimulateError> {
        let (params, body, tail) =
            self.functions.get(name).cloned().ok_or_else(|| SimulateError::UndefinedFunction { name: name.to_string() })?;

        let saved_env = std::mem::take(&mut self.env);
        let saved_binding_types = std::mem::take(&mut self.binding_types);
        let saved_collection_limits = std::mem::take(&mut self.bounded_collection_limits);
        let result = self.eval_callable(name, &params, &body, tail, args);
        self.env = saved_env;
        self.binding_types = saved_binding_types;
        self.bounded_collection_limits = saved_collection_limits;
        result
    }

    fn eval_callable(
        &mut self,
        callable: &str,
        params: &[Param],
        body: &[Stmt],
        tail: TailValue,
        args: &[SimValue],
    ) -> Result<SimValue, SimulateError> {
        for (param, arg) in params.iter().zip(args.iter()) {
            let value = if param.ty == Type::I32 { Self::cast_i32(arg.clone())? } else { arg.clone() };
            let value = Self::conform(value, unsigned_width(&param.ty))?;
            self.set_binding(&param.name, value);
            if tracks_type(&param.ty) {
                self.binding_types.insert(param.name.clone(), param.ty.clone());
            }
            if let Some(collection) = parse_bounded_collection_type(&param.ty) {
                self.bounded_collection_limits.insert(param.name.clone(), collection.max_elements);
            }
        }

        let previous = std::mem::replace(&mut self.returns, Context::of(self.return_types.get(callable)));
        let result = self.exec_stmts(body, tail);
        self.returns = previous;
        self.finish_entry_flow(result?)
    }

    fn exec_stmts(&mut self, stmts: &[Stmt], tail: TailValue) -> Result<Option<SimValue>, SimulateError> {
        for (index, stmt) in stmts.iter().enumerate() {
            let statement_tail = if index + 1 == stmts.len() { tail } else { TailValue::Discard };
            if let Some(value) = self.exec_stmt(stmt, statement_tail)? {
                return Ok(Some(value));
            }
        }
        Ok(None)
    }

    fn exec_stmt(&mut self, stmt: &Stmt, tail: TailValue) -> Result<Option<SimValue>, SimulateError> {
        self.bump_steps()?;

        match stmt {
            Stmt::Lifecycle(value) => {
                let identity = if let LifecycleStmt::Fresh(fresh) = value.as_ref() {
                    Some(
                        fresh
                            .identity
                            .as_ref()
                            .or_else(|| self.cell_identities.get(&fresh.ty))
                            .ok_or_else(|| SimulateError::Unsupported {
                                description: format!("fresh identity needs a resolved Cell declaration for '{}'", fresh.ty),
                            })?
                            .clone(),
                    )
                } else {
                    None
                };
                let statements =
                    value.kernel(identity.as_ref()).map_err(|error| SimulateError::Unsupported { description: error.to_string() })?;
                self.exec_stmts(&statements, TailValue::Discard)
            }
            Stmt::Let(let_stmt) => {
                // Resolve the initializer before binding the new name. An alias
                // inherits its source's width even when it shadows that source.
                let binding_type = let_stmt.ty.clone().or_else(|| self.expr_type(&let_stmt.value));
                let value = self.eval_in_context(&let_stmt.value, Context::of(let_stmt.ty.as_ref()))?;
                match &let_stmt.pattern {
                    BindingPattern::Record(pattern) => {
                        let bindings = Self::match_value(pattern, &value)
                            .ok_or_else(|| SimulateError::TypeError { expected: pattern.to_string(), got: value.to_string() })?;
                        self.bind_values(bindings);
                    }
                    BindingPattern::Required(pattern) => {
                        if matches!(value, SimValue::Simulated { .. }) {
                            return Err(SimulateError::Unsupported {
                                description: "require let needs a concrete enum value".to_string(),
                            });
                        }
                        let bindings = Self::match_value(pattern, &value);
                        self.check_requirement(
                            SimValue::Bool(bindings.is_some()),
                            "require let failed",
                            &[format!("expected {pattern}, observed {value}")],
                            let_stmt.failure.as_ref(),
                        )?;
                        self.bind_values(bindings.unwrap_or_default());
                    }
                    pattern => self.bind_pattern(pattern, value, binding_type.as_ref()),
                }
                Ok(None)
            }
            Stmt::Return(ReturnStmt { value: expr, .. }) => {
                let value = match expr {
                    Some(e) => self.eval_in_context(e, self.returns)?,
                    None => SimValue::Unit,
                };
                self.trace.push(TraceEvent::Return { value: value.clone() });
                Ok(Some(value))
            }
            Stmt::Expr(Expr::Block(stmts)) => self.exec_stmts(stmts, tail),
            Stmt::Discard(Expr::Block(stmts)) => self.exec_stmts(stmts, TailValue::Discard),
            Stmt::Discard(expr) => {
                let value = self.eval_expr(expr)?;
                Ok(if matches!(value, SimValue::LoopBreak(_) | SimValue::LoopContinue(_)) { Some(value) } else { None })
            }
            Stmt::Expr(expr) => {
                let value = match tail {
                    TailValue::Discard => self.eval_expr(expr)?,
                    TailValue::Value(context) => self.eval_in_context(expr, context)?,
                };
                // Only a callable's final expression (including a final if's
                // branches) supplies its implicit return. Intermediate values
                // and loop-body expressions are ordinary discarded statements.
                Ok(if tail != TailValue::Discard || matches!(value, SimValue::LoopBreak(_) | SimValue::LoopContinue(_)) {
                    Some(value)
                } else {
                    None
                })
            }
            Stmt::If(if_stmt) => {
                let cond = self.eval_expr(&if_stmt.condition)?;
                let taken = self.is_truthy(&cond)?;
                self.trace.push(TraceEvent::Branch { condition: cond, taken });
                if taken {
                    self.exec_stmts(&if_stmt.then_branch, tail)
                } else if let Some(else_branch) = &if_stmt.else_branch {
                    self.exec_stmts(else_branch, tail)
                } else {
                    Ok(None)
                }
            }
            Stmt::For(for_stmt) => {
                let iterable = self.eval_expr(&for_stmt.iterable)?;
                let items = match &iterable {
                    SimValue::Array(items) => items.clone(),
                    _ => vec![iterable],
                };
                // A loop variable has the iterable's element type.
                let element = self.expr_type(&for_stmt.iterable).and_then(|ty| element_type(&ty));
                for item in &items {
                    self.bump_steps()?;
                    self.bind_pattern(&for_stmt.pattern, item.clone(), element.as_ref());
                    if let Some(value) = self.exec_stmts(&for_stmt.body, TailValue::Discard)? {
                        match value {
                            SimValue::LoopBreak(label)
                                if label.as_ref().is_none_or(|label| for_stmt.label.as_ref() == Some(label)) =>
                            {
                                break;
                            }
                            SimValue::LoopContinue(label)
                                if label.as_ref().is_none_or(|label| for_stmt.label.as_ref() == Some(label)) =>
                            {
                                continue;
                            }
                            value => return Ok(Some(value)),
                        }
                    }
                }
                Ok(None)
            }
            Stmt::While(while_stmt) => {
                loop {
                    self.bump_steps()?;
                    let cond = self.eval_expr(&while_stmt.condition)?;
                    if !self.is_truthy(&cond)? {
                        break;
                    }
                    if let Some(value) = self.exec_stmts(&while_stmt.body, TailValue::Discard)? {
                        match value {
                            SimValue::LoopBreak(label)
                                if label.as_ref().is_none_or(|label| while_stmt.label.as_ref() == Some(label)) =>
                            {
                                break;
                            }
                            SimValue::LoopContinue(label)
                                if label.as_ref().is_none_or(|label| while_stmt.label.as_ref() == Some(label)) =>
                            {
                                continue;
                            }
                            value => return Ok(Some(value)),
                        }
                    }
                }
                Ok(None)
            }
            Stmt::Break(control) => Ok(Some(SimValue::LoopBreak(control.label.clone()))),
            Stmt::Continue(control) => Ok(Some(SimValue::LoopContinue(control.label.clone()))),
            Stmt::Borrow(borrow_stmt) => {
                let root = self
                    .env
                    .get(&borrow_stmt.root)
                    .cloned()
                    .ok_or_else(|| SimulateError::UndefinedVariable { name: borrow_stmt.root.clone() })?;
                let root_type = self.binding_types.get(&borrow_stmt.root).cloned();
                let previous = self.take_binding(&borrow_stmt.binding);
                self.env.insert(borrow_stmt.binding.clone(), root);
                // The borrowed value has the type of its root.
                if let Some(ty) = root_type {
                    self.binding_types.insert(borrow_stmt.binding.clone(), ty);
                }
                let result = self.exec_stmts(&borrow_stmt.body, TailValue::Discard);
                self.restore_binding(&borrow_stmt.binding, previous);
                result
            }
        }
    }

    fn finish_entry_flow(&self, flow: Option<SimValue>) -> Result<SimValue, SimulateError> {
        match flow.unwrap_or(SimValue::Unit) {
            SimValue::LoopBreak(label) => Err(SimulateError::Unsupported {
                description: format!("break{} escaped its loop", label.map_or(String::new(), |label| format!(" {label}"))),
            }),
            SimValue::LoopContinue(label) => Err(SimulateError::Unsupported {
                description: format!("continue{} escaped its loop", label.map_or(String::new(), |label| format!(" {label}"))),
            }),
            value => Ok(value),
        }
    }

    fn eval_expr(&mut self, expr: &Expr) -> Result<SimValue, SimulateError> {
        self.bump_steps()?;

        match expr {
            Expr::Integer(n) => Ok(SimValue::Integer(*n)),
            Expr::Bool(b) => Ok(SimValue::Bool(*b)),
            Expr::String(s) => Ok(SimValue::String(s.clone())),
            Expr::ByteString(bytes) => Ok(SimValue::Array(bytes.iter().map(|n| SimValue::Integer(*n as u128)).collect())),
            Expr::Identifier(name) => self
                .env
                .get(name)
                .cloned()
                .or_else(|| self.signed_constants.get(name).copied().map(SimValue::I32))
                .or_else(|| {
                    (self.enum_variants.get(name) == Some(&0)).then(|| SimValue::Struct { name: name.clone(), fields: Vec::new() })
                })
                .ok_or_else(|| SimulateError::UndefinedVariable { name: name.clone() }),
            Expr::Binary(bin) => {
                let left = self.eval_expr(&bin.left)?;
                if matches!(left, SimValue::Bool(value) if Some(value) == bin.op.short_circuit_value()) {
                    return Ok(left);
                }
                let right = self.eval_expr(&bin.right)?;
                self.eval_binary(&bin.op, &left, &right, self.expr_width(expr))
            }
            Expr::Unary(unary) => {
                let value = self.eval_expr(&unary.expr)?;
                self.eval_unary(&unary.op, &value)
            }
            Expr::Call(call) => self.eval_call(call),
            Expr::FieldAccess(access) => {
                let obj = self.eval_expr(&access.expr)?;
                match &obj {
                    SimValue::Struct { fields, .. } => fields
                        .iter()
                        .find(|(n, _)| n == &access.field)
                        .map(|(_, v)| v.clone())
                        .ok_or_else(|| SimulateError::UndefinedVariable { name: access.field.clone() }),
                    _ => Ok(SimValue::Simulated { ty: "field".to_string(), description: format!("{}.{}", obj, access.field) }),
                }
            }
            Expr::Index(index) => {
                let obj = self.eval_expr(&index.expr)?;
                let idx = self.eval_expr(&index.index)?;
                match (&obj, &idx) {
                    (SimValue::Array(items), SimValue::Integer(i)) => usize::try_from(*i)
                        .ok()
                        .and_then(|index| items.get(index).cloned())
                        .ok_or_else(|| SimulateError::UndefinedVariable { name: format!("[{}]", i) }),
                    _ => Ok(SimValue::Simulated { ty: "index".to_string(), description: format!("{}[{}]", obj, idx) }),
                }
            }
            Expr::Create(create) => {
                self.has_cell_ops = true;
                let fields: Vec<(String, String)> = create
                    .fields
                    .iter()
                    .map(|(name, expr)| {
                        let value = self.eval_expr(expr)?;
                        Ok((name.clone(), value.to_string()))
                    })
                    .collect::<Result<_, SimulateError>>()?;
                self.trace.push(TraceEvent::Create { ty: create.ty.clone(), fields: fields.clone() });
                Ok(SimValue::Simulated { ty: create.ty.clone(), description: "created cell".to_string() })
            }
            Expr::Consume(consume) => {
                self.has_cell_ops = true;
                let value = self.eval_expr(&consume.expr)?;
                self.trace.push(TraceEvent::Consume { description: value.to_string() });
                Ok(SimValue::Unit)
            }
            Expr::Destroy(destroy) => {
                self.has_cell_ops = true;
                // A quantity burn has no on-chain implementation: the VM exits
                // at the statement itself, whatever its operand would be.
                if matches!(destroy.policy, DestructionPolicy::BurnAmount { .. }) {
                    let error = crate::runtime_errors::CellScriptRuntimeError::QuantityBurnRuntimeRequired;
                    return Err(SimulateError::RuntimeError { code: error.code(), name: error.name().to_string() });
                }
                let value = self.eval_expr(&destroy.expr)?;
                self.trace.push(TraceEvent::Destroy { description: value.to_string() });
                Ok(SimValue::Unit)
            }
            Expr::ReadRef(read_ref) => {
                self.has_cell_ops = true;
                self.trace.push(TraceEvent::ReadRef { ty: read_ref.ty.clone() });
                Ok(SimValue::Simulated { ty: read_ref.ty.clone(), description: "read_ref cell dep".to_string() })
            }
            Expr::Claim(claim) => {
                self.has_cell_ops = true;
                let value = self.eval_expr(&claim.receipt)?;
                self.trace.push(TraceEvent::Claim { description: value.to_string() });
                Ok(SimValue::Simulated { ty: "claimed".to_string(), description: "claim".to_string() })
            }
            Expr::Settle(settle) => {
                self.has_cell_ops = true;
                let value = self.eval_expr(&settle.expr)?;
                self.trace.push(TraceEvent::Settle { description: value.to_string() });
                Ok(SimValue::Simulated { ty: "settled".to_string(), description: "settle".to_string() })
            }
            Expr::CreateUnique(_) | Expr::ReplaceUnique(_) => {
                self.has_cell_ops = true;
                Ok(SimValue::Simulated { ty: "unique".to_string(), description: "identity-aware".to_string() })
            }
            Expr::Assert(assert) => {
                let mut comparisons = Vec::new();
                let cond = self.eval_assert_condition(&assert.condition, &mut comparisons)?;
                let msg = self.eval_expr(&assert.message)?;
                self.check_assertion(cond, msg.to_string(), &comparisons)?;
                Ok(SimValue::Unit)
            }
            Expr::Require(require) => {
                self.eval_requirement(&require.condition, require.failure.as_ref())?;
                Ok(SimValue::Bool(true))
            }
            Expr::Block(stmts) => {
                let result = self.exec_stmts(stmts, TailValue::Value(Context::default()))?;
                Ok(result.unwrap_or(SimValue::Unit))
            }
            Expr::Tuple(exprs) => {
                let values: Vec<SimValue> = exprs.iter().map(|e| self.eval_expr(e)).collect::<Result<_, _>>()?;
                Ok(SimValue::Tuple(values))
            }
            Expr::Array(exprs) => {
                let values: Vec<SimValue> = exprs.iter().map(|e| self.eval_expr(e)).collect::<Result<_, _>>()?;
                Ok(SimValue::Array(values))
            }
            Expr::If(if_expr) => {
                let cond = self.eval_expr(&if_expr.condition)?;
                let taken = self.is_truthy(&cond)?;
                if taken {
                    self.eval_expr(&if_expr.then_branch)
                } else {
                    self.eval_expr(&if_expr.else_branch)
                }
            }
            Expr::Cast(cast) => {
                if cast.ty == Type::I32 {
                    if Self::signed_literal(&cast.expr).is_some() {
                        return self.eval_in_context(&cast.expr, Context { signed: true, width: None });
                    }
                    return Self::cast_i32(self.eval_expr(&cast.expr)?);
                }
                let value = self.eval_expr(&cast.expr)?;
                let maximum = match &cast.ty {
                    Type::U8 => u128::from(u8::MAX),
                    Type::U16 => u128::from(u16::MAX),
                    Type::U32 => u128::from(u32::MAX),
                    Type::U64 => u128::from(u64::MAX),
                    Type::Named(name) if name == "usize" => u128::from(u64::MAX),
                    Type::U128 => u128::MAX,
                    _ => return Ok(value),
                };
                let number = match value {
                    SimValue::I32(n) => u128::try_from(n).map_err(|_| Self::numeric_range_error())?,
                    SimValue::Integer(n) => n,
                    _ => return Ok(value),
                };
                if number > maximum {
                    return Err(Self::numeric_range_error());
                }
                Ok(SimValue::Integer(number))
            }
            Expr::Range(_range) => Ok(SimValue::Simulated { ty: "range".to_string(), description: "range".to_string() }),
            Expr::StructInit(init) => {
                let mut fields = if let Some(base) = &init.base {
                    match self.eval_expr(base)? {
                        SimValue::Struct { name, fields } if name == init.ty => fields,
                        value => return Err(SimulateError::TypeError { expected: init.ty.clone(), got: value.to_string() }),
                    }
                } else {
                    Vec::new()
                };
                for (name, expr) in &init.fields {
                    let declared = self.struct_fields.get(&init.ty).and_then(|fields| fields.get(name));
                    let value = self.eval_in_context(expr, Context::of(declared))?;
                    if let Some((_, old)) = fields.iter_mut().find(|(field, _)| field == name) {
                        *old = value;
                    } else {
                        fields.push((name.clone(), value));
                    }
                }
                Ok(SimValue::Struct { name: init.ty.clone(), fields })
            }
            Expr::Match(value) => {
                let scrutinee = self.eval_expr(&value.expr)?;
                if matches!(scrutinee, SimValue::Simulated { .. }) {
                    return Err(SimulateError::Unsupported { description: "match needs a concrete value".to_string() });
                }
                for arm in &value.arms {
                    if let Some(bindings) = Self::match_value(&arm.pattern, &scrutinee) {
                        let saved = bindings.iter().map(|(name, _)| (name.clone(), self.take_binding(name))).collect::<Vec<_>>();
                        self.bind_values(bindings);
                        let result = self.eval_expr(&arm.value);
                        for (name, prior) in saved {
                            self.restore_binding(&name, prior);
                        }
                        return result;
                    }
                }
                Err(SimulateError::TypeError { expected: "a matching arm".to_string(), got: scrutinee.to_string() })
            }
            Expr::Assign(assign) => self.eval_assignment(assign),
            Expr::RequireBlock(require_block) => {
                for expr in &require_block.expressions {
                    self.eval_requirement(expr, None)?;
                }
                Ok(SimValue::Unit)
            }
            Expr::Preserve(preserve) => {
                // Each listed field of the output keeps the input's value.
                // Only concrete cells decide it: one the simulator merely
                // traced would pass any preservation claim.
                let mut equal = true;
                let mut compared = Vec::new();
                for field in &preserve.fields {
                    let before = self.cell_field(&preserve.input_name, field)?;
                    let after = self.cell_field(&preserve.output_name, field)?;
                    equal &= before == after;
                    compared.push(format!("{field}: {before} -> {after}"));
                }
                self.check_assertion(
                    SimValue::Bool(equal),
                    format!("preserve {} from {}", preserve.output_name, preserve.input_name),
                    &compared,
                )?;
                Ok(SimValue::Bool(equal))
            }
            // An authoring successor relation is rewritten by the compiler
            // into field and metadata requirements; nothing here evaluates it.
            Expr::ReplaceRelation(relation) => Err(SimulateError::Unsupported {
                description: format!("replace {} -> {} is not evaluated by the simulator", relation.before, relation.after),
            }),
            Expr::StdlibCall(call) => {
                let qualified = format!("std::{}::{}", call.namespace, call.name);
                // `std::accounting::conserved(output, input)` requires equal `amount` fields.
                if qualified == "std::accounting::conserved" {
                    let [Expr::Identifier(output), Expr::Identifier(input)] = call.args.as_slice() else {
                        return Err(SimulateError::Unsupported { description: format!("{qualified} expects two cells") });
                    };
                    let before = self.cell_field(input, "amount")?;
                    let after = self.cell_field(output, "amount")?;
                    self.check_assertion(
                        SimValue::Bool(before == after),
                        format!("{qualified}({output}, {input})"),
                        &[format!("amount: {before} -> {after}")],
                    )?;
                    return Ok(SimValue::Bool(before == after));
                }
                // Every other helper lowers to checks this interpreter does not run.
                Err(SimulateError::Unsupported { description: format!("{qualified} is not evaluated by the simulator") })
            }
        }
    }

    fn eval_assignment(&mut self, assignment: &AssignExpr) -> Result<SimValue, SimulateError> {
        let signed = matches!(self.assignment_shape(&assignment.target), Some(SimValue::I32(_)));
        let width = if signed { None } else { self.expr_width(&assignment.target) };
        let rhs = self.eval_in_context(&assignment.value, Context { signed, width })?;
        let mut projections = Vec::new();
        let name = self.eval_assignment_place(&assignment.target, &mut projections)?;
        let mut local = self.env.get(name).cloned().ok_or_else(|| SimulateError::UndefinedVariable { name: name.into() })?;
        let mut target = &mut local;
        for projection in projections {
            target = match (projection, target) {
                (AssignmentProjection::Index(index), SimValue::Array(items)) => {
                    items.get_mut(index).ok_or_else(Self::assignment_bounds_error)?
                }
                (AssignmentProjection::Field(field), SimValue::Struct { fields, .. }) => fields
                    .iter_mut()
                    .find(|(name, _)| name == field)
                    .map(|(_, value)| value)
                    .ok_or_else(|| SimulateError::UndefinedVariable { name: field.into() })?,
                (AssignmentProjection::Field(field), SimValue::Tuple(items)) => field
                    .parse::<usize>()
                    .ok()
                    .and_then(|index| items.get_mut(index))
                    .ok_or_else(|| SimulateError::UndefinedVariable { name: field.into() })?,
                _ => return Err(Self::unknown_assignment_shape()),
            };
        }
        let value = match assignment.op {
            AssignOp::Assign => rhs,
            AssignOp::AddAssign => self.eval_binary(&BinaryOp::Add, target, &rhs, width)?,
        };
        *target = value.clone();
        self.env.insert(name.into(), local);
        Ok(value)
    }

    fn assignment_shape(&self, target: &Expr) -> Option<&SimValue> {
        match target {
            Expr::Identifier(name) => self.env.get(name),
            Expr::Index(index) => match self.assignment_shape(&index.expr)? {
                SimValue::Array(items) => items.first(),
                _ => None,
            },
            Expr::FieldAccess(field) => match self.assignment_shape(&field.expr)? {
                SimValue::Struct { fields, .. } => fields.iter().find(|(name, _)| name == &field.field).map(|(_, value)| value),
                SimValue::Tuple(items) => items.get(field.field.parse::<usize>().ok()?),
                _ => None,
            },
            _ => None,
        }
    }

    fn eval_assignment_place<'a>(
        &mut self,
        target: &'a Expr,
        projections: &mut Vec<AssignmentProjection<'a>>,
    ) -> Result<&'a str, SimulateError> {
        match target {
            Expr::Identifier(name) => Ok(name),
            Expr::FieldAccess(field) => {
                let root = self.eval_assignment_place(&field.expr, projections)?;
                projections.push(AssignmentProjection::Field(&field.field));
                Ok(root)
            }
            Expr::Index(index) => {
                let root = self.eval_assignment_place(&index.expr, projections)?;
                let position = self.eval_expr(&index.index)?;
                let SimValue::Integer(position) = position else {
                    return Err(SimulateError::TypeError { expected: "unsigned array index".into(), got: position.to_string() });
                };
                let Some(SimValue::Array(items)) = self.assignment_shape(&index.expr) else {
                    return Err(Self::unknown_assignment_shape());
                };
                let selected = usize::try_from(position)
                    .ok()
                    .filter(|selected| *selected < items.len())
                    .ok_or_else(Self::assignment_bounds_error)?;
                projections.push(AssignmentProjection::Index(selected));
                Ok(root)
            }
            _ => Err(Self::unknown_assignment_shape()),
        }
    }

    fn assignment_bounds_error() -> SimulateError {
        let error = crate::runtime_errors::CellScriptRuntimeError::BoundsCheckFailed;
        SimulateError::RuntimeError { code: error.code(), name: error.name().to_string() }
    }

    fn unknown_assignment_shape() -> SimulateError {
        SimulateError::Unsupported { description: "projected assignment requires a concrete local aggregate".into() }
    }

    fn signed_literal(expr: &Expr) -> Option<i32> {
        match expr {
            Expr::Integer(value) => i32::try_from(*value).ok(),
            _ => checked_negative_i32(expr.negated_integer_magnitude()?),
        }
    }

    fn numeric_range_error() -> SimulateError {
        let error = crate::runtime_errors::CellScriptRuntimeError::NumericOrDiscriminantInvalid;
        SimulateError::RuntimeError { code: error.code(), name: error.name().to_string() }
    }

    fn cast_i32(value: SimValue) -> Result<SimValue, SimulateError> {
        match value {
            SimValue::Integer(n) => i32::try_from(n).map(SimValue::I32).map_err(|_| Self::numeric_range_error()),
            _ => Ok(value),
        }
    }

    /// Evaluates an expression for which the source states a type: a typed
    /// binding, a parameter, a field, or a returned value. The VM computes an
    /// expression of undecided width at the stated width, so a sum of
    /// literals bound to a `u8` wraps to eight bits. An expression whose
    /// operands state a width keeps it, whatever the context says.
    fn eval_in_context(&mut self, expr: &Expr, context: Context) -> Result<SimValue, SimulateError> {
        if context == Context::default() {
            return self.eval_expr(expr);
        }
        if context.signed {
            if let Some(value) = Self::signed_literal(expr) {
                self.bump_steps()?;
                if matches!(expr, Expr::Unary(_)) {
                    self.bump_steps()?;
                }
                return Ok(SimValue::I32(value));
            }
            match expr {
                Expr::Binary(binary)
                    if !matches!(
                        binary.op,
                        BinaryOp::Eq
                            | BinaryOp::Ne
                            | BinaryOp::Lt
                            | BinaryOp::Le
                            | BinaryOp::Gt
                            | BinaryOp::Ge
                            | BinaryOp::And
                            | BinaryOp::Or
                    ) =>
                {
                    self.bump_steps()?;
                    let left = self.eval_in_context(&binary.left, context)?;
                    let shift = matches!(binary.op, BinaryOp::Shl | BinaryOp::Shr);
                    let right = self.eval_in_context(&binary.right, if shift { Context::default() } else { context })?;
                    self.eval_binary(&binary.op, &left, &right, None)
                }
                Expr::If(branch) => {
                    self.bump_steps()?;
                    let condition = self.eval_expr(&branch.condition)?;
                    let selected = if self.is_truthy(&condition)? { &branch.then_branch } else { &branch.else_branch };
                    self.eval_in_context(selected, context)
                }
                Expr::Block(statements) => {
                    self.bump_steps()?;
                    let value = self.exec_stmts(statements, TailValue::Value(context))?.unwrap_or(SimValue::Unit);
                    Self::cast_i32(value)
                }
                _ => Self::cast_i32(self.eval_expr(expr)?),
            }
        } else {
            match expr {
                Expr::Binary(binary) => {
                    self.bump_steps()?;
                    // Operands of a stated type keep their own width.
                    let width = self.expr_width(expr).or(context.width);
                    let left = self.eval_in_context(&binary.left, Context { width, ..context })?;
                    let shift = matches!(binary.op, BinaryOp::Shl | BinaryOp::Shr);
                    let right =
                        self.eval_in_context(&binary.right, if shift { Context::default() } else { Context { width, ..context } })?;
                    self.eval_binary(&binary.op, &left, &right, width)
                }
                Expr::If(branch) => {
                    self.bump_steps()?;
                    let condition = self.eval_expr(&branch.condition)?;
                    let selected = if self.is_truthy(&condition)? { &branch.then_branch } else { &branch.else_branch };
                    self.eval_in_context(selected, context)
                }
                Expr::Block(statements) => {
                    self.bump_steps()?;
                    let value = self.exec_stmts(statements, TailValue::Value(context))?.unwrap_or(SimValue::Unit);
                    Self::conform(value, context.width)
                }
                _ => Self::conform(self.eval_expr(expr)?, context.width.or(self.expr_width(expr))),
            }
        }
    }

    /// The type an expression has through its operands, before any binding,
    /// parameter or return states one for it.
    fn expr_type(&self, expr: &Expr) -> Option<Type> {
        match expr {
            Expr::Integer(value) => (*value > u128::from(u64::MAX)).then_some(Type::U128),
            Expr::Identifier(name) => self.binding_types.get(name).cloned(),
            Expr::Cast(cast) => Some(cast.ty.clone()),
            Expr::StructInit(init) => Some(Type::Named(init.ty.clone())),
            Expr::FieldAccess(access) => match self.expr_type(&access.expr)? {
                Type::Named(owner) => self.struct_fields.get(&owner)?.get(&access.field).cloned(),
                // `tuple.0` names a field by position.
                Type::Tuple(items) => access.field.parse::<usize>().ok().and_then(|index| items.get(index).cloned()),
                _ => None,
            },
            Expr::Call(call) => match call.func.as_ref() {
                Expr::Identifier(name) => self.return_types.get(name).cloned(),
                _ => None,
            },
            Expr::Binary(binary) => binary_result_type(binary.op, self.expr_type(&binary.left), self.expr_type(&binary.right)),
            Expr::If(if_expr) => self.expr_type(&if_expr.then_branch),
            Expr::Block(statements) => statements.last().and_then(|statement| match statement {
                Stmt::Expr(expression) | Stmt::Discard(expression) => self.expr_type(expression),
                _ => None,
            }),
            // An index reads the element of what it indexes, as on chain.
            Expr::Index(index) => self.expr_type(&index.expr).and_then(|ty| element_type(&ty)),
            Expr::Tuple(expressions) => {
                Some(Type::Tuple(expressions.iter().map(|expression| self.expr_type(expression)).collect::<Option<Vec<_>>>()?))
            }
            Expr::Array(expressions) if !expressions.is_empty() => {
                let element = self.expr_type(&expressions[0])?;
                expressions[1..]
                    .iter()
                    .all(|expression| self.expr_type(expression) == Some(element.clone()))
                    .then(|| Type::Array(Box::new(element), expressions.len()))
            }
            _ => None,
        }
    }

    /// A field of a concrete record or Cell binding. Anything else decides no check.
    fn cell_field(&self, cell: &str, field: &str) -> Result<SimValue, SimulateError> {
        match self.env.get(cell) {
            Some(SimValue::Struct { fields, .. }) => {
                fields.iter().find(|(name, _)| name == field).map(|(_, value)| value.clone()).ok_or_else(|| {
                    SimulateError::Unsupported {
                        description: format!("'{cell}' has no concrete '{field}' field; the simulator cannot decide a check of it"),
                    }
                })
            }
            Some(value) => Err(Self::undecided(value, &format!("the '{field}' field of '{cell}'"))),
            None => Err(SimulateError::Unsupported {
                description: format!("'{cell}' has no concrete value; the simulator cannot decide a check of it"),
            }),
        }
    }

    fn expr_width(&self, expr: &Expr) -> Option<u8> {
        self.expr_type(expr).and_then(|ty| unsigned_width(&ty))
    }

    /// A new binding must not inherit a shadowed binding's width.
    fn set_binding(&mut self, name: &str, value: SimValue) {
        self.binding_types.remove(name);
        self.env.insert(name.to_string(), value);
    }

    /// A value stored where the source states an unsigned type. The VM only
    /// reaches the store for a value that fits; the checker rejects the rest.
    fn conform(value: SimValue, width: Option<u8>) -> Result<SimValue, SimulateError> {
        match (value, width) {
            (SimValue::Integer(value), Some(width)) if value > mask(width) => Err(Self::numeric_range_error()),
            (value, _) => Ok(value),
        }
    }

    /// A binary expression, computed at the width its operands state. The VM
    /// wraps a result to that width, rejects a shift by the width or more,
    /// and exits on division by zero.
    fn eval_binary(&self, op: &BinaryOp, left: &SimValue, right: &SimValue, width: Option<u8>) -> Result<SimValue, SimulateError> {
        if matches!(left, SimValue::I32(_)) || matches!(right, SimValue::I32(_)) {
            return Self::eval_signed_binary(op, left, right);
        }
        if matches!(op, BinaryOp::Eq | BinaryOp::Ne)
            && let Some(equal) = Self::concrete_equal(left, right)
        {
            return Ok(SimValue::Bool(equal == (*op == BinaryOp::Eq)));
        }
        match (left, right) {
            (SimValue::Integer(l), SimValue::Integer(r)) => Ok(match op {
                BinaryOp::Add => SimValue::Integer(wrapped(l.overflowing_add(*r), width)?),
                BinaryOp::Sub => SimValue::Integer(wrapped(l.overflowing_sub(*r), width)?),
                BinaryOp::Mul => SimValue::Integer(wrapped(l.overflowing_mul(*r), width)?),
                BinaryOp::Div => {
                    if *r == 0 {
                        return Err(Self::numeric_range_error());
                    }
                    SimValue::Integer(l / r)
                }
                BinaryOp::Mod => {
                    if *r == 0 {
                        return Err(Self::numeric_range_error());
                    }
                    SimValue::Integer(l % r)
                }
                BinaryOp::Eq | BinaryOp::Ne => unreachable!("concrete equality is handled above"),
                BinaryOp::Lt => SimValue::Bool(l < r),
                BinaryOp::Le => SimValue::Bool(l <= r),
                BinaryOp::Gt => SimValue::Bool(l > r),
                BinaryOp::Ge => SimValue::Bool(l >= r),
                BinaryOp::And => SimValue::Bool(*l != 0 && *r != 0),
                BinaryOp::Or => SimValue::Bool(*l != 0 || *r != 0),
                BinaryOp::BitAnd => SimValue::Integer(l & r),
                BinaryOp::BitOr => SimValue::Integer(l | r),
                BinaryOp::BitXor => SimValue::Integer(l ^ r),
                BinaryOp::Shl | BinaryOp::Shr => {
                    // A shift by the width of the value, or by 64 bits when no
                    // operand states a width, is out of range for the VM.
                    if *r >= u128::from(width.unwrap_or(64)) {
                        let error = crate::runtime_errors::CellScriptRuntimeError::ShiftAmountInvalid;
                        return Err(SimulateError::RuntimeError { code: error.code(), name: error.name().to_string() });
                    }
                    SimValue::Integer(if *op == BinaryOp::Shl { wrapped(l.overflowing_shl(*r as u32), width)? } else { l >> r })
                }
            }),
            (SimValue::Bool(l), SimValue::Bool(r)) => Ok(match op {
                BinaryOp::Eq | BinaryOp::Ne => unreachable!("concrete equality is handled above"),
                BinaryOp::And => SimValue::Bool(*l && *r),
                BinaryOp::Or => SimValue::Bool(*l || *r),
                _ => return Err(SimulateError::TypeError { expected: "integer".to_string(), got: "bool".to_string() }),
            }),
            // A value the simulator only traced has no bits to compute with.
            _ => Err(Self::undecided(left, &format!("{op:?}"))),
        }
    }

    /// The simulator holds no concrete value for this operand, so it cannot
    /// report what the VM would compute or decide.
    fn undecided(operand: &SimValue, operation: &str) -> SimulateError {
        SimulateError::Unsupported {
            description: format!("{operation} needs a concrete value, found {operand}; the simulator cannot decide it"),
        }
    }

    fn eval_signed_binary(op: &BinaryOp, left: &SimValue, right: &SimValue) -> Result<SimValue, SimulateError> {
        let signed = |value: &SimValue| match value {
            SimValue::I32(n) => Ok(*n),
            SimValue::Integer(n) => i32::try_from(*n).map_err(|_| Self::numeric_range_error()),
            _ => Err(SimulateError::TypeError { expected: "i32".to_string(), got: value.to_string() }),
        };
        let left = signed(left)?;
        if matches!(op, BinaryOp::Shl | BinaryOp::Shr) {
            let SimValue::Integer(count) = right else {
                return Err(SimulateError::TypeError { expected: "unsigned shift count".to_string(), got: right.to_string() });
            };
            if *count >= 32 {
                let error = crate::runtime_errors::CellScriptRuntimeError::ShiftAmountInvalid;
                return Err(SimulateError::RuntimeError { code: error.code(), name: error.name().to_string() });
            }
            return Ok(SimValue::I32(if *op == BinaryOp::Shl { left << *count as u32 } else { left >> *count as u32 }));
        }
        let right = signed(right)?;
        if right == 0 && matches!(op, BinaryOp::Div | BinaryOp::Mod) {
            return Err(Self::numeric_range_error());
        }
        Ok(match op {
            BinaryOp::Add => SimValue::I32(left.wrapping_add(right)),
            BinaryOp::Sub => SimValue::I32(left.wrapping_sub(right)),
            BinaryOp::Mul => SimValue::I32(left.wrapping_mul(right)),
            BinaryOp::Div => SimValue::I32(left.wrapping_div(right)),
            BinaryOp::Mod => SimValue::I32(left.wrapping_rem(right)),
            BinaryOp::BitAnd => SimValue::I32(left & right),
            BinaryOp::BitOr => SimValue::I32(left | right),
            BinaryOp::BitXor => SimValue::I32(left ^ right),
            BinaryOp::Eq => SimValue::Bool(left == right),
            BinaryOp::Ne => SimValue::Bool(left != right),
            BinaryOp::Lt => SimValue::Bool(left < right),
            BinaryOp::Le => SimValue::Bool(left <= right),
            BinaryOp::Gt => SimValue::Bool(left > right),
            BinaryOp::Ge => SimValue::Bool(left >= right),
            BinaryOp::And | BinaryOp::Or | BinaryOp::Shl | BinaryOp::Shr => {
                return Err(SimulateError::Unsupported { description: format!("operator {op:?} on i32") });
            }
        })
    }

    fn concrete_equal(left: &SimValue, right: &SimValue) -> Option<bool> {
        let equal = match (left, right) {
            (SimValue::Integer(left), SimValue::Integer(right)) => left == right,
            (SimValue::I32(left), SimValue::I32(right)) => left == right,
            (SimValue::Bool(left), SimValue::Bool(right)) => left == right,
            (SimValue::String(left), SimValue::String(right)) => left == right,
            (SimValue::Unit, SimValue::Unit) => true,
            (SimValue::Struct { name: left_name, fields: left }, SimValue::Struct { name: right_name, fields: right }) => {
                if left_name != right_name || left.len() != right.len() {
                    return Some(false);
                }
                for (field, left) in left {
                    let (_, right) = right.iter().find(|(name, _)| name == field)?;
                    if !Self::concrete_equal(left, right)? {
                        return Some(false);
                    }
                }
                true
            }
            (SimValue::Array(left), SimValue::Array(right)) | (SimValue::Tuple(left), SimValue::Tuple(right)) => {
                if left.len() != right.len() {
                    return Some(false);
                }
                for (left, right) in left.iter().zip(right) {
                    if !Self::concrete_equal(left, right)? {
                        return Some(false);
                    }
                }
                true
            }
            _ => return None,
        };
        Some(equal)
    }

    fn eval_unary(&self, op: &UnaryOp, value: &SimValue) -> Result<SimValue, SimulateError> {
        match (op, value) {
            (UnaryOp::Neg, SimValue::I32(n)) => Ok(SimValue::I32(n.wrapping_neg())),
            (UnaryOp::Not, SimValue::Bool(b)) => Ok(SimValue::Bool(!b)),
            (UnaryOp::Not, SimValue::Integer(n)) => Ok(SimValue::Bool(*n == 0)),
            // Only `i32` negates; an unsigned value or one the simulator only
            // traced has no result to report.
            _ => Err(Self::undecided(value, &format!("unary {op:?}"))),
        }
    }

    fn eval_call(&mut self, call: &CallExpr) -> Result<SimValue, SimulateError> {
        let func_name = match call.func.as_ref() {
            Expr::Identifier(name) => name.clone(),
            _ => {
                return Err(SimulateError::Unsupported {
                    description: "the simulator does not evaluate an indirect or method call".to_string(),
                })
            }
        };

        if func_name == "__cellscript_consume_each" {
            return self.eval_bounded_consume_each(call);
        }
        if func_name == "__cellscript_create_each" {
            return self.eval_bounded_create_each(call);
        }

        if matches!(
            func_name.as_str(),
            "witness::count"
                | "witness::byte"
                | "witness::u32_le"
                | "witness::u64_le"
                | "ckb::cell_data_u8"
                | "ckb::cell_data_hash_field"
                | "ckb::cell_lock_size"
                | "ckb::cell_type_size"
                | "ckb::cell_lock_u8"
                | "ckb::cell_type_u8"
                | "ckb::input_since_at"
                | "ckb::input_has_header"
                | "dao::try_input_accumulated_rate"
                | "ckb::input_since_raw"
                | "ckb::exec_cell_dep_u8_args"
                | "ckb::exec_cell_dep_hex4"
                | "ckb::spawn_wait_cell_dep_hex4"
                | "ckb::trusted_exec_cell_dep_no_args"
                | "ckb::trusted_exec_cell_dep_u8_args"
                | "ckb::trusted_exec_cell_dep_hex4"
                | "ckb::trusted_spawn_wait_cell_dep_hex4"
                | "ckb::trusted_spawn_wait_cell_dep_no_args"
                | "ckb::trusted_spawn_read_cell_dep_u64"
                | "ckb::trusted_spawn_read_cell_dep_bytes"
                | "pipe_write_bytes"
                | "pipe_write_packed"
                | "ckb::transaction_u32_le"
                | "ckb::transaction_blake2b_gather"
                | "ckb::transaction_blake2b_personalized"
                | "witness::blake2b_select_chunks"
                | "witness::bytes32"
                | "witness::blake2b_span"
                | "witness::type_policy_args_blake2b"
                | "ckb::cell_data_blake2b_span"
                | "ckb::raw_transaction_hash_without_cell_deps"
        ) {
            return Err(SimulateError::Unsupported {
                description: format!("{func_name} requires CKB transaction bytes; run a CKB-VM transaction fixture"),
            });
        }

        let param_types: Vec<Option<Type>> = self
            .functions
            .get(&func_name)
            .map(|(params, _, _)| params.iter().map(|param| Some(param.ty.clone())).collect())
            .unwrap_or_default();
        let args: Vec<SimValue> = call
            .args
            .iter()
            .enumerate()
            .map(|(index, expr)| self.eval_in_context(expr, Context::of(param_types.get(index).and_then(Option::as_ref))))
            .collect::<Result<_, _>>()?;
        let arg_strs: Vec<String> = args.iter().map(|v| v.to_string()).collect();

        match func_name.as_str() {
            "bytes::concat" => {
                let mut bytes = Vec::new();
                for value in args {
                    let SimValue::Array(items) = value else {
                        return Ok(SimValue::Simulated { ty: "bytes".into(), description: "bytes::concat".into() });
                    };
                    bytes.extend(items);
                }
                return Ok(SimValue::Array(bytes));
            }
            "vec_new" | "Vec::new" => return Ok(SimValue::Array(Vec::new())),
            "push" => {
                return Ok(SimValue::Unit);
            }
            "len" | "length" => {
                if let Some(SimValue::Array(items)) = args.first() {
                    return Ok(SimValue::Integer(items.len() as u128));
                }
                return Ok(SimValue::Simulated { ty: "len".to_string(), description: "len()".to_string() });
            }
            _ => {}
        }

        self.trace.push(TraceEvent::Call { name: func_name.clone(), args: arg_strs });

        if self.functions.contains_key(&func_name) {
            return self.simulate_function(&func_name, &args);
        }
        if self.enum_variants.get(&func_name) == Some(&args.len()) {
            return Ok(SimValue::Struct {
                name: func_name,
                fields: args.into_iter().enumerate().map(|(index, value)| (index.to_string(), value)).collect(),
            });
        }
        // No other call is evaluated. A runtime verifier dropped here would
        // report success for a program the chain rejects.
        Err(SimulateError::Unsupported {
            description: format!("{func_name} is not evaluated by the simulator; run a CKB-VM transaction fixture"),
        })
    }

    fn eval_bounded_consume_each(&mut self, call: &CallExpr) -> Result<SimValue, SimulateError> {
        let [Expr::Identifier(binding), Expr::Identifier(collection_binding), Expr::Block(body)] = call.args.as_slice() else {
            return Err(SimulateError::Unsupported {
                description: "consume_each has an invalid internal bounded-collection shape".to_string(),
            });
        };
        let collection = self
            .env
            .get(collection_binding)
            .cloned()
            .ok_or_else(|| SimulateError::UndefinedVariable { name: collection_binding.clone() })?;
        let SimValue::Array(items) = collection else {
            return Err(SimulateError::TypeError {
                expected: "BoundedCellSet simulation array".to_string(),
                got: collection.to_string(),
            });
        };
        let max_elements = self.bounded_collection_limits.get(collection_binding).copied().ok_or_else(|| {
            SimulateError::Unsupported { description: format!("consume_each collection '{collection_binding}' has no declared bound") }
        })?;
        if items.len() > max_elements {
            let error = crate::runtime_errors::CellScriptRuntimeError::CollectionBoundsInvalid;
            return Err(SimulateError::RuntimeError { code: error.code(), name: error.name().to_string() });
        }

        self.has_cell_ops = true;
        let previous = self.take_binding(binding);
        for item in items {
            self.bump_steps()?;
            self.trace.push(TraceEvent::Consume { description: item.to_string() });
            self.set_binding(binding, item);
            for stmt in body {
                let flow = match self.exec_stmt(stmt, TailValue::Discard) {
                    Ok(flow) => flow,
                    Err(error) => {
                        self.restore_binding(binding, previous);
                        return Err(error);
                    }
                };
                if flow.is_some_and(|flow| matches!(flow, SimValue::LoopBreak(_) | SimValue::LoopContinue(_))) {
                    self.restore_binding(binding, previous);
                    return Err(SimulateError::Unsupported {
                        description: "loop control is not supported inside consume_each".to_string(),
                    });
                }
            }
        }
        self.restore_binding(binding, previous);
        Ok(SimValue::Unit)
    }

    fn eval_bounded_create_each(&mut self, call: &CallExpr) -> Result<SimValue, SimulateError> {
        let [Expr::Identifier(binding), Expr::Identifier(collection_binding), Expr::Block(body)] = call.args.as_slice() else {
            return Err(SimulateError::Unsupported {
                description: "create_each has an invalid internal bounded-collection shape".to_string(),
            });
        };
        let collection = self
            .env
            .get(collection_binding)
            .cloned()
            .ok_or_else(|| SimulateError::UndefinedVariable { name: collection_binding.clone() })?;
        let SimValue::Array(items) = collection else {
            return Err(SimulateError::TypeError {
                expected: "BoundedList simulation array".to_string(),
                got: collection.to_string(),
            });
        };
        let max_elements = self.bounded_collection_limits.get(collection_binding).copied().ok_or_else(|| {
            SimulateError::Unsupported { description: format!("create_each collection '{collection_binding}' has no declared bound") }
        })?;
        if items.len() > max_elements {
            let error = crate::runtime_errors::CellScriptRuntimeError::CollectionBoundsInvalid;
            return Err(SimulateError::RuntimeError { code: error.code(), name: error.name().to_string() });
        }

        self.has_cell_ops = true;
        let previous = self.take_binding(binding);
        for item in items {
            self.bump_steps()?;
            self.set_binding(binding, item);
            for stmt in body {
                let flow = match self.exec_stmt(stmt, TailValue::Discard) {
                    Ok(flow) => flow,
                    Err(error) => {
                        self.restore_binding(binding, previous);
                        return Err(error);
                    }
                };
                if flow.is_some_and(|flow| matches!(flow, SimValue::LoopBreak(_) | SimValue::LoopContinue(_))) {
                    self.restore_binding(binding, previous);
                    return Err(SimulateError::Unsupported {
                        description: "loop control is not supported inside create_each".to_string(),
                    });
                }
            }
        }
        self.restore_binding(binding, previous);
        Ok(SimValue::Unit)
    }

    fn take_binding(&mut self, binding: &str) -> Option<(SimValue, Option<Type>)> {
        let value = self.env.remove(binding)?;
        Some((value, self.binding_types.remove(binding)))
    }

    fn restore_binding(&mut self, binding: &str, previous: Option<(SimValue, Option<Type>)>) {
        self.take_binding(binding);
        if let Some((value, ty)) = previous {
            self.env.insert(binding.into(), value);
            if let Some(ty) = ty {
                self.binding_types.insert(binding.into(), ty);
            }
        }
    }

    /// `ty` is the declared or inferred type of the value: an element of a
    /// tuple pattern has the type at its position.
    fn bind_pattern(&mut self, pattern: &BindingPattern, value: SimValue, ty: Option<&Type>) {
        match pattern {
            BindingPattern::Name(name) => {
                self.trace.push(TraceEvent::Bind { name: name.clone(), value: value.clone() });
                self.set_binding(name, value);
                if ty.is_some_and(tracks_type) {
                    self.binding_types.insert(name.clone(), ty.cloned().unwrap());
                }
            }
            BindingPattern::Tuple(patterns) => {
                if let SimValue::Tuple(values) = value {
                    let items = ty.and_then(|ty| match ty {
                        Type::Tuple(items) => Some(items.as_slice()),
                        _ => None,
                    });
                    for ((pattern, value), item) in
                        patterns.iter().zip(values).zip(items.unwrap_or(&[]).iter().map(Some).chain(std::iter::repeat(None)))
                    {
                        self.bind_pattern(pattern, value, item);
                    }
                }
            }
            BindingPattern::Wildcard | BindingPattern::Record(_) | BindingPattern::Required(_) => {}
        }
    }

    fn bind_values(&mut self, bindings: Vec<(String, SimValue)>) {
        for (name, value) in bindings {
            self.trace.push(TraceEvent::Bind { name: name.clone(), value: value.clone() });
            self.set_binding(&name, value);
        }
    }

    fn match_value(pattern: &MatchPattern, value: &SimValue) -> Option<Vec<(String, SimValue)>> {
        let mut bindings = Vec::new();
        match (pattern, value) {
            (MatchPattern::NegatedInteger(n), SimValue::I32(value)) if crate::ast::checked_negative_i32(*n) == Some(*value) => {}
            (MatchPattern::Integer(n), SimValue::Integer(value)) if n == value => {}
            (MatchPattern::Integer(n), SimValue::I32(value)) if u128::try_from(*value) == Ok(*n) => {}
            (MatchPattern::Wildcard, _) => {}
            (MatchPattern::Binding(name), value) => bindings.push((name.clone(), value.clone())),
            (MatchPattern::Tuple(patterns), SimValue::Tuple(values)) if patterns.len() == values.len() => {
                for (pattern, value) in patterns.iter().zip(values) {
                    bindings.extend(Self::match_value(pattern, value)?);
                }
            }
            (MatchPattern::Struct { path, fields, .. }, SimValue::Struct { name, fields: values }) if path == name => {
                for (field, pattern) in fields {
                    let value = values.iter().find(|(name, _)| name == field)?.1.clone();
                    bindings.extend(Self::match_value(pattern, &value)?);
                }
            }
            (MatchPattern::Variant { path, fields }, SimValue::Struct { name, fields: values })
                if fields.len() == values.len()
                    && (path == name || name.rsplit_once("::").is_some_and(|(_, variant)| variant == path)) =>
            {
                for (pattern, (_, value)) in fields.iter().zip(values) {
                    bindings.extend(Self::match_value(pattern, value)?);
                }
            }
            (MatchPattern::Or(patterns), value) => return patterns.iter().find_map(|pattern| Self::match_value(pattern, value)),
            _ => return None,
        }
        Some(bindings)
    }

    fn eval_assert_condition(&mut self, expr: &Expr, comparisons: &mut Vec<String>) -> Result<SimValue, SimulateError> {
        match expr {
            Expr::Binary(binary) if matches!(binary.op, BinaryOp::And | BinaryOp::Or) => {
                self.bump_steps()?;
                let left = self.eval_assert_condition(&binary.left, comparisons)?;
                if matches!(left, SimValue::Bool(value) if Some(value) == binary.op.short_circuit_value()) {
                    return Ok(left);
                }
                let right = self.eval_assert_condition(&binary.right, comparisons)?;
                self.eval_binary(&binary.op, &left, &right, None)
            }
            Expr::Binary(binary)
                if matches!(binary.op, BinaryOp::Eq | BinaryOp::Ne | BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge) =>
            {
                self.bump_steps()?;
                let left = self.eval_expr(&binary.left)?;
                let right = self.eval_expr(&binary.right)?;
                let operator = crate::fmt::format_binary_op(binary.op);
                let left_source = crate::fmt::format_expression(&binary.left);
                let right_source = crate::fmt::format_expression(&binary.right);
                comparisons.push(format!("{left_source} ({left}) {operator} {right_source} ({right})"));
                self.eval_binary(&binary.op, &left, &right, None)
            }
            Expr::Unary(unary) if unary.op == UnaryOp::Not => {
                self.bump_steps()?;
                let value = self.eval_assert_condition(&unary.expr, comparisons)?;
                self.eval_unary(&unary.op, &value)
            }
            _ => self.eval_expr(expr),
        }
    }

    fn eval_requirement(&mut self, expression: &Expr, failure: Option<&crate::ast::ProtocolFailure>) -> Result<(), SimulateError> {
        let mut comparisons = Vec::new();
        let condition = self.eval_assert_condition(expression, &mut comparisons)?;
        // The only remappable failure is the false result. Evaluation
        // errors above, including failures in called functions, propagate.
        self.check_requirement(condition, "require failed", &comparisons, failure)
    }

    fn check_requirement(
        &mut self,
        condition: SimValue,
        message: &str,
        comparisons: &[String],
        failure: Option<&crate::ast::ProtocolFailure>,
    ) -> Result<(), SimulateError> {
        let message = failure.map_or_else(|| message.to_owned(), |value| value.qualified_name());
        // A condition the simulator cannot decide is reported as such, not
        // as the failure the requirement names.
        self.is_truthy(&condition)?;
        let result = self.check_assertion(condition, message, comparisons);
        if let (Err(_), Some(value)) = (&result, failure) {
            return Err(SimulateError::RuntimeError { code: value.code(), name: value.qualified_name() });
        }
        result
    }

    fn check_assertion(&mut self, condition: SimValue, mut message: String, comparisons: &[String]) -> Result<(), SimulateError> {
        let passed = self.is_truthy(&condition)?;
        if !passed && !comparisons.is_empty() {
            message.push_str(". Evaluated ");
            message.push_str(&comparisons.join(", "));
        }
        self.trace.push(TraceEvent::Assert { condition, message });
        if !passed {
            let error = crate::runtime_errors::CellScriptRuntimeError::AssertionFailed;
            return Err(SimulateError::RuntimeError { code: error.code(), name: error.name().to_string() });
        }
        Ok(())
    }

    /// Whether the VM would act on this value. A value the simulator only
    /// traced has no truth to report; it is not taken as true.
    fn is_truthy(&self, value: &SimValue) -> Result<bool, SimulateError> {
        match value {
            SimValue::Bool(b) => Ok(*b),
            SimValue::Integer(n) => Ok(*n != 0),
            SimValue::I32(n) => Ok(*n != 0),
            SimValue::Unit => Ok(false),
            _ => Err(Self::undecided(value, "a condition")),
        }
    }

    fn bump_steps(&mut self) -> Result<(), SimulateError> {
        if self.steps >= self.max_steps {
            return Err(SimulateError::StepLimitExceeded { max: self.max_steps });
        }
        self.steps += 1;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn failed_require_reports_the_observed_operands() {
        let ast = crate::frontend::parse(
            "module failure; pub action check(witness value: u64) { require value > 9 && value < 20; }",
            crate::CURRENT_EDITION,
        )
        .unwrap();
        let mut simulator = super::SimulateInterpreter::new(&ast, 100);
        assert!(matches!(
            simulator.simulate_action("check", &[super::SimValue::Integer(7)]),
            Err(super::SimulateError::RuntimeError { .. })
        ));
        let (_, trace) = simulator.failure_observation();
        assert!(trace[0].contains("value (7) > 9 (9)"), "{trace:?}");
        assert!(!trace[0].contains("value (7) < 20 (20)"), "{trace:?}");
    }
    use super::*;
    use crate::lexer;
    use crate::parser;

    fn parse_module(source: &str) -> Module {
        let tokens = lexer::lex(source).expect("lex");
        parser::parse(&tokens).expect("parse")
    }

    #[test]
    fn failure_abi_maps_required_variant_without_swallowing_inner_errors() {
        let module = parse_module(
            r#"
module checked;
error Check { Inner = 8, Missing = 7, }
enum Sample { Empty, Present(u64), }
fn sample(n: u64) -> Sample {
    require n != 0 else Check::Inner;
    if n == 1 { return Sample::Empty; }
    return Sample::Present(n);
}
pub action run(witness n: u64) {
    require let Sample::Present(value) = sample(n) else Check::Missing;
    require value == 2;
}
"#,
        );
        for (n, code) in [(0, 8), (1, 7), (2, 0), (3, 5)] {
            let mut interpreter = SimulateInterpreter::new(&module, 1000);
            let result = interpreter.simulate_action("run", &[SimValue::Integer(n)]);
            if code == 0 {
                assert!(result.is_ok(), "{result:?}");
            } else {
                assert!(matches!(result, Err(SimulateError::RuntimeError {code: found, ..}) if found == code), "{result:?}");
            }
        }
    }

    #[test]
    fn failure_abi_maps_false_but_preserves_helper_failure() {
        let module=parse_module("module checked; error Check { Inner = -128, Outer = 7, } private fn allowed(n: u64) -> bool {require n != 0 else Check::Inner; return n < 5;} pub action run(witness n: u64) { require allowed(n) else Check::Outer; }");
        for (n, exit, variant) in [(0, 128, "Inner"), (7, 7, "Outer")] {
            let mut interpreter = SimulateInterpreter::new(&module, 1000);
            let result = interpreter.simulate_action("run", &[SimValue::Integer(n)]);
            assert!(
                matches!(result,Err(SimulateError::RuntimeError{code,ref name}) if code==exit && name==&format!("checked::Check::{variant}")),
                "{result:?}"
            );
        }
    }

    #[test]
    fn separate_requirements_stop_at_the_first_failure() {
        let module = parse_module("module checks; pub action run(witness flag: bool) { require true; require flag; require true; }");
        let mut passing = SimulateInterpreter::new(&module, 1_000);
        let result = passing.simulate_action("run", &[SimValue::Bool(true)]).unwrap();
        assert_eq!(result.trace.iter().filter(|event| matches!(event, TraceEvent::Assert { .. })).count(), 3);

        let mut failing = SimulateInterpreter::new(&module, 1_000);
        assert!(matches!(failing.simulate_action("run", &[SimValue::Bool(false)]), Err(SimulateError::RuntimeError { code: 5, .. })));
        assert_eq!(failing.trace.iter().filter(|event| matches!(event, TraceEvent::Assert { .. })).count(), 2);
    }

    #[test]
    fn fresh_identity_derivation_keeps_the_simulator_boundary() {
        let source = "module fresh_sim; pub resource Note has store,create {id:u64,} pub action mint(witness owner:Address,output next:Note) {fresh next {data {id=7,};lock=exact(owner);}}";
        let module = parse_module(source);
        let mut interpreter = SimulateInterpreter::new(&module, 1000);
        let result = interpreter.simulate_action("mint", &[]).unwrap();
        assert!(result.has_cell_ops);
        assert!(result.trace.iter().any(|event| matches!(event, TraceEvent::Create {ty,..} if ty=="Note")));
        let unique = source.replace("has store,create", "has store,create identity(field(id))");
        let module = parse_module(&unique);
        let mut interpreter = SimulateInterpreter::new(&module, 1000);
        let result = interpreter.simulate_action("mint", &[]).unwrap();
        assert!(result.has_cell_ops);
        assert!(
            !result.trace.iter().any(|event| matches!(event, TraceEvent::Create { .. })),
            "unique simulation retains its opaque operation boundary"
        );
        let imported = source.replace("pub resource Note has store,create {id:u64,}", "use schema::Note;");
        let module = parse_module(&imported);
        let mut interpreter = SimulateInterpreter::new(&module, 1000);
        let error = interpreter.simulate_action("mint", &[]).unwrap_err();
        assert!(error.to_string().contains("resolved Cell declaration"), "{error}");
    }

    #[test]
    fn simulate_pure_arithmetic_action() {
        let source = r#"
module sim_test;

pub action add(witness a: u64, witness b: u64) -> u64 {

        let result = a + b;
        return result;
}
"#;
        let module = parse_module(source);
        let mut interp = SimulateInterpreter::new(&module, 1000);
        let result = interp.simulate_action("add", &[SimValue::Integer(3), SimValue::Integer(5)]).unwrap();
        assert_eq!(result.return_value, SimValue::Integer(8));
        assert!(!result.has_cell_ops);
    }

    #[test]
    fn simulate_cell_operation_traces() {
        let source = r#"
module cell_test;

pub resource Token has store, replace, relock, consume, burn {
    amount: u64,
}

pub action mint(witness amount: u64) -> u64 {

        let token = create Token { amount: amount, };
        consume token;
        return amount;
}
"#;
        let module = parse_module(source);
        let mut interp = SimulateInterpreter::new(&module, 1000);
        let result = interp.simulate_action("mint", &[SimValue::Integer(100)]).unwrap();
        assert!(result.has_cell_ops);
        assert!(result.trace.iter().any(|e| matches!(e, TraceEvent::Create { .. })));
        assert!(result.trace.iter().any(|e| matches!(e, TraceEvent::Consume { .. })));
    }

    #[test]
    fn simulate_runtime_indexed_local_assignment() {
        let source = r#"
module indexed_assignment;
private struct Row has fixed { amount: i32, }
pub action adjust(witness index: u64) -> i32 {
    let mut rhs: i32 = -3;
    let first: i32 = 10;
    let second: i32 = 20;
    let initial = [new Row { amount: first }, new Row { amount: second }];
    let mut rows = initial;
    rows[{ rhs = 1; index }].amount += rhs;
    require initial[0].amount == first;
    return rows[index].amount;
}
"#;
        let module = parse_module(source);
        for (index, expected) in [(0, 7), (1, 17)] {
            let result = SimulateInterpreter::new(&module, 1000).simulate_action("adjust", &[SimValue::Integer(index)]).unwrap();
            assert_eq!(result.return_value, SimValue::I32(expected));
        }
        // A runtime index past the last row fails the bounds check, and an
        // argument beyond the declared `u64` range is not a value the VM has.
        let result = SimulateInterpreter::new(&module, 1000).simulate_action("adjust", &[SimValue::Integer(u128::from(u64::MAX))]);
        assert!(matches!(result, Err(SimulateError::RuntimeError { code: 2, .. })), "{result:?}");
        let result = SimulateInterpreter::new(&module, 1000).simulate_action("adjust", &[SimValue::Integer(u128::MAX)]);
        assert!(matches!(result, Err(SimulateError::RuntimeError { code: 20, .. })), "{result:?}");
    }

    #[test]
    fn simulate_read_ref_traces() {
        let source = r#"
module ref_test;

pub resource Config {
    threshold: u64,
}

pub action check() -> u64 {

        let cfg = read_ref::<Config>();
        cfg.threshold
}
"#;
        let module = parse_module(source);
        let mut interp = SimulateInterpreter::new(&module, 1000);
        let result = interp.simulate_action("check", &[]).unwrap();
        assert!(result.has_cell_ops);
        assert!(result.trace.iter().any(|e| matches!(e, TraceEvent::ReadRef { .. })));
    }

    #[test]
    fn simulate_if_branch() {
        let source = r#"
module branch_test;

pub action classify(witness x: u64) -> u64 {

        let result = 0;
        if x > 10 {
            return 1;
        }
        return 0;
}
"#;
        let module = parse_module(source);
        let mut interp = SimulateInterpreter::new(&module, 1000);
        let result = interp.simulate_action("classify", &[SimValue::Integer(15)]).unwrap();
        assert_eq!(result.return_value, SimValue::Integer(1));
    }

    #[test]
    fn a_traced_value_does_not_decide_a_condition() {
        let source = r#"
module traced_test;

pub resource Config {
    threshold: u64,
}

pub action check() {
    let cfg = read_ref::<Config>();
    require cfg.threshold > 0;
}
"#;
        let module = parse_module(source);
        let error = SimulateInterpreter::new(&module, 1000).simulate_action("check", &[]).unwrap_err();
        assert!(matches!(error, SimulateError::Unsupported { .. }), "{error:?}");
        assert!(error.to_string().contains("cannot decide"), "{error}");
    }

    #[test]
    fn division_by_zero_exits_as_it_does_on_the_vm() {
        let module = parse_module(
            "module divided; fn divisor() -> u64 { return 0; } pub action divide() { let b: u64 = divisor(); require 3 / b == 3; }",
        );
        let error = SimulateInterpreter::new(&module, 1000).simulate_action("divide", &[]).unwrap_err();
        assert!(matches!(error, SimulateError::RuntimeError { code: 20, .. }), "{error:?}");
        let module = parse_module("module divided; pub action divide(witness b: u64) { require 3 % b == 3; }");
        let error = SimulateInterpreter::new(&module, 1000).simulate_action("divide", &[SimValue::Integer(0)]).unwrap_err();
        assert!(matches!(error, SimulateError::RuntimeError { code: 20, .. }), "{error:?}");
    }

    #[test]
    fn arithmetic_wraps_to_the_width_the_operands_state() {
        let source = r#"
module wrapped_test;

fn eight_bits(value: u8) -> u8 {
    return value + 100;
}

pub action overflow(witness a: u64, witness b: u64) {
    require a + b >= a;
}

pub action narrow(witness a: u8) -> u8 {
    let sum: u8 = (a + 100) / 2;
    return eight_bits(a) + sum;
}

pub action wide(witness a: u128) -> u128 {
    return a + a;
}
"#;
        let module = parse_module(source);
        let run = |name: &str, args: &[u128]| {
            let args = args.iter().map(|value| SimValue::Integer(*value)).collect::<Vec<_>>();
            SimulateInterpreter::new(&module, 1000).simulate_action(name, &args)
        };
        // The VM wraps a u64 sum, so the guard fails instead of passing.
        let error = run("overflow", &[u128::from(u64::MAX), 1]).unwrap_err();
        assert!(matches!(error, SimulateError::RuntimeError { code: 5, .. }), "{error:?}");
        assert!(run("overflow", &[1, 2]).is_ok());
        // (200 + 100) wraps to 44 at eight bits before the division, then
        // eight_bits wraps once more.
        assert_eq!(run("narrow", &[200]).unwrap().return_value, SimValue::Integer(44 + 22));
        // A u128 sum neither wraps at 64 bits nor survives an overflow.
        assert_eq!(run("wide", &[u128::from(u64::MAX) + 1]).unwrap().return_value, SimValue::Integer(2 * (u128::from(u64::MAX) + 1)));
        let error = run("wide", &[u128::MAX]).unwrap_err();
        assert!(matches!(error, SimulateError::RuntimeError { code: 20, .. }), "{error:?}");
    }

    #[test]
    fn unsigned_aliases_preserve_width_for_subtraction_addition_and_shifts() {
        for width in [8, 16, 32, 64, 128] {
            let source = format!(
                "module aliases;
                 fn identity(x: u{width}) -> u{width} {{ x }}
                 pub action difference(witness a: u{width}) -> u{width} {{ let b = identity(a); b - 1 }}
                 pub action shifted(witness a: u{width}) -> u{width} {{ let b = a; b << 1 }}
                 pub action check(witness a: u{width}) {{ let b = a; let c = b; require c + 1 > 0; }}"
            );
            let module = parse_module(&source);
            let run = |entry, n| SimulateInterpreter::new(&module, 1000).simulate_action(entry, &[SimValue::Integer(n)]);
            let max = u128::MAX >> (128 - width);
            assert_eq!(run("shifted", 1u128 << (width - 1)).unwrap().return_value, SimValue::Integer(0));
            if width == 128 {
                assert!(matches!(run("difference", 0), Err(SimulateError::RuntimeError { code: 20, .. })));
                assert!(matches!(run("check", max), Err(SimulateError::RuntimeError { code: 20, .. })));
            } else {
                assert_eq!(run("difference", 0).unwrap().return_value, SimValue::Integer(max));
                assert!(matches!(run("check", max), Err(SimulateError::RuntimeError { code: 5, .. })));
            }
        }
    }

    #[test]
    fn a_wide_result_of_undecided_width_is_not_guessed() {
        // Nothing states a width for `a`, so the product could be a u128
        // value or a u64 sum the VM wraps to zero. A shift by 64 bits or more
        // is out of range at every width up to 64.
        let module = parse_module("module undecided_test; pub action product() { let a = 1 << 63; let b = a * 4; require b > 0; }");
        let error = SimulateInterpreter::new(&module, 1000).simulate_action("product", &[]).unwrap_err();
        assert!(matches!(error, SimulateError::Unsupported { .. }), "{error:?}");
        assert!(error.to_string().contains("exceeds 64 bits"), "{error}");

        let module = parse_module("module undecided_test; pub action shifted(witness by: u64) { require (1 << by) > 0; }");
        let error = SimulateInterpreter::new(&module, 1000).simulate_action("shifted", &[SimValue::Integer(64)]).unwrap_err();
        assert!(matches!(error, SimulateError::RuntimeError { code: 65, .. }), "{error:?}");
    }

    #[test]
    fn a_shift_is_checked_against_the_width_of_its_value() {
        let source = r#"
module shifted_test;

fn eight_bits(value: u8, by: u64) -> u8 {
    return value << by;
}

pub action narrow(witness by: u64) {
    require eight_bits(1, by) == 2;
}

pub action wide(witness by: u64) {
    let value: u64 = 1;
    require value << by == 2;
}
"#;
        let module = parse_module(source);
        let run =
            |name: &str, by: u64| SimulateInterpreter::new(&module, 1000).simulate_action(name, &[SimValue::Integer(u128::from(by))]);
        assert!(run("narrow", 1).is_ok() && run("wide", 1).is_ok());
        for (name, by) in [("narrow", 8), ("narrow", 64), ("wide", 64), ("wide", 70)] {
            let error = run(name, by).unwrap_err();
            assert!(matches!(error, SimulateError::RuntimeError { code: 65, .. }), "{name} << {by}: {error:?}");
        }
    }

    fn bounded_token(amount: u128) -> SimValue {
        SimValue::Struct { name: "Token".to_string(), fields: vec![("amount".to_string(), SimValue::Integer(amount))] }
    }

    #[test]
    fn simulate_bounded_consume_each_observes_cardinality_and_every_predicate() {
        let source = r#"
module bounded_sim;

pub resource Token has store, consume { amount: u64, }

pub action verify(input inputs: BoundedCellSet<Token, 2>, witness minimum: u64) -> u64 {

        let mut total: u64 = 0;
        consume_each token in inputs {
            require token.amount >= minimum;
            total += token.amount;
        }
        require total <= 4;
        return 0;
}
"#;
        let module = parse_module(source);
        for values in [vec![], vec![bounded_token(1)], vec![bounded_token(1), bounded_token(2)]] {
            let expected_count = values.len();
            let mut interp = SimulateInterpreter::new(&module, 1000);
            let result = interp
                .simulate_action("verify", &[SimValue::Array(values), SimValue::Integer(1)])
                .expect("0..=N valid elements must simulate");
            assert_eq!(result.return_value, SimValue::Integer(0));
            assert_eq!(
                result.trace.iter().filter(|event| matches!(event, TraceEvent::Consume { .. })).count(),
                expected_count,
                "every selected element must be consumed exactly once"
            );
        }
    }

    #[test]
    fn simulate_bounded_consume_each_fails_closed_above_the_declared_bound() {
        let source = r#"
module bounded_sim;

pub resource Token has store, consume { amount: u64, }

pub action verify(input inputs: BoundedCellSet<Token, 2>) -> u64 {

        consume_each token in inputs { require token.amount > 0; }
        return 0;
}
"#;
        let module = parse_module(source);
        let mut interp = SimulateInterpreter::new(&module, 1000);
        let error = interp
            .simulate_action("verify", &[SimValue::Array(vec![bounded_token(1), bounded_token(2), bounded_token(3)])])
            .expect_err("N+1 elements must fail closed");
        assert!(matches!(error, SimulateError::RuntimeError { code: 21, .. }));
    }

    #[test]
    fn simulate_bounded_consume_each_rejects_predicate_failure_at_every_position() {
        let source = r#"
module bounded_sim;

pub resource Token has store, consume { amount: u64, }

pub action verify(input inputs: BoundedCellSet<Token, 3>) -> u64 {

        consume_each token in inputs { require token.amount > 0; }
        return 0;
}
"#;
        let module = parse_module(source);
        for amounts in [[0, 1, 1], [1, 0, 1], [1, 1, 0]] {
            let mut interp = SimulateInterpreter::new(&module, 1000);
            let values = amounts.into_iter().map(bounded_token).collect();
            let error = interp
                .simulate_action("verify", &[SimValue::Array(values)])
                .expect_err("a false predicate must reject the full collection");
            assert!(matches!(error, SimulateError::RuntimeError { code: 5, .. }));
        }
    }

    #[test]
    fn simulate_bounded_create_each_observes_cardinality_and_every_predicate() {
        let source = r#"
module bounded_create_sim;

pub struct Plan { amount: u64, }
pub resource Token has store, consume { amount: u64, }

pub action mint(witness plans: BoundedList<Plan, 2>, witness minimum: u64) -> u64 {

        create_each plan in plans {
            require plan.amount >= minimum;
            create Token { amount: plan.amount, }
        }
        return 0;
}
"#;
        let module = parse_module(source);
        for values in [vec![], vec![bounded_token(1)], vec![bounded_token(1), bounded_token(2)]] {
            let expected_count = values.len();
            let mut interp = SimulateInterpreter::new(&module, 1000);
            let result = interp
                .simulate_action("mint", &[SimValue::Array(values), SimValue::Integer(1)])
                .expect("0..=N valid plans must simulate");
            assert_eq!(result.return_value, SimValue::Integer(0));
            assert_eq!(
                result.trace.iter().filter(|event| matches!(event, TraceEvent::Create { .. })).count(),
                expected_count,
                "every plan must create exactly one output"
            );
        }
    }

    #[test]
    fn simulate_bounded_create_each_fails_closed_above_the_declared_bound() {
        let source = r#"
module bounded_create_sim;

pub struct Plan { amount: u64, }
pub resource Token has store, consume { amount: u64, }

pub action mint(witness plans: BoundedList<Plan, 2>) -> u64 {

        create_each plan in plans { create Token { amount: plan.amount, } }
        return 0;
}
"#;
        let module = parse_module(source);
        let mut interp = SimulateInterpreter::new(&module, 1000);
        let error = interp
            .simulate_action("mint", &[SimValue::Array(vec![bounded_token(1), bounded_token(2), bounded_token(3)])])
            .expect_err("N+1 plans must fail closed");
        assert!(matches!(error, SimulateError::RuntimeError { code: 21, .. }));
    }

    #[test]
    fn simulate_bounded_create_each_rejects_predicate_failure_at_every_position() {
        let source = r#"
module bounded_create_sim;

pub struct Plan { amount: u64, }
pub resource Token has store, consume { amount: u64, }

pub action mint(witness plans: BoundedList<Plan, 3>) -> u64 {

        create_each plan in plans {
            require plan.amount > 0;
            create Token { amount: plan.amount, }
        }
        return 0;
}
"#;
        let module = parse_module(source);
        for amounts in [[0, 1, 1], [1, 0, 1], [1, 1, 0]] {
            let mut interp = SimulateInterpreter::new(&module, 1000);
            let values = amounts.into_iter().map(bounded_token).collect();
            let error =
                interp.simulate_action("mint", &[SimValue::Array(values)]).expect_err("a false predicate must reject the full plan");
            assert!(matches!(error, SimulateError::RuntimeError { code: 5, .. }));
        }
    }

    #[test]
    fn simulate_expression_statements_discard_values_before_later_checks() {
        let source = r#"
module discarded_values;
pub fn value() -> u64 { return 7; }
pub action run() -> u64 {

        value();
        require false;
        return 0;
}
"#;
        let module = parse_module(source);
        let mut interpreter = SimulateInterpreter::new(&module, 1000);
        assert!(matches!(interpreter.simulate_action("run", &[]), Err(SimulateError::RuntimeError { code: 5, .. })));
    }

    #[test]
    fn simulate_tail_values_follow_callable_branch_and_block_positions() {
        let source = r#"
module tail_values;
pub fn value() -> u64 { 7 }
pub fn choose(flag: bool) -> u64 {
    value();
    if flag { 11 } else { { value(); 22 } }
}
pub action run(witness flag: bool) -> u64 {

        if flag { value() } else { value() }
        choose(flag)
}
"#;
        let module = parse_module(source);
        for (flag, expected) in [(true, 11), (false, 22)] {
            let mut interpreter = SimulateInterpreter::new(&module, 1000);
            let result = interpreter.simulate_action("run", &[SimValue::Bool(flag)]).unwrap();
            assert_eq!(result.return_value, SimValue::Integer(expected));
        }
    }

    #[test]
    fn simulate_explicit_return_inside_a_statement_block_still_exits_the_callable() {
        let source = r#"
module block_return;
pub fn value(flag: bool) -> u64 {
    if flag { { return 7; } }
    return 9;
}
pub action run(witness flag: bool) -> u64 {  value(flag) }
"#;
        let module = parse_module(source);
        for (flag, expected) in [(true, 7), (false, 9)] {
            let mut interpreter = SimulateInterpreter::new(&module, 1000);
            assert_eq!(interpreter.simulate_action("run", &[SimValue::Bool(flag)]).unwrap().return_value, SimValue::Integer(expected));
        }
    }

    #[test]
    fn simulate_for_visits_every_item_and_discards_body_values() {
        let source = r#"
module complete_for;
pub action run(witness values: [u64; 11]) -> u64 {

        for value in values {
            require value == 1;
            value
        }
        return 0;
}
"#;
        let module = parse_module(source);
        let mut interpreter = SimulateInterpreter::new(&module, 1000);
        let valid = vec![SimValue::Integer(1); 11];
        assert_eq!(interpreter.simulate_action("run", &[SimValue::Array(valid.clone())]).unwrap().return_value, SimValue::Integer(0));

        let mut invalid = valid;
        invalid[10] = SimValue::Integer(0);
        let mut interpreter = SimulateInterpreter::new(&module, 1000);
        assert!(matches!(
            interpreter.simulate_action("run", &[SimValue::Array(invalid)]),
            Err(SimulateError::RuntimeError { code: 5, .. })
        ));
    }

    #[test]
    fn simulate_while_reaches_checks_after_one_hundred_iterations() {
        let source = r#"
module complete_while;
pub action run() -> u64 {

        let mut index = 0;
        while index < 101 {
            index += 1;
            if index == 101 { require false; }
        }
        return 0;
}
"#;
        let module = parse_module(source);
        let mut interpreter = SimulateInterpreter::new(&module, 10_000);
        assert!(matches!(interpreter.simulate_action("run", &[]), Err(SimulateError::RuntimeError { code: 5, .. })));
    }

    #[test]
    fn simulate_empty_loop_iterations_consume_the_explicit_step_budget() {
        for source in [
            "module while_limit;\npub action run() -> u64 {  while true {} return 0; }",
            "module for_limit;\npub action run(witness values: [u64; 11]) -> u64 {  for value in values {} return 0; }",
        ] {
            let module = parse_module(source);
            let mut interpreter = SimulateInterpreter::new(&module, 8);
            assert!(matches!(
                interpreter.simulate_action("run", &[SimValue::Array(vec![SimValue::Integer(1); 11])]),
                Err(SimulateError::StepLimitExceeded { max: 8 })
            ));
        }
    }

    #[test]
    fn simulate_record_fields_do_not_swallow_runtime_or_budget_failures() {
        for value in ["new State { value: { require false; 7 } }", "create Token { value: { require false; 7 } }"] {
            let source = format!(
                "module field_failure;\npub struct State {{ value: u64, }}\npub resource Token has store, create {{ value: u64, }}\npub action run() {{  let result = {value}; }}"
            );
            let module = parse_module(&source);
            let mut interpreter = SimulateInterpreter::new(&module, 1000);
            assert!(matches!(interpreter.simulate_action("run", &[]), Err(SimulateError::RuntimeError { code: 5, .. })));
            let mut interpreter = SimulateInterpreter::new(&module, 2);
            assert!(matches!(interpreter.simulate_action("run", &[]), Err(SimulateError::StepLimitExceeded { max: 2 })));
        }
    }

    #[test]
    fn simulate_step_limit() {
        let source = r#"
module limit_test;

pub action infinite() -> u64 {

        let x = 0;
        return x;
}
"#;
        let module = parse_module(source);
        let mut interp = SimulateInterpreter::new(&module, 2);
        let result = interp.simulate_action("infinite", &[]);
        assert!(matches!(result, Err(SimulateError::StepLimitExceeded { max: 2 })));
    }

    #[test]
    fn narrow_elements_keep_their_width_through_unannotated_bindings() {
        // An index, a tuple field, a block, a loop variable and a destructuring
        // binding all hand the element's width to the local they create.
        let program = |check: &str| {
            format!(
                "module narrow; pub action run() -> u64 {{
                    let arr = [200 as u8, 100 as u8, 7 as u8];
                    let a = arr[0];
                    let b = arr[1];
                    let sum = a + b;
                    require sum == {check};
                    let pair = (200 as u8, 100 as u8);
                    let (x, y) = pair;
                    require x + y == 44;
                    let z = {{ arr[2] }};
                    require z + 100 == 107;
                    let mut total: u8 = 0;
                    for item in arr {{ total = total + item; }}
                    require total == 51;
                    return 7;
                }}"
            )
        };
        let module = parse_module(&program("44"));
        assert_eq!(SimulateInterpreter::new(&module, 10_000).simulate_action("run", &[]).unwrap().return_value, SimValue::Integer(7));
        // The sum wraps to 8 bits on chain; it is not 300.
        let module = parse_module(&program("300"));
        let result = SimulateInterpreter::new(&module, 10_000).simulate_action("run", &[]);
        assert!(matches!(result, Err(SimulateError::RuntimeError { code: 5, .. })), "{result:?}");
    }

    #[test]
    fn narrow_shifts_reject_the_amounts_the_chain_rejects() {
        for (shift, rejected) in [(7, false), (8, true)] {
            let module = parse_module(&format!(
                "module shifts; pub action run() -> u64 {{
                    let arr = [1 as u8, 2 as u8];
                    let a = arr[0];
                    let moved = a << {shift};
                    let direct = arr[0] << {shift};
                    require moved == direct;
                    return 7;
                }}"
            ));
            let result = SimulateInterpreter::new(&module, 10_000).simulate_action("run", &[]);
            if rejected {
                assert!(matches!(result, Err(SimulateError::RuntimeError { code: 65, .. })), "shift by {shift}: {result:?}");
            } else {
                assert!(result.is_ok(), "shift by {shift}: {result:?}");
            }
        }
    }

    #[test]
    fn what_the_simulator_does_not_evaluate_does_not_pass() {
        let unsupported = |source: &str, name: &str, args: &[SimValue]| {
            let result = SimulateInterpreter::new(&parse_module(source), 1_000).simulate_action(name, args);
            match result {
                Err(SimulateError::Unsupported { description }) => description,
                other => panic!("{other:?}"),
            }
        };
        // A runtime verifier in statement position, a method call, and a
        // helper pattern: none is evaluated, so none reports success.
        let description = unsupported(
            "module closed; pub action run(witness h: Byte32, witness m: Byte32, witness p: Byte32, witness s: Byte32) {
                 verifier::btc::bip340::require_signature(h, m, p, s);
             }",
            "run",
            &[SimValue::Integer(1), SimValue::Integer(2), SimValue::Integer(3), SimValue::Integer(4)],
        );
        assert!(description.contains("require_signature is not evaluated"), "{description}");
        let description = unsupported(
            "module closed; pub action run() -> u64 { let mut v: Vec<u64> = Vec::new(); v.push(1); return 7; }",
            "run",
            &[],
        );
        assert!(description.contains("indirect or method call"), "{description}");
        let description = unsupported(
            "module closed; pub resource Token has store, consume { amount: u64, }
             pub action transfer(input token: Token, output next: Token) {
                 replace token -> next { data { amount = same, }; lock = same; capacity = same; type_script = same; }
             }",
            "transfer",
            &[],
        );
        assert!(description.contains("replace token -> next is not evaluated"), "{description}");
        // A quantity burn has no on-chain implementation: the VM exits.
        let module = parse_module(
            "module closed; pub resource Token has store, consume, burn { amount: u64, }
             pub action burn(input token: Token) { burn_amount(token, field = amount); }",
        );
        let result = SimulateInterpreter::new(&module, 1_000).simulate_action("burn", &[]);
        assert!(matches!(result, Err(SimulateError::RuntimeError { code: 89, .. })), "{result:?}");
    }

    #[test]
    fn preserve_and_conserved_compare_concrete_amounts() {
        let coin = |amount: u128| SimValue::Struct { name: "Coin".into(), fields: vec![("amount".into(), SimValue::Integer(amount))] };
        let program = |body: &str| {
            format!(
                "module accounting; pub resource Coin has store, consume {{ amount: u64, }}
                 pub action keep(input before: Coin, output after: Coin) {{ {body} }}"
            )
        };
        for body in ["preserve after from before { amount }", "std::accounting::conserved(after, before)"] {
            let module = parse_module(&program(body));
            let equal = SimulateInterpreter::new(&module, 1_000).simulate_action("keep", &[coin(5), coin(5)]);
            assert!(equal.is_ok(), "{body}: {equal:?}");
            // A changed amount fails the check instead of passing it.
            let module = parse_module(&program(body));
            let result = SimulateInterpreter::new(&module, 1_000).simulate_action("keep", &[coin(5), coin(6)]);
            assert!(matches!(result, Err(SimulateError::RuntimeError { code: 5, .. })), "{body}: {result:?}");
            // A cell the simulator only traced decides nothing.
            let module = parse_module(&program(body));
            let result = SimulateInterpreter::new(&module, 1_000).simulate_action("keep", &[]);
            assert!(matches!(result, Err(SimulateError::Unsupported { .. })), "{body}: {result:?}");
        }
        // Other standard-library helpers are not evaluated.
        let module = parse_module(&program("std::cell::same_lock(after, before)"));
        let result = SimulateInterpreter::new(&module, 1_000).simulate_action("keep", &[coin(5), coin(5)]);
        assert!(
            matches!(result, Err(SimulateError::Unsupported { ref description }) if description.contains("std::cell::same_lock is not evaluated")),
            "{result:?}"
        );
    }
}
