//! Record whole-owner loans at their actual replayed instruction boundaries.

use super::*;

#[derive(Default)]
pub(super) struct InlineBorrows {
    regions: Vec<BorrowPlan>,
    events: Vec<BorrowEvent>,
}

struct BorrowPlan {
    region: IrBorrowRegion,
    parameter: usize,
    end: usize,
}

struct BorrowEvent {
    position: usize,
    index: usize,
    starts: bool,
}

impl InlineBorrows {
    pub(super) fn plan(function: &IrFunction, block: &IrBlock, allocated_owners: &HashSet<&str>) -> Option<Self> {
        let mut borrows = Self::default();
        for region in &function.body.borrow_regions {
            if region.start_block != block.id || !region.path.is_empty() || !allocated_owners.contains(region.root_type.as_str()) {
                return None;
            }
            let end = match (region.end_block, region.end_instruction) {
                (None, None) => block.instructions.len(),
                (Some(id), Some(end)) if id == block.id => end,
                _ => return None,
            };
            // A return terminates the callee loan even when the caller
            // continues in the same block.
            let contents = block.instructions.get(region.start_instruction..end)?;
            if !contents.iter().any(|op| matches!(op, IrInstruction::AllocatedValue(_))) {
                return None;
            }
            let parameter = function.params.iter().position(|param| {
                param.binding.id == region.view_binding.id && param.binding.name == region.root && param.ty == region.view_binding.ty
            })?;
            let index = borrows.regions.len();
            borrows.regions.push(BorrowPlan { region: region.clone(), parameter, end });
            borrows.events.extend([
                BorrowEvent { position: region.start_instruction, index, starts: true },
                BorrowEvent { position: end, index, starts: false },
            ]);
        }
        borrows.events.sort_by_key(|event| (event.position, event.starts));
        Some(borrows)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.regions.is_empty()
    }

    pub(super) fn operand(&self, var: &IrVar, position: usize) -> Option<InlineOperand> {
        self.regions
            .iter()
            .rposition(|borrow| {
                borrow.region.view_binding.id == var.id
                    && borrow.region.binding == var.name
                    && (borrow.region.start_instruction..borrow.end).contains(&position)
            })
            .map(InlineOperand::LexicalBorrow)
    }
}

#[derive(Default)]
pub(super) struct BorrowReplay {
    pub(super) operands: Vec<IrOperand>,
    regions: Vec<usize>,
    cursor: usize,
}

impl BorrowReplay {
    pub(super) fn new(plan: &InlineBorrows) -> Self {
        let len = plan.regions.len();
        Self { operands: vec![IrOperand::Const(IrConst::Unit); len], regions: vec![0; len], cursor: 0 }
    }

    pub(super) fn apply(
        &mut self,
        plan: &InlineBorrows,
        position: usize,
        arguments: &[IrOperand],
        generator: &mut IrGenerator<'_>,
        active: BlockId,
        instruction: usize,
    ) {
        while let Some(event) = plan.events.get(self.cursor).filter(|event| event.position == position) {
            self.cursor += 1;
            if event.starts {
                let planned = &plan.regions[event.index];
                let IrOperand::Var(owner) = &arguments[planned.parameter] else { unreachable!("borrow has an owner local") };
                let index = generator.borrow_regions.len();
                let binding = format!("inline_borrow#{index}");
                let view = IrVar { id: owner.id, name: binding.clone(), ty: planned.region.view_binding.ty.clone() };
                let mut region = planned.region.clone();
                region.root = owner.name.clone();
                region.binding = binding;
                region.view_binding = view.clone();
                region.start_block = active;
                region.start_instruction = instruction;
                region.end_block = None;
                region.end_instruction = None;
                generator.borrow_regions.push(region);
                self.regions[event.index] = index;
                self.operands[event.index] = IrOperand::Var(view);
            } else {
                let region = &mut generator.borrow_regions[self.regions[event.index]];
                region.end_block = Some(active);
                region.end_instruction = Some(instruction);
            }
        }
    }
}
