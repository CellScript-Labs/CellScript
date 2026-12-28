//! Automatic local Pareto selection for typed scalar operations. The site
//! starts with the already evaluated left operand and ends before the same
//! result store. No alternative can load, spill, call, branch or issue a syscall.
//! All choices have identical frame, ABI, memory and failure obligations.
use super::*;

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
struct Cost {
    instruction_cycles: u32,
    text_bytes: u32,
    scratch_registers: u32,
    branches: u32,
}

impl Cost {
    fn linear(words: u32, scratch_registers: u32) -> Self {
        Self { instruction_cycles: words, text_bytes: words * 4, scratch_registers, branches: 0 }
    }

    // The assembler supplies the actual literal width. Count only one cycle
    // for loading it in the baseline to allow VM macro-op fusion. Division
    // uses a taken BNEZ and a skipped failure jump. Exclude the shared cold
    // handler and any long-branch expansion to get safe lower bounds.
    fn baseline(op: BinaryOp, n: u64) -> Result<Self> {
        let words = (assembler::li_sequence_size(i128::from(n))? / 4) as u32;
        let guarded = matches!(op, BinaryOp::Div | BinaryOp::Mod);
        let operation = match op {
            BinaryOp::Mul => 5,
            BinaryOp::Div | BinaryOp::Mod => 32,
            _ => 1,
        };
        Ok(Self {
            instruction_cycles: 1 + operation + 3 * u32::from(guarded),
            text_bytes: 4 * (words + 1 + 2 * u32::from(guarded)),
            scratch_registers: 1,
            branches: u32::from(guarded),
        })
    }

    fn coordinates(self) -> [u32; 4] {
        [self.instruction_cycles, self.text_bytes, self.scratch_registers, self.branches]
    }
    fn dominates(self, other: Self) -> bool {
        self != other && self.coordinates().into_iter().zip(other.coordinates()).all(|(a, b)| a <= b)
    }
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "kebab-case")]
enum Plan {
    ShiftLeft { bits: u32 },
    ShiftRight { bits: u32 },
    ShiftCombine { bits: u32, subtract: bool, post_shift: u32 },
    LowBits { bits: u32 },
    AndImmediate { value: i64 },
    XorImmediate { value: i64 },
}

impl Plan {
    // Check the exact algebraic preconditions in release builds, independently
    // of enumeration. MUL computes the low 64 bits, so factoring commutes
    // with wrapping. A literal divisor must be proven nonzero.
    fn legal(self, op: BinaryOp, n: u64) -> bool {
        match self {
            Self::ShiftLeft { bits } => op == BinaryOp::Mul && 1u64.checked_shl(bits) == Some(n),
            Self::ShiftRight { bits } => op == BinaryOp::Div && 1u64.checked_shl(bits) == Some(n),
            Self::ShiftCombine { bits, subtract, post_shift } => {
                if op != BinaryOp::Mul || !(1..64).contains(&bits) || post_shift >= 64 {
                    return false;
                }
                let factor = if subtract { (1u128 << bits) - 1 } else { (1u128 << bits) + 1 };
                factor << post_shift == u128::from(n)
            }
            Self::LowBits { bits } => op == BinaryOp::Mod && (1..64).contains(&bits) && n == 1u64 << bits,
            Self::AndImmediate { value } => {
                (-2048..=2047).contains(&value)
                    && ((op == BinaryOp::BitAnd && value as u64 == n)
                        || (op == BinaryOp::Mod && n.is_power_of_two() && value as u64 == n - 1))
            }
            Self::XorImmediate { value } => op == BinaryOp::BitXor && (-2048..=2047).contains(&value) && value as u64 == n,
        }
    }
    fn cost(self) -> Cost {
        match self {
            Self::ShiftCombine { post_shift, .. } => Cost::linear(2 + u32::from(post_shift != 0), 1),
            Self::LowBits { .. } => Cost::linear(2, 0),
            _ => Cost::linear(1, 0),
        }
    }
    fn emit(self, g: &mut CodeGenerator) {
        // t0 owns the evaluated operand, then the result. The baseline
        // clobbers t1 with the literal. No other temporary is available.
        match self {
            Self::ShiftLeft { bits } => g.emit(format!("slli t0, t0, {bits}")),
            Self::ShiftRight { bits } => g.emit(format!("srli t0, t0, {bits}")),
            Self::ShiftCombine { bits, subtract, post_shift } => {
                g.emit(format!("slli t1, t0, {bits}"));
                g.emit(if subtract { "sub t0, t1, t0" } else { "add t0, t1, t0" });
                if post_shift != 0 {
                    g.emit(format!("slli t0, t0, {post_shift}"));
                }
            }
            Self::LowBits { bits } => {
                g.emit(format!("slli t0, t0, {}", 64 - bits));
                g.emit(format!("srli t0, t0, {}", 64 - bits));
            }
            Self::AndImmediate { value } => g.emit(format!("andi t0, t0, {value}")),
            Self::XorImmediate { value } => g.emit(format!("xori t0, t0, {value}")),
        }
    }
}

fn alternatives(op: BinaryOp, n: u64) -> [Option<Plan>; 2] {
    let bits = n.trailing_zeros();
    let mut plans = [None, None];
    match op {
        BinaryOp::Mul if n.is_power_of_two() => plans[0] = Some(Plan::ShiftLeft { bits }),
        BinaryOp::Mul if n != 0 => {
            let odd = n >> bits;
            for (slot, subtract) in plans.iter_mut().zip([false, true]) {
                let power = if subtract { odd.checked_add(1) } else { odd.checked_sub(1) };
                if let Some(power) = power.filter(|x| x.is_power_of_two()) {
                    *slot = Some(Plan::ShiftCombine { bits: power.trailing_zeros(), subtract, post_shift: bits });
                }
            }
        }
        BinaryOp::Div if n.is_power_of_two() => plans[0] = Some(Plan::ShiftRight { bits }),
        BinaryOp::Mod if n.is_power_of_two() => {
            if bits > 0 {
                plans[0] = Some(Plan::LowBits { bits });
            }
            if n <= 2048 {
                plans[1] = Some(Plan::AndImmediate { value: (n - 1) as i64 });
            }
        }
        BinaryOp::BitAnd if (-2048..=2047).contains(&(n as i64)) => plans[0] = Some(Plan::AndImmediate { value: n as i64 }),
        BinaryOp::BitXor if (-2048..=2047).contains(&(n as i64)) => plans[0] = Some(Plan::XorImmediate { value: n as i64 }),
        _ => {}
    }
    plans
}

#[derive(Clone, Debug, Serialize)]
struct Trial {
    plan: Plan,
    cost: Cost,
    delta: [i64; 4],
    reason: &'static str,
}

#[derive(Clone, Debug, Serialize)]
struct Decision {
    owner: String,
    destination: usize,
    operator: &'static str,
    literal: u64,
    baseline: Cost,
    selected: Option<Plan>,
    candidates: Vec<Trial>,
}

#[derive(Default, Clone, Debug, Serialize)]
pub(crate) struct Decisions {
    pub(crate) selected: usize,
    retained: usize,
    omitted: usize,
    sites: Vec<Decision>,
}

fn decide(op: BinaryOp, n: u64, checked: bool) -> Result<Option<Decision>> {
    let operator = match op {
        BinaryOp::Mul => "mul",
        BinaryOp::Div => "div",
        BinaryOp::Mod => "mod",
        BinaryOp::BitAnd => "bit-and",
        BinaryOp::BitXor => "bit-xor",
        _ => return Ok(None),
    };
    let baseline = Cost::baseline(op, n)?;
    let mut best = baseline;
    let mut selected = None;
    let mut candidates = Vec::new();
    for plan in alternatives(op, n).into_iter().flatten() {
        let cost = plan.cost();
        let delta = std::array::from_fn(|i| i64::from(cost.coordinates()[i]) - i64::from(baseline.coordinates()[i]));
        let reason = if checked {
            "checker-requires-original-sequence"
        } else if !plan.legal(op, n) {
            "unproven"
        } else if cost.dominates(best) {
            best = cost;
            selected = Some(plan);
            "improves"
        } else if cost == best {
            "tie"
        } else if best.dominates(cost) {
            "dominated"
        } else {
            "trade-off"
        };
        candidates.push(Trial { plan, cost, delta, reason });
    }
    for trial in &mut candidates {
        if trial.reason == "improves" {
            trial.reason = if Some(trial.plan) == selected { "selected" } else { "superseded" };
        }
    }
    Ok(Some(Decision { owner: String::new(), destination: 0, operator, literal: n, baseline, selected, candidates }))
}

impl CodeGenerator {
    pub(super) fn emit_resource_choice(&mut self, dest: &IrVar, op: BinaryOp, left: &IrOperand, right: &IrOperand) -> Result<bool> {
        if !self.options.diagnostics.enabled(crate::OptimizationPass::ResourceSelection) || dest.ty != IrType::U64 {
            return Ok(false);
        }
        let (IrOperand::Var(input), IrOperand::Const(IrConst::U64(n))) = (left, right) else { return Ok(false) };
        if input.ty != IrType::U64 {
            return Ok(false);
        }
        let Some(mut decision) = decide(op, *n, self.checked_scalar_values)? else { return Ok(false) };
        let plan = decision.selected;
        if plan.is_some() {
            self.decisions.selected += 1;
        } else {
            self.decisions.retained += 1;
        }
        // Bound the diagnostic payload independently of selection.
        if self.decisions.sites.len() < 1024 {
            decision.owner = self.current_function.clone().unwrap_or_default();
            decision.destination = dest.id;
            self.decisions.sites.push(decision);
        } else {
            self.decisions.omitted += 1;
        }
        let Some(plan) = plan else {
            return Ok(false);
        };
        self.emit_operand_to_register("t0", left);
        plan.emit(self);
        self.emit_stack_store("t0", self.scalar_slot_offset(dest.id));
        Ok(true)
    }
}

/// A direct scalar call spends two words on AUIPC/JALR alone. Even with
/// macro-op fusion it must transfer control and return. The argument load
/// and destination store are common. Reserve no budget for the saved RA,
/// callee frame, or callee computation. Require a one-operation substitution
/// into the existing result slot and a private, already evaluated operand.
pub(crate) fn shared_leaves<'a>(module: &'a IrModule, counts: &HashMap<&str, usize>, quota: usize) -> HashSet<&'a str> {
    let call = Cost { instruction_cycles: 3, text_bytes: 8, scratch_registers: 1, branches: 1 };
    let mut eligible = HashSet::new();
    for item in &module.items {
        let IrItem::Function(f) = item else {
            continue;
        };
        if counts.get(f.name.as_str()).copied().unwrap_or_default() <= quota
            || !f.effects.is_empty()
            || f.return_type != Some(IrType::U64)
        {
            continue;
        }
        let [p] = f.params.as_slice() else { continue };
        let [block] = f.body.blocks.as_slice() else { continue };
        let [IrInstruction::Binary { dest, op, left: IrOperand::Var(x), right: IrOperand::Const(IrConst::U64(n)) }] =
            block.instructions.as_slice()
        else {
            continue;
        };
        let IrTerminator::Return(Some(IrOperand::Var(y))) = &block.terminator else { continue };
        if x.id == p.binding.id
            && y.id == dest.id
            && p.ty == IrType::U64
            && x.ty == IrType::U64
            && dest.ty == IrType::U64
            && let Ok(Some(decision)) = decide(*op, *n, false)
            && decision.selected.is_some_and(|plan| plan.cost().dominates(call))
        {
            eligible.insert(f.name.as_str());
        }
    }
    if eligible.is_empty() {
        return eligible;
    }
    for item in &module.items {
        let (body, params, direct) = match item {
            IrItem::Action(a) => (&a.body, &a.params, true),
            IrItem::Lock(l) => (&l.body, &l.params, true),
            IrItem::Function(f) => (&f.body, &f.params, false),
            _ => continue,
        };
        let legal = direct && !scalar_values::covers_body(body, params);
        for i in body.blocks.iter().flat_map(|b| &b.instructions) {
            if let IrInstruction::Call { dest, func: IrCallTarget::Function(name), args } = i
                && !(legal
                    && matches!(args.as_slice(),[IrOperand::Var(v)] if v.ty==IrType::U64)
                    && dest.as_ref().is_some_and(|d| d.ty == IrType::U64))
            {
                eligible.remove(name.as_str());
            }
        }
    }
    eligible
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn each_resource_is_a_hard_budget_and_ties_keep_the_incumbent() {
        let base = Cost { instruction_cycles: 9, text_bytes: 8, scratch_registers: 1, branches: 1 };
        assert!(!base.dominates(base));
        for mixed in [
            Cost { instruction_cycles: 10, text_bytes: 4, ..base },
            Cost { instruction_cycles: 1, text_bytes: 12, ..base },
            Cost { scratch_registers: 2, branches: 0, ..base },
            Cost { branches: 2, scratch_registers: 0, ..base },
        ] {
            assert!(!mixed.dominates(base));
            assert!(!base.dominates(mixed));
        }
        assert!(Cost { branches: 0, ..base }.dominates(base));
        assert!(!Plan::ShiftRight { bits: 64 }.legal(BinaryOp::Div, 0));
        assert!(!Plan::LowBits { bits: 2 }.legal(BinaryOp::Mod, 0));
        assert!(!Plan::AndImmediate { value: 15 }.legal(BinaryOp::Mod, 17));
        assert!(!Plan::ShiftCombine { bits: 4, subtract: false, post_shift: 3 }.legal(BinaryOp::Mul, 17));
        assert!(!Plan::ShiftLeft { bits: 3 }.legal(BinaryOp::Div, 8));
        for (op, n) in [(BinaryOp::Div, 0), (BinaryOp::Mod, 0), (BinaryOp::Mul, 10), (BinaryOp::Div, 3)] {
            assert!(decide(op, n, false).unwrap().unwrap().selected.is_none());
        }
        assert!(decide(BinaryOp::Div, 4, true).unwrap().unwrap().selected.is_none());
        assert_eq!(decide(BinaryOp::Mod, 16, false).unwrap().unwrap().selected, Some(Plan::AndImmediate { value: 15 }));
    }

    #[test]
    fn alternatives_validate_across_signed_immediates_and_every_bit_position() {
        for bit in 0..64 {
            let k = 1u64 << bit;
            for n in [k, k - 1, k + 1, !k, k.wrapping_mul(3), k.wrapping_mul(7)] {
                for op in [BinaryOp::Div, BinaryOp::Mod, BinaryOp::Mul, BinaryOp::BitAnd, BinaryOp::BitXor] {
                    let d = decide(op, n, false).unwrap().unwrap();
                    for trial in d.candidates {
                        assert!(trial.plan.legal(op, n));
                    }
                    if let Some(plan) = d.selected {
                        assert!(plan.cost().dominates(d.baseline));
                        assert!(plan.legal(op, n));
                    }
                }
            }
        }
    }
}
