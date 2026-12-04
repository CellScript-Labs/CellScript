use super::*;

enum Node<'a> {
    Leaf,
    Branch { block: &'a IrBlock, children: [BlockId; 2] },
}

pub(super) struct Tree<'a> {
    pub(super) entry: BlockId,
    nodes: HashMap<BlockId, Node<'a>>,
    parents: HashMap<BlockId, BlockId>,
    preorder: Vec<BlockId>,
}

impl<'a> Tree<'a> {
    pub(super) fn find(
        analysis: &Analysis<'a>,
        leaves: impl IntoIterator<Item = BlockId>,
        join: BlockId,
        retains_borrows: bool,
    ) -> Option<Self> {
        let mut pending = leaves.into_iter().collect::<Vec<_>>();
        let mut nodes = pending.iter().map(|&id| (id, Node::Leaf)).collect::<HashMap<_, _>>();
        if nodes.len() != pending.len() || pending.len() < 2 {
            return None;
        }
        let mut roots = nodes.keys().copied().collect::<HashSet<_>>();
        let mut parents = HashMap::new();
        while let Some(child) = pending.pop() {
            let [parent] = analysis.predecessors(child) else { continue };
            let block = *analysis.blocks.get(parent)?;
            let IrTerminator::Branch { cond, then_block, else_block } = &block.terminator else { continue };
            let children = [*then_block, *else_block];
            if children[0] == children[1] || !children.iter().all(|id| roots.contains(id)) {
                continue;
            }
            if *parent == join
                || nodes.contains_key(parent)
                || cond.ty() != IrType::Bool
                || block.runtime_error.is_some()
                || analysis.protected.contains(parent)
                || (!retains_borrows && analysis.borrow_anchors.contains(parent))
                || children.iter().any(|id| analysis.predecessors(*id) != [*parent])
            {
                return None;
            }
            // Both children have exactly this predecessor. Attaching them
            // proves that a branch has no entry into the middle of its tree.
            for id in children {
                roots.remove(&id);
                parents.insert(id, *parent);
            }
            roots.insert(*parent);
            nodes.insert(*parent, Node::Branch { block, children });
            pending.push(*parent);
        }
        if roots.len() != 1 {
            return None;
        }
        let entry = roots.into_iter().next()?;
        let mut preorder = Vec::new();
        let mut pending = vec![entry];
        while let Some(id) = pending.pop() {
            preorder.push(id);
            if let Node::Branch { children, .. } = &nodes[&id] {
                pending.extend(children.iter().rev());
            }
        }
        Some(Self { entry, nodes, parents, preorder })
    }

    pub(super) fn blocks(&self) -> impl Iterator<Item = BlockId> + '_ {
        self.preorder.iter().copied()
    }

    pub(super) fn branches(&self) -> impl Iterator<Item = &'a IrBlock> + '_ {
        self.preorder.iter().filter_map(|id| match &self.nodes[id] {
            Node::Branch { block, .. } => Some(*block),
            Node::Leaf => None,
        })
    }

    pub(super) fn outside_roots(&self, node: BlockId) -> impl Iterator<Item = BlockId> + '_ {
        std::iter::successors(Some(node), |id| self.parents.get(id).copied()).filter_map(|child| {
            let Node::Branch { children, .. } = &self.nodes[self.parents.get(&child)?] else { unreachable!("a parent branches") };
            children.iter().copied().find(|&id| id != child)
        })
    }

    pub(super) fn leaf_tests<'s>(
        &'s self,
        leaf: BlockId,
        conditions: &'s HashMap<BlockId, IrOperand>,
    ) -> impl Iterator<Item = (&'s IrOperand, bool)> + 's {
        self.leaf_branches(leaf).map(|(parent, selected)| (&conditions[&parent], selected))
    }

    pub(super) fn leaf_branches(&self, leaf: BlockId) -> impl Iterator<Item = (BlockId, bool)> + '_ {
        std::iter::successors(Some(leaf), |id| self.parents.get(id).copied()).filter_map(|child| {
            let &parent = self.parents.get(&child)?;
            let Node::Branch { children, .. } = &self.nodes[&parent] else { unreachable!("a parent branches") };
            Some((parent, child == children[0]))
        })
    }

    pub(super) fn reduce<T: Copy>(
        &self,
        mut leaves: HashMap<BlockId, T>,
        conditions: &HashMap<BlockId, IrOperand>,
        mut combine: impl FnMut(&IrOperand, [T; 2]) -> T,
    ) -> T {
        for &node in self.preorder.iter().rev() {
            if let Node::Branch { children, .. } = &self.nodes[&node] {
                let value = combine(&conditions[&node], children.map(|id| leaves[&id]));
                leaves.insert(node, value);
            }
        }
        leaves[&self.entry]
    }

    pub(super) fn replay(
        &self,
        mut head: IrBlock,
        destinations: &HashMap<BlockId, BlockId>,
        conditions: &HashMap<BlockId, IrOperand>,
        ids: &mut FreshIds,
        rewrite: &mut Rewrite,
    ) -> Option<()> {
        let mut targets = destinations.clone();
        let mut branches = HashMap::new();
        for &node in self.preorder.iter().rev() {
            let Node::Branch { children, .. } = &self.nodes[&node] else { continue };
            let [then_block, else_block] = children.map(|id| targets[&id]);
            if then_block == else_block && node != self.entry {
                targets.insert(node, then_block);
                continue;
            }
            let id = if node == self.entry { head.id } else { ids.block()? };
            let terminator = branch_to(conditions.get(&node)?.clone(), [then_block, else_block]);
            if node == self.entry {
                head.terminator = terminator;
            } else {
                branches.insert(node, IrBlock { id, instructions: Vec::new(), terminator, runtime_error: None });
            }
            targets.insert(node, id);
        }
        let mut anchor = head.id;
        let mut placed = HashSet::new();
        for &node in &self.preorder {
            if let Some(branch) = branches.remove(&node) {
                // Put a replayed decision just before its first arm to
                // keep the source choice's machine fallthrough.
                rewrite.insertions.entry(anchor).or_default().push(branch.id);
                rewrite.replacements.insert(branch.id, branch);
            } else if let Some(&arm) = destinations.get(&node)
                && placed.insert(arm)
            {
                anchor = arm;
            }
        }
        rewrite.replacements.insert(head.id, head);
        Some(())
    }

    pub(super) fn redirect_leaves(&self, block: &mut IrBlock, destinations: &HashMap<BlockId, BlockId>) {
        let IrTerminator::Branch { cond, then_block, else_block } = &block.terminator else {
            unreachable!("the original decision block branches")
        };
        let targets = [*then_block, *else_block].map(|id| destinations.get(&id).copied().unwrap_or(id));
        block.terminator = branch_to(cond.clone(), targets);
    }
}

fn branch_to(cond: IrOperand, [then_block, else_block]: [BlockId; 2]) -> IrTerminator {
    if then_block == else_block {
        IrTerminator::Jump(then_block)
    } else {
        IrTerminator::Branch { cond, then_block, else_block }
    }
}
