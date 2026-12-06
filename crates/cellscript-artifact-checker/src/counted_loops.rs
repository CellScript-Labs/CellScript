//! Termination of ordinary retained policy helpers. The compiler and checker
//! project local writes and CFG edges independently. This is an analysis of
//! the supplied graph and carries no producer-declared loop bounds on the wire.

use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Write<Id> {
    Constant { dest: Id, value: u64 },
    Increment { dest: Id, from: Id },
    Copy { dest: Id, from: Id },
    Other(Id),
}

impl<Id: Copy> Write<Id> {
    fn destination(self) -> Id {
        match self {
            Self::Constant { dest, .. } | Self::Increment { dest, .. } | Self::Copy { dest, .. } | Self::Other(dest) => dest,
        }
    }
}

#[derive(Clone, Copy)]
pub enum Limit<Id> {
    Constant(u64),
    Local(Id),
}

pub struct Block<Id> {
    pub id: Id,
    /// Conditional successors are ordered true then false.
    pub successors: Vec<Id>,
    /// A branch on the result of an unsigned `index < limit` comparison.
    pub test: Option<(Id, Limit<Id>)>,
    pub writes: Vec<Write<Id>>,
    /// A store whose destination is unavailable as a local ID.
    pub opaque_store: bool,
}

pub fn validate<Id: Copy + Ord>(blocks: &[Block<Id>], allow_counted: bool) -> bool {
    let Some(entry) = blocks.first().map(|block| block.id) else { return true };
    let by_id = blocks.iter().map(|block| (block.id, block)).collect::<BTreeMap<_, _>>();
    if by_id.len() != blocks.len() {
        return false;
    }
    let mut incoming = by_id.keys().map(|&id| (id, Vec::new())).collect::<BTreeMap<_, _>>();
    for block in blocks {
        for successor in &block.successors {
            let Some(predecessors) = incoming.get_mut(successor) else { return false };
            predecessors.push(block.id);
        }
    }
    let mut removed = BTreeSet::new();
    if topological_order(&by_id, &incoming, &removed).is_some() {
        return true;
    }
    if !allow_counted || blocks.iter().any(|block| block.opaque_store) {
        return false;
    }

    let mut writes = BTreeMap::<Id, Vec<(Id, Write<Id>)>>::new();
    for block in blocks {
        for &write in &block.writes {
            writes.entry(write.destination()).or_default().push((block.id, write));
        }
    }
    let mut guarded_latches = Vec::new();
    for header in blocks {
        if let Some((latch, body)) = counted_back_edge(header, entry, &by_id, &incoming, &writes) {
            removed.insert((latch, header.id));
            guarded_latches.push((latch, body));
        }
    }
    let Some(order) = topological_order(&by_id, &incoming, &removed) else { return false };
    let dominators = Dominators::build(entry, &order, &incoming, &removed);
    // Restoring edges to dominators cannot create a new entry into a guarded
    // loop body. In an infinite execution the earliest header among the
    // infinitely repeated back edges would have a finite number of resets.
    guarded_latches.into_iter().all(|(latch, body)| dominators.dominates(body, latch))
}

fn topological_order<Id: Copy + Ord>(
    blocks: &BTreeMap<Id, &Block<Id>>,
    incoming: &BTreeMap<Id, Vec<Id>>,
    removed: &BTreeSet<(Id, Id)>,
) -> Option<Vec<Id>> {
    let mut outstanding = incoming
        .iter()
        .map(|(&target, sources)| (target, sources.iter().filter(|&&from| !removed.contains(&(from, target))).count()))
        .collect::<BTreeMap<_, _>>();
    let mut ready = outstanding.iter().filter_map(|(&id, &count)| (count == 0).then_some(id)).collect::<Vec<_>>();
    let mut order = Vec::with_capacity(blocks.len());
    while let Some(id) = ready.pop() {
        order.push(id);
        for &target in &blocks[&id].successors {
            if removed.contains(&(id, target)) {
                continue;
            }
            let count = outstanding.get_mut(&target).expect("checked graph");
            *count -= 1;
            if *count == 0 {
                ready.push(target);
            }
        }
    }
    (order.len() == blocks.len()).then_some(order)
}

fn counted_back_edge<Id: Copy + Ord>(
    header: &Block<Id>,
    entry: Id,
    blocks: &BTreeMap<Id, &Block<Id>>,
    incoming: &BTreeMap<Id, Vec<Id>>,
    writes: &BTreeMap<Id, Vec<(Id, Write<Id>)>>,
) -> Option<(Id, Id)> {
    let [on_true, on_false] = header.successors.as_slice() else { return None };
    if header.id == entry || *on_true == entry || on_true == on_false || incoming[on_true] != [header.id] {
        return None;
    }
    let (index, limit) = header.test?;
    let [(first_block, first), (second_block, second)] = writes.get(&index)?.as_slice() else { return None };
    let (initial, latch) = match (first, second) {
        (Write::Constant { .. }, Write::Copy { .. }) => (*first_block, *second_block),
        (Write::Copy { .. }, Write::Constant { .. }) => (*second_block, *first_block),
        _ => return None,
    };
    let predecessors = &incoming[&header.id];
    if initial == latch || predecessors.len() != 2 || !predecessors.contains(&initial) || !predecessors.contains(&latch) {
        return None;
    }
    let [.., Write::Increment { dest: next, from }, Write::Copy { dest: counter, from: advanced }] = blocks[&latch].writes.as_slice()
    else {
        return None;
    };
    if *from != index || *counter != index || next != advanced || *next == index {
        return None;
    }
    if blocks[&initial].successors != [header.id] || blocks[&latch].successors != [header.id] {
        return None;
    }
    if let Limit::Local(bound) = limit
        && !matches!(writes.get(&bound).map(Vec::as_slice), Some([(owner, Write::Constant { .. })]) if *owner == initial)
    {
        return None;
    }

    // A taken unsigned strict comparison guarantees that adding one cannot
    // wrap, even when the bound is u64::MAX. The unique initializer and latch
    // are the only writers to the counter and the bound stays constant.
    Some((latch, *on_true))
}

/// In an acyclic graph the immediate dominator is the common ancestor of its
/// predecessors in the dominator tree built so far. Binary lifting keeps
/// analysis work bounded even for deeply nested loops and large join graphs.
struct Dominators<Id> {
    indices: BTreeMap<Id, usize>,
    depth: Vec<usize>,
    jumps: Vec<Vec<usize>>,
}

impl<Id: Copy + Ord> Dominators<Id> {
    fn build(entry: Id, order: &[Id], incoming: &BTreeMap<Id, Vec<Id>>, removed: &BTreeSet<(Id, Id)>) -> Self {
        let levels = (usize::BITS - order.len().leading_zeros()) as usize;
        let indices = order.iter().enumerate().map(|(index, &id)| (id, index + 1)).collect::<BTreeMap<_, _>>();
        // Index zero is a virtual root for the entry and any disconnected blocks.
        let mut tree = Self { indices, depth: vec![0], jumps: vec![vec![0; levels]] };
        for &id in order {
            let parent = if id == entry {
                0
            } else {
                incoming[&id]
                    .iter()
                    .filter(|&&source| !removed.contains(&(source, id)))
                    .map(|source| tree.indices[source])
                    .reduce(|left, right| tree.common_ancestor(left, right))
                    .unwrap_or(0)
            };
            let mut ancestors = vec![parent; levels];
            for level in 1..levels {
                ancestors[level] = tree.jumps[ancestors[level - 1]][level - 1];
            }
            tree.depth.push(tree.depth[parent] + 1);
            tree.jumps.push(ancestors);
        }
        tree
    }

    fn common_ancestor(&self, mut left: usize, mut right: usize) -> usize {
        if self.depth[left] < self.depth[right] {
            std::mem::swap(&mut left, &mut right);
        }
        let difference = self.depth[left] - self.depth[right];
        for level in 0..self.jumps[left].len() {
            if difference & (1 << level) != 0 {
                left = self.jumps[left][level];
            }
        }
        if left == right {
            return left;
        }
        for level in (0..self.jumps[left].len()).rev() {
            let (a, b) = (self.jumps[left][level], self.jumps[right][level]);
            if a != b {
                (left, right) = (a, b);
            }
        }
        self.jumps[left][0]
    }

    fn dominates(&self, dominator: Id, block: Id) -> bool {
        let candidate = self.indices[&dominator];
        self.common_ancestor(candidate, self.indices[&block]) == candidate
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(id: u32, successors: &[u32], writes: Vec<Write<u32>>) -> Block<u32> {
        Block { id, successors: successors.to_vec(), test: None, writes, opaque_store: false }
    }

    fn body() -> Vec<Block<u32>> {
        let mut header = block(1, &[2, 3], vec![]);
        header.test = Some((10, Limit::Local(11)));
        vec![
            block(0, &[1], vec![Write::Constant { dest: 10, value: 0 }, Write::Constant { dest: 11, value: u64::MAX }]),
            header,
            block(2, &[1], vec![Write::Increment { dest: 12, from: 10 }, Write::Copy { dest: 10, from: 12 }]),
            block(3, &[], vec![]),
        ]
    }

    #[test]
    fn counted_body_requires_guard_entry_and_unique_progress() {
        assert!(validate(&body(), true));
        assert!(!validate(&body(), false));
        type Mutation = fn(&mut [Block<u32>]);
        let mutations: [(&str, Mutation); 8] = [
            ("reset", |blocks| blocks[2].writes.insert(0, Write::Constant { dest: 10, value: 0 })),
            ("mutable bound", |blocks| blocks[2].writes.insert(0, Write::Other(11))),
            ("wrong counter", |blocks| blocks[2].writes[0] = Write::Increment { dest: 12, from: 11 }),
            ("opaque store", |blocks| blocks[2].opaque_store = true),
            ("skip guard", |blocks| blocks[0].successors = vec![2]),
            ("reversed test", |blocks| blocks[1].successors.swap(0, 1)),
            ("reset cycle", |blocks| blocks[3].successors = vec![0]),
            ("cycle in body", |blocks| blocks[2].successors.push(2)),
        ];
        for (case, mutate) in mutations {
            let mut graph = body();
            mutate(&mut graph);
            assert!(!validate(&graph, true), "{case}");
        }
    }

    #[test]
    fn every_latch_path_must_follow_its_own_guard() {
        let mut graph = body();
        graph[1].successors[0] = 4;
        graph.push(block(4, &[2], vec![]));
        assert!(validate(&graph, true));
        graph[3].successors.push(2);
        assert!(!validate(&graph, true));
    }

    #[test]
    fn counted_loops_can_nest_with_independent_counters() {
        let mut outer = block(1, &[2, 6], vec![]);
        outer.test = Some((10, Limit::Constant(2)));
        let mut inner = block(3, &[4, 5], vec![]);
        inner.test = Some((20, Limit::Constant(3)));
        let mut graph = vec![
            block(0, &[1], vec![Write::Constant { dest: 10, value: 0 }]),
            outer,
            block(2, &[3], vec![Write::Constant { dest: 20, value: 0 }]),
            inner,
            block(4, &[3], vec![Write::Increment { dest: 21, from: 20 }, Write::Copy { dest: 20, from: 21 }]),
            block(5, &[1], vec![Write::Increment { dest: 11, from: 10 }, Write::Copy { dest: 10, from: 11 }]),
            block(6, &[], vec![]),
        ];
        assert!(validate(&graph, true));
        graph[2].writes.push(Write::Constant { dest: 10, value: 0 });
        assert!(!validate(&graph, true));
    }
}
