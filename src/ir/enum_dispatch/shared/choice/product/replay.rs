//! Share equivalent decisions over captured selectors.

use super::*;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Edge {
    Arm(BlockId),
    Test(usize),
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Test {
    condition: IrOperand,
    children: [Edge; 2],
}

pub(super) struct Replay {
    entry: Edge,
    tests: Vec<Test>,
}

impl Replay {
    pub(super) fn best(inputs: &[Input<'_>], strides: &[usize], selected: &HashMap<usize, BlockId>) -> Option<Self> {
        let indices = 0..inputs.len();
        let mut best = Self::build(inputs, strides, selected, indices.clone())?;
        for first in 1..inputs.len() {
            let order = std::iter::once(first).chain(indices.clone().filter(|&index| index != first));
            let candidate = Self::build(inputs, strides, selected, order)?;
            if candidate.tests.len() < best.tests.len() {
                best = candidate;
            }
        }
        // Captured selectors are pure to read. A later input can mask
        // several earlier decisions, as with an optional adjustment.
        let reverse = Self::build(inputs, strides, selected, indices.rev())?;
        Some(if reverse.tests.len() < best.tests.len() { reverse } else { best })
    }

    fn build(
        inputs: &[Input<'_>],
        strides: &[usize],
        selected: &HashMap<usize, BlockId>,
        order: impl IntoIterator<Item = usize>,
    ) -> Option<Self> {
        let order = order.into_iter().collect::<Vec<_>>();
        let mut tests = Vec::new();
        let mut shared = HashMap::new();
        let entry = collect(inputs, strides, selected, &order, 0, &mut |condition, children: [Edge; 2]| {
            if children[0] == children[1] {
                return children[0];
            }
            let test = Test { condition: condition.clone(), children };
            let id = *shared.entry(test.clone()).or_insert_with(|| {
                let id = tests.len();
                tests.push(test);
                id
            });
            Edge::Test(id)
        })?;
        Some(Self { entry, tests })
    }

    pub(super) fn emit(self, mut head: IrBlock, analysis: &Analysis<'_>, ids: &mut FreshIds, route: &mut Rewrite) -> Option<()> {
        let mut seen = HashSet::new();
        let mut pending = vec![self.entry];
        let mut order = Vec::new();
        let mut arms = Vec::new();
        let mut blocks = HashMap::new();
        while let Some(edge) = pending.pop() {
            if !seen.insert(edge) {
                continue;
            }
            order.push(edge);
            match edge {
                Edge::Arm(arm) => arms.push(arm),
                Edge::Test(index) => {
                    let id = if edge == self.entry { head.id } else { ids.block()? };
                    blocks.insert(edge, id);
                    pending.extend(self.tests[index].children.iter().rev());
                }
            }
        }
        let mut slots = arms.clone();
        slots.sort_by_key(|id| analysis.layout_order[id]);
        let mut placed = Vec::new();
        for (original, id) in arms.into_iter().zip(slots) {
            let mut block = route.replacements.remove(&original)?;
            block.id = id;
            placed.push(block);
            blocks.insert(Edge::Arm(original), id);
        }
        for arm in placed {
            route.replacements.insert(arm.id, arm);
        }
        let mut anchor = head.id;
        for edge in order {
            let id = blocks[&edge];
            match edge {
                Edge::Arm(_) => anchor = id,
                Edge::Test(index) => {
                    let test = &self.tests[index];
                    let [then_block, else_block] = test.children.map(|child| blocks[&child]);
                    let terminator = IrTerminator::Branch { cond: test.condition.clone(), then_block, else_block };
                    if edge == self.entry {
                        head.terminator = terminator;
                    } else {
                        route.insertions.entry(anchor).or_default().push(id);
                        route.replacements.insert(id, IrBlock { id, instructions: Vec::new(), terminator, runtime_error: None });
                    }
                }
            }
        }
        if matches!(self.entry, Edge::Arm(_)) {
            head.terminator = IrTerminator::Jump(blocks[&self.entry]);
        }
        route.replacements.insert(head.id, head);
        Some(())
    }
}

fn collect(
    inputs: &[Input<'_>],
    strides: &[usize],
    selected: &HashMap<usize, BlockId>,
    order: &[usize],
    key: usize,
    combine: &mut impl FnMut(&IrOperand, [Edge; 2]) -> Edge,
) -> Option<Edge> {
    let Some((&index, tail)) = order.split_first() else { return selected.get(&key).copied().map(Edge::Arm) };
    let input = &inputs[index];
    let leaves = input
        .paths
        .iter()
        .enumerate()
        .map(|(choice, path)| (path.exit, collect(inputs, strides, selected, tail, key + choice * strides[index], combine)))
        .collect();
    input.tree.reduce(leaves, &input.decisions.conditions, |condition, children| match children {
        [Some(then_edge), Some(else_edge)] => Some(combine(condition, [then_edge, else_edge])),
        [then_edge, else_edge] => then_edge.or(else_edge),
    })
}
