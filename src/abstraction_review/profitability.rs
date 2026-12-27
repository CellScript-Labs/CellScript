//! Deterministic remarks over the no-inlining control. No weights or
//! frequencies are fitted, and the estimate cannot select a code path.
use super::*;

const MAX_WORK: usize = 65_536;
const MAX_DEPTH: usize = 64;

struct Graph<'a> {
    by_name: BTreeMap<&'a str, &'a TypedSemanticEntry>,
    calls: BTreeMap<&'a str, Vec<&'a str>>,
    words: BTreeMap<&'a str, u64>,
    widths: BTreeMap<&'a str, u32>,
    frames: BTreeMap<&'a str, u32>,
    remaining: usize,
}

impl<'a> Graph<'a> {
    fn new(result: &'a CompileResult) -> Option<Self> {
        let record = result.verified_lowering_record.as_ref()?;
        let mut graph = Graph {
            by_name: BTreeMap::new(),
            calls: BTreeMap::new(),
            words: BTreeMap::new(),
            widths: BTreeMap::new(),
            frames: BTreeMap::new(),
            remaining: MAX_WORK,
        };
        for entry in entries(result) {
            if graph.by_name.insert(entry.name.as_str(), entry).is_some() {
                return None;
            }
            let callees = sites(entry).into_iter().filter(|s| s.contract == "typed-local").map(|s| s.target).collect();
            graph.calls.insert(&entry.name, callees);
        }
        for e in &record.entries {
            graph.frames.insert(&e.id, e.frame_size_bytes);
            if let Some(abi) = &e.fixed_result_abi {
                graph.widths.insert(&e.id, abi.width_bytes);
            }
        }
        for block in record.blocks.iter().filter(|b| b.reachable) {
            let bytes = block.range.end.checked_sub(block.range.start)?;
            if !bytes.is_multiple_of(4) {
                return None;
            }
            let n = graph.words.entry(&block.owner_entry).or_default();
            *n = n.checked_add(bytes / 4)?;
        }
        Some(graph)
    }

    fn spend(&mut self, n: usize) -> Option<()> {
        self.remaining = self.remaining.checked_sub(n)?;
        Some(())
    }

    fn depth(&mut self, name: &str, remaining: usize) -> Option<usize> {
        self.spend(1)?;
        if remaining == 0 {
            return None;
        }
        let targets = self.calls.get(name)?;
        if targets.len() > self.remaining {
            return None;
        }
        let children = targets.clone();
        let mut depth = 1;
        for child in children {
            depth = depth.max(self.depth(child, remaining - 1)?.checked_add(1)?);
        }
        Some(depth)
    }

    fn recurring(&mut self, caller: &TypedSemanticEntry, start: u32) -> Option<bool> {
        self.spend(caller.blocks.len())?;
        let cfg = caller.blocks.iter().map(|b| (b.id, &b.successors)).collect::<BTreeMap<_, _>>();
        let mut queue = (*cfg.get(&start)?).clone();
        let mut visited = BTreeSet::new();
        while let Some(next) = queue.pop() {
            self.spend(1)?;
            if next == start {
                return Some(true);
            }
            if visited.insert(next) {
                queue.extend(*cfg.get(&next)?);
            }
        }
        Some(false)
    }

    fn estimate(&mut self, caller: &TypedSemanticEntry, site: &CallSite<'_>) -> Option<Value> {
        if site.contract != "typed-local" {
            return None;
        }
        let callee = *self.by_name.get(site.target)?;
        self.spend(callee.blocks.len() + caller.blocks.len())?;
        let block = caller.blocks.iter().find(|b| b.id == site.block)?;
        self.spend(block.operations.len())?;
        // A pressure proxy, not a physical register allocation. Count
        // distinct prior locals used after this site in the same block.
        let mut defined = BTreeSet::new();
        let mut live = BTreeSet::new();
        for op in &block.operations {
            if op.index < site.operation {
                defined.extend(op.destinations.iter().copied());
            }
            if op.index > site.operation {
                live.extend(op.operands.iter().filter_map(|o| o.local).filter(|id| defined.contains(id)));
            }
        }
        let words = *self.words.get(callee.id.as_str())?;
        let width = self.widths.get(callee.id.as_str()).copied();
        let depth = self.depth(site.target, MAX_DEPTH);
        let recurring = self.recurring(caller, site.block);
        Some(json!({"callee_id":callee.id,"body_words":words,
            "estimated_added_words_if_copied":i128::from(words)-1,
            "model":"copy reachable callee blocks in each caller, remove one call word, keep shared definition",
            "callee_branch_blocks":callee.blocks.iter().filter(|b|b.successors.len()>1).count(),
            "caller_block_recurs":recurring,"dynamic_frequency":null,
            "same_block_locals_across_call":live.len(),"physical_register_pressure":null,
            "callee_frame_bytes":self.frames.get(callee.id.as_str()),"local_call_depth_including_callee":depth,
            "fixed_return_bytes_at_site":width,"eliminated_materialization_bytes":null}))
    }
}

pub(super) fn remarks(control: Option<&CompileResult>, selected: &BTreeSet<&str>) -> Value {
    let Some(reference) = control else { return json!({"status":"no-control"}) };
    let Some(mut graph) = Graph::new(reference) else { return json!({"status":"no-unambiguous-machine-layout"}) };
    let mut remarks = Vec::new();
    for entry in entries(reference).filter(|e| selected.contains(e.id.as_str())) {
        for site in sites(entry) {
            let estimate = graph.estimate(entry, &site);
            let reason = if site.contract != "typed-local" {
                "outside-local-graph"
            } else if estimate.is_none() {
                "unknown-layout-or-analysis-limit"
            } else {
                "static-copy-model"
            };
            remarks.push(json!({"caller":entry.id,"site":site,"reason":reason,"estimate":estimate}));
        }
    }
    json!({"status":"available","kind":"heuristic","source":"internal-inlining-isolation",
        "work_limit":MAX_WORK,"depth_limit":MAX_DEPTH,"sites":remarks})
}
