//! Lower single-use chains of the same wide helper through one loop body.

use std::collections::{HashMap, HashSet};

use crate::ast::{BinaryExpr, BinaryOp, BindingPattern, CallExpr, Expr, IndexExpr, LetStmt, Stmt};
use crate::optimize::collect_used_names_from_stmt;

use super::condition_fusion::targets;
use super::type_visit::visit_instruction_variables;
use super::{BlockId, IrBlock, IrConst, IrGenerator, IrInstruction, IrOperand, IrTerminator, IrType, IrVar};

// With fewer calls the loop setup can cost more than the saved instructions.
const MIN_REPEATED_CALLS: usize = 3;

pub(super) struct RepeatedCalls<'a> {
    pub(super) count: usize,
    call: &'a CallExpr,
    carried: usize,
    initial: IrOperand,
    indexed: Vec<Option<IndexedArgument<'a>>>,
    progression: Option<(usize, usize)>,
    last: &'a LetStmt,
    destination: &'a str,
}

struct IndexedArgument<'a> {
    expression: &'a IndexExpr,
    array: &'a str,
    first: usize,
    stride: usize,
    length: usize,
}

impl IndexedArgument<'_> {
    fn at(&self, position: usize) -> Option<usize> {
        self.first.checked_add(position.checked_mul(self.stride)?)
    }

    fn matches(&self, argument: &Expr, position: usize) -> bool {
        let Expr::Index(index) = argument else { return false };
        let Some(value) = self.at(position) else { return false };
        value < self.length && constant_array_index(index) == Some((self.array, value))
    }
}

struct Step<'a> {
    binding: &'a LetStmt,
    name: &'a str,
    target: &'a str,
    call: &'a CallExpr,
}

impl<'a> Step<'a> {
    fn from_stmt(stmt: &'a Stmt) -> Option<Self> {
        let Stmt::Let(binding) = stmt else { return None };
        let (BindingPattern::Name(name), Expr::Call(call)) = (&binding.pattern, &binding.value) else { return None };
        let Expr::Identifier(target) = call.func.as_ref() else { return None };
        (!binding.is_mut).then_some(Self { binding, name, target, call })
    }
}

impl IrGenerator<'_> {
    pub(super) fn repeated_scalar_calls<'a>(
        &self,
        stmts: &'a [Stmt],
        index: usize,
        vars: &HashMap<String, IrVar>,
        last_uses: &mut Option<HashMap<String, usize>>,
    ) -> Option<RepeatedCalls<'a>> {
        let remaining = stmts.get(index..)?;
        let [first, second, _, ..] = remaining else { return None };
        let first = Step::from_stmt(first)?;
        let second = Step::from_stmt(second)?;
        if first.target != second.target {
            return None;
        }
        let target = self.lower_call_target_name(first.target);
        let signature = self.active_inline_helpers()?.repeated_wide_parameters(&target)?;
        if self.borrow_regions.iter().any(|region| region.end_block.is_none())
            || first.call.args.len() != signature.len()
            || vars.contains_key(first.name)
            || first.binding.ty.as_ref().is_some_and(|ty| self.convert_type(ty) != IrType::U128)
        {
            return None;
        }
        let carried = second.call.args.iter().position(|arg| matches!(arg, Expr::Identifier(name) if name == first.name))?;
        if signature.get(carried)? != &IrType::U128 {
            return None;
        }
        let mut indexed = Vec::with_capacity(signature.len());
        let mut progression = None;
        for (parameter, (arg, ty)) in first.call.args.iter().zip(signature).enumerate() {
            let projection = match arg {
                Expr::Identifier(name) if vars.get(name).is_some_and(|var| &var.ty == ty) => None,
                Expr::Bool(_) | Expr::Integer(_) => None,
                Expr::Index(expression) if *ty == IrType::U128 && parameter != carried => {
                    let (array, first) = constant_array_index(expression)?;
                    let Expr::Index(next) = second.call.args.get(parameter)? else { return None };
                    let (next_array, next_index) = constant_array_index(next)?;
                    let stride = next_index.checked_sub(first)?;
                    let var = vars.get(array)?;
                    let IrType::Array(_, length) = var.ty else { return None };
                    if !self.witness_wide_array_ids.contains(&var.id) || first >= length || next_array != array {
                        return None;
                    }
                    // Equal strides keep a constant offset from the first cursor.
                    if stride > 0 {
                        let (_, cursor_stride) = progression.get_or_insert((first, stride));
                        if *cursor_stride != stride {
                            return None;
                        }
                    }
                    Some(IndexedArgument { expression, array, first, stride, length })
                }
                _ => return None,
            };
            indexed.push(projection);
        }
        let initial = match &first.call.args[carried] {
            Expr::Identifier(name) => IrOperand::Var(vars.get(name)?.clone()),
            Expr::Integer(value) => IrOperand::Const(IrConst::U128(*value)),
            _ => return None,
        };
        let last_uses = last_uses.get_or_insert_with(|| last_source_uses(stmts));
        let mut last = first;
        let mut names = HashSet::from([last.name]);
        let call = last.call;
        let mut count = 1;
        for (position, stmt) in remaining.iter().enumerate().skip(1) {
            let Some(step) = Step::from_stmt(stmt) else { break };
            if step.target != last.target
                || step.call.type_args != call.type_args
                || step.call.args.len() != call.args.len()
                || vars.contains_key(step.name)
                || !names.insert(step.name)
                || step.binding.ty.as_ref().is_some_and(|ty| self.convert_type(ty) != IrType::U128)
                || last_uses.get(last.name) != Some(&(index + position))
                || !matches!(&step.call.args[carried], Expr::Identifier(name) if name == last.name)
                || call.args.iter().zip(&step.call.args).enumerate().any(|(parameter, (left, right))| {
                    if parameter == carried {
                        return false;
                    }
                    if let Some(index) = &indexed[parameter] {
                        !index.matches(right, position)
                    } else {
                        !same_scalar_argument(left, right)
                    }
                })
            {
                break;
            }
            last = step;
            count += 1;
        }
        // The cursor also advances after the final successful call.
        (count >= MIN_REPEATED_CALLS && indexed.iter().flatten().all(|index| index.at(count).is_some())).then_some(RepeatedCalls {
            count,
            call,
            carried,
            initial,
            indexed,
            progression,
            last: last.binding,
            destination: last.name,
        })
    }

    pub(super) fn lower_repeated_scalar_calls(
        &mut self,
        chain: RepeatedCalls<'_>,
        current: BlockId,
        blocks: &mut Vec<IrBlock>,
        vars: &mut HashMap<String, IrVar>,
    ) -> Option<BlockId> {
        let accumulated = self.materialize_owned_operand(chain.destination, chain.initial, self.block_mut(blocks, current));
        // A changing indexed run already has a cursor. Advance it after each
        // successful invocation and use its exclusive end to stop the loop.
        let (cursor_name, start, step, increment, comparison, end) = match chain.progression {
            Some((first, stride)) => {
                // Use the last accessed index plus one so the same bound
                // also proves every load is inside the witness array.
                let end = first + (chain.count - 1) * stride + 1;
                ("argument_index", first, BinaryOp::Add, stride, BinaryOp::Lt, end)
            }
            None => ("remaining_calls", chain.count, BinaryOp::Sub, 1, BinaryOp::Ne, 0),
        };
        let mut body_vars = vars.clone();
        let mut call = chain.call.clone();
        call.args[chain.carried] = Expr::Identifier(chain.destination.to_owned());
        let cursor = self.new_var(cursor_name, IrType::U64);
        let mut current = current;
        let cursor_key = "\0argument_index";
        if chain.progression.is_some() {
            body_vars.insert(cursor_key.to_owned(), cursor.clone());
        }
        for (parameter, indexed) in chain.indexed.into_iter().enumerate() {
            let Some(indexed) = indexed else { continue };
            let argument = if indexed.stride == 0 {
                // This operand is an in-bounds constant projection of an
                // immutable witness array already decoded at entry.
                let lowered = self.lower_index_expr(indexed.expression, current, blocks, vars);
                current = lowered.current?;
                let IrOperand::Var(value) = lowered.operand else {
                    unreachable!("witness array index must lower to a local");
                };
                let key = format!("\0fixed_argument_{parameter}");
                body_vars.insert(key.clone(), value);
                Expr::Identifier(key)
            } else {
                let mut expression = indexed.expression.clone();
                let index = Expr::Identifier(cursor_key.to_owned());
                let offset = indexed.first.abs_diff(start);
                // Each original index was checked against its array length.
                // These offsets therefore stay in range throughout the loop.
                expression.index = Box::new(if offset == 0 {
                    index
                } else {
                    Expr::Binary(BinaryExpr {
                        op: if indexed.first > start { BinaryOp::Add } else { BinaryOp::Sub },
                        left: Box::new(index),
                        right: Box::new(Expr::Integer(offset as u128)),
                        span: expression.span,
                    })
                });
                Expr::Index(expression)
            };
            call.args[parameter] = argument;
        }
        let repeat = self.push_block(blocks);
        let entry = self.block_mut(blocks, current);
        entry.instructions.push(IrInstruction::LoadConst { dest: cursor.clone(), value: IrConst::U64(start as u64) });
        entry.terminator = IrTerminator::Jump(repeat);

        self.mutable_local_ids.insert(accumulated.id);
        // This temporary is visible only in the generated loop. Its storage
        // has the source name of the final immutable result.
        body_vars.insert(chain.destination.to_owned(), accumulated.clone());
        let first_result = self.var_counter;
        let lowered = self.lower_expr(&Expr::Call(call), repeat, blocks, &mut body_vars);
        self.mutable_local_ids.remove(&accumulated.id);
        let active = lowered.current?;
        let wrote_accumulator = matches!(&lowered.operand, IrOperand::Var(result) if result.id >= first_result
            && write_result_in_place(&mut blocks[repeat.0..], active, result, &accumulated));
        let next = self.push_block(blocks);
        let more = self.new_var("more_calls", IrType::Bool);
        let completion = self.block_mut(blocks, active);
        if !wrote_accumulator {
            completion.instructions.push(IrInstruction::Move { dest: accumulated.clone(), src: lowered.operand });
        }
        completion.instructions.extend([
            IrInstruction::Binary {
                dest: cursor.clone(),
                op: step,
                left: IrOperand::Var(cursor.clone()),
                right: IrOperand::Const(IrConst::U64(increment as u64)),
            },
            IrInstruction::Binary {
                dest: more.clone(),
                op: comparison,
                left: IrOperand::Var(cursor),
                right: IrOperand::Const(IrConst::U64(end as u64)),
            },
        ]);
        // The nonempty chain makes the first iteration unconditional.
        completion.terminator = IrTerminator::Branch { cond: IrOperand::Var(more), then_block: repeat, else_block: next };
        vars.insert(chain.destination.to_owned(), accumulated);
        self.record_source_pattern(&chain.last.pattern, chain.last.span, vars);
        Some(next)
    }
}

fn constant_array_index(index: &IndexExpr) -> Option<(&str, usize)> {
    let (Expr::Identifier(name), Expr::Integer(value)) = (index.expr.as_ref(), index.index.as_ref()) else { return None };
    Some((name, usize::try_from(*value).ok()?))
}

// Return edges can write the accumulator once the callee has finished using
// its incoming value. Any other access to the fresh result requires its slot.
fn write_result_in_place(blocks: &mut [IrBlock], finish: BlockId, result: &IrVar, accumulator: &IrVar) -> bool {
    let Some(continuation) = blocks.iter().find(|block| block.id == finish) else { return false };
    let merged = continuation.instructions.is_empty();
    let mut writes = Vec::new();
    for (index, block) in blocks.iter().enumerate() {
        if matches!(
            &block.terminator,
            IrTerminator::Branch { cond: IrOperand::Var(var), .. } | IrTerminator::Return(Some(IrOperand::Var(var)))
                if var.id == result.id
        ) {
            return false;
        }
        let must_copy = if merged {
            if targets(&block.terminator).contains(&Some(finish)) && !matches!(&block.terminator, IrTerminator::Jump(_)) {
                return false;
            }
            matches!(&block.terminator, IrTerminator::Jump(target) if *target == finish)
        } else {
            block.id == finish
        };
        let instructions = if must_copy {
            let Some((IrInstruction::Move { dest, src }, prefix)) = block.instructions.split_last() else { return false };
            if dest.id != result.id || matches!(src, IrOperand::Var(var) if var.id == result.id) {
                return false;
            }
            writes.push(index);
            prefix
        } else {
            &block.instructions
        };
        for instruction in instructions {
            if visit_instruction_variables(instruction, |var| if var.id == result.id { Err(()) } else { Ok(()) }).is_err() {
                return false;
            }
        }
    }
    for &index in &writes {
        let Some(IrInstruction::Move { dest, .. }) = blocks[index].instructions.last_mut() else {
            unreachable!("validated replay result copy");
        };
        *dest = accumulator.clone();
    }
    !writes.is_empty()
}

fn last_source_uses(stmts: &[Stmt]) -> HashMap<String, usize> {
    let mut last = HashMap::new();
    let mut names = HashSet::new();
    for (index, stmt) in stmts.iter().enumerate() {
        collect_used_names_from_stmt(stmt, &mut names);
        last.extend(names.drain().map(|name| (name, index)));
    }
    last
}

fn same_scalar_argument(left: &Expr, right: &Expr) -> bool {
    match (left, right) {
        (Expr::Identifier(left), Expr::Identifier(right)) => left == right,
        (Expr::Bool(left), Expr::Bool(right)) => left == right,
        (Expr::Integer(left), Expr::Integer(right)) => left == right,
        _ => false,
    }
}
