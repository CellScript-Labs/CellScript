//! Preserve whole-owner read-only loans when replaying checked helpers.

use super::*;

type Position = (BlockId, usize);

#[derive(Default)]
pub(super) struct InlineBorrows {
    regions: Vec<BorrowPlan>,
    events: HashMap<Position, BorrowEvents>,
    return_ends: Vec<usize>,
}

struct BorrowPlan {
    region: IrBorrowRegion,
    owner: BorrowOwner,
    reachable: HashSet<BlockId>,
}

enum BorrowOwner {
    Parameter(usize),
    Local(usize),
}

#[derive(Default)]
struct BorrowEvents {
    starts: Vec<usize>,
    ends: Vec<usize>,
}

impl InlineBorrows {
    pub(super) fn plan(
        function: &IrFunction,
        blocks: &[IrBlock],
        allocated_owners: &HashSet<&str>,
        owned_locals: Option<&BTreeMap<usize, IrVar>>,
    ) -> Option<Self> {
        let mut borrows = Self::default();
        if function.body.borrow_regions.is_empty() {
            return Some(borrows);
        }
        let blocks = blocks.iter().map(|block| (block.id, block)).collect::<HashMap<_, _>>();
        for region in &function.body.borrow_regions {
            let Some(start) = blocks.get(&region.start_block) else { continue };
            if !region.path.is_empty()
                || !allocated_owners.contains(region.root_type.as_str())
                || region.start_instruction > start.instructions.len()
            {
                return None;
            }
            let parameter = function.params.iter().position(|param| {
                param.binding.id == region.view_binding.id && param.binding.name == region.root && param.ty == region.view_binding.ty
            });
            let owner = if let Some(parameter) = parameter {
                BorrowOwner::Parameter(parameter)
            } else {
                let local = owned_locals?.get(&region.view_binding.id)?;
                if local.name != region.root || !matches!(&local.ty, IrType::Named(name) if name == &region.root_type) {
                    return None;
                }
                BorrowOwner::Local(local.id)
            };
            let end = match (region.end_block, region.end_instruction) {
                (None, None) => None,
                (Some(block), Some(position)) => {
                    if blocks.get(&block).is_some_and(|end| position > end.instructions.len())
                        || (block == region.start_block && position < region.start_instruction)
                    {
                        return None;
                    }
                    Some((block, position))
                }
                _ => return None,
            };
            let (reachable, returns_before_end) = region_paths(region.start_block, end.map(|end| end.0), &blocks)?;
            let index = borrows.regions.len();
            borrows.regions.push(BorrowPlan { region: region.clone(), owner, reachable });
            borrows.events.entry((region.start_block, region.start_instruction)).or_default().starts.push(index);
            if let Some(end) = end.filter(|_| !returns_before_end) {
                borrows.events.entry(end).or_default().ends.push(index);
            } else {
                // The callee can leave a loan either at its lexical end or
                // by returning. All normal returns reach the continuation,
                // which can close either path without adding machine code.
                // Replay admits reads on the arena throughout that interval.
                borrows.return_ends.push(index);
            }
        }
        Some(borrows)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.regions.is_empty()
    }

    pub(super) fn source_block(&self) -> Option<BlockId> {
        self.regions.first().map(|borrow| borrow.region.start_block)
    }

    pub(super) fn operand(&self, var: &IrVar, (block, position): Position) -> Option<usize> {
        self.regions.iter().rposition(|borrow| {
            let region = &borrow.region;
            region.view_binding.id == var.id
                && region.binding == var.name
                && borrow.reachable.contains(&block)
                && (region.start_block != block || position >= region.start_instruction)
                && (region.end_block != Some(block) || region.end_instruction.is_some_and(|end| position < end))
        })
    }
}

fn region_paths(start: BlockId, end: Option<BlockId>, blocks: &HashMap<BlockId, &IrBlock>) -> Option<(HashSet<BlockId>, bool)> {
    let mut reachable = HashSet::new();
    let mut pending = vec![start];
    let mut returns_before_end = false;
    while let Some(id) = pending.pop() {
        if !reachable.insert(id) || Some(id) == end {
            continue;
        }
        let block = blocks.get(&id)?;
        if block.runtime_error.is_some() {
            continue;
        }
        match &block.terminator {
            IrTerminator::Return(_) => returns_before_end = true,
            IrTerminator::Jump(target) => pending.push(*target),
            IrTerminator::Branch { cond: IrOperand::Const(IrConst::Bool(value)), then_block, else_block } => {
                pending.push(if *value { *then_block } else { *else_block });
            }
            IrTerminator::Branch { then_block, else_block, .. } => pending.extend([*then_block, *else_block]),
        }
    }
    Some((reachable, returns_before_end))
}

pub(super) struct BorrowReplay {
    pub(super) operands: Vec<IrOperand>,
    first_region: usize,
}

impl BorrowReplay {
    pub(super) fn new(
        plan: &InlineBorrows,
        arguments: &[IrOperand],
        locals: Option<&HashMap<usize, IrVar>>,
        generator: &mut IrGenerator<'_>,
    ) -> Self {
        let first_region = generator.borrow_regions.len();
        let operands = plan
            .regions
            .iter()
            .map(|planned| {
                let owner = match planned.owner {
                    BorrowOwner::Parameter(parameter) => {
                        let IrOperand::Var(owner) = &arguments[parameter] else { unreachable!("borrow has an owner local") };
                        owner
                    }
                    BorrowOwner::Local(local) => &locals.expect("private arena replay has mapped owner locals")[&local],
                };
                let binding = format!("inline_borrow#{}", generator.borrow_regions.len());
                let view = IrVar { id: owner.id, name: binding.clone(), ty: planned.region.view_binding.ty.clone() };
                let mut region = planned.region.clone();
                // Source reborrows bind the underlying owner. Use that same
                // identity when the call argument is already a lexical view.
                region.root = generator
                    .borrow_regions
                    .iter()
                    .rev()
                    .find(|parent| {
                        parent.view_binding.id == owner.id && parent.binding == owner.name && parent.view_binding.ty == owner.ty
                    })
                    .map_or_else(|| owner.name.clone(), |parent| parent.root.clone());
                region.binding = binding;
                region.view_binding = view.clone();
                region.end_block = None;
                region.end_instruction = None;
                generator.borrow_regions.push(region);
                IrOperand::Var(view)
            })
            .collect();
        Self { operands, first_region }
    }

    pub(super) fn apply(
        &self,
        plan: &InlineBorrows,
        source: Position,
        (block, instruction): Position,
        generator: &mut IrGenerator<'_>,
    ) {
        if let Some(events) = plan.events.get(&source) {
            for &index in &events.ends {
                self.close(index, (block, instruction), generator);
            }
            for &index in &events.starts {
                let region = &mut generator.borrow_regions[self.first_region + index];
                region.start_block = block;
                region.start_instruction = instruction;
            }
        }
    }

    pub(super) fn finish(&self, plan: &InlineBorrows, continuation: Position, generator: &mut IrGenerator<'_>) {
        for &index in &plan.return_ends {
            self.close(index, continuation, generator);
        }
    }

    fn close(&self, index: usize, (block, instruction): Position, generator: &mut IrGenerator<'_>) {
        let region = &mut generator.borrow_regions[self.first_region + index];
        region.end_block = Some(block);
        region.end_instruction = Some(instruction);
    }
}
