//! Bounded by-value named-type nesting.
//!
//! Declaration checking, lowering and metadata each follow chains of named
//! types recursively: a record field whose type is another record, whose field
//! is another record, and so on. Those walks keep only the path they are on,
//! so a deep chain exhausts the host stack and a dense one is walked once per
//! path. This audit bounds both once, before the first walk runs. Nodes are
//! declaration identities, so an alias, a qualified spelling or a reference
//! through another module cannot lengthen a chain. It reads every declaration
//! a package registered, so each module is checked against what any of them
//! can reach.

use std::collections::HashMap;

use crate::ast::{EnumVariant, Field, Item, Module, Type, TypeArgument};
use crate::error::{CompileError, Result};
use crate::resolve::TypeDef;

use super::TypeChecker;

/// Longest admitted chain of distinct named types reachable through by-value
/// field references.
pub const MAX_NAMED_TYPE_NESTING: usize = 64;
/// Most downward reference paths one record may have. Every walk of a record
/// follows each of them.
pub const MAX_NAMED_TYPE_PATHS: u64 = 8_192;
/// Most path steps one walk of every record declared by one module may take. The
/// later phases take about forty walk steps for each of these, and their own
/// budget admits two million.
pub const MAX_NESTED_RECORD_STEPS: u64 = 25_000;
/// Distinct named types one audit visits before it rejects.
const MAX_AUDIT_NODES: usize = 200_000;
/// Total name text one audit retains before it rejects.
const MAX_AUDIT_NAME_BYTES: usize = 4 * 1024 * 1024;
/// Names shown from a rejected chain.
const TRAIL_LENGTH: usize = 4;
const UNVISITED: usize = usize::MAX;
const KEY_SEPARATOR: char = '\u{1}';

/// Budgets that together bound the work of every recursive type walk.
struct Limits<'a> {
    owner: &'a str,
    depth: usize,
    paths: u64,
    steps: u64,
}

/// The first budget a reference graph exceeds.
#[cfg_attr(test, derive(Debug))]
enum Excess {
    Depth {
        length: usize,
        trail: Vec<String>,
    },
    /// Downward paths from one record. A recursive walk follows each of them.
    Paths {
        count: u64,
        start: String,
    },
    /// Path steps summed over every record: the work of one whole walk set.
    Steps(u64),
}

/// `Err` explains why the audit itself could not finish.
type Audit = std::result::Result<Option<Excess>, String>;

fn key(owner: &str, name: &str) -> String {
    format!("{owner}{KEY_SEPARATOR}{name}")
}

fn split(key: &str) -> (&str, &str) {
    let (owner, name) = key.split_once(KEY_SEPARATOR).unwrap_or(("", key));
    (owner, name)
}

/// The first budget the reference graph reachable from `roots` exceeds.
///
/// A record can be entered recursively only through a cycle, and a cycle is
/// left only by returning to where it started, so a chain visits each strongly
/// connected component at most once. Sums over the component graph therefore
/// bound every chain, every path count and every walk the recursive follow-ups
/// can take. Component figures multiply by the component size, which
/// over-approximates a cycle that lacks a path through all of its members.
fn exceedance(roots: &[String], mut children: impl FnMut(&str) -> Vec<String>, limits: Limits<'_>) -> Audit {
    struct Nodes {
        names: Vec<String>,
        ids: HashMap<String, usize>,
        bytes: usize,
    }
    impl Nodes {
        fn id(&mut self, name: &str) -> std::result::Result<usize, String> {
            if let Some(id) = self.ids.get(name) {
                return Ok(*id);
            }
            if self.names.len() >= MAX_AUDIT_NODES || self.bytes + name.len() > MAX_AUDIT_NAME_BYTES {
                return Err(format!(
                    "type references exceed the audit budget of {MAX_AUDIT_NODES} named types; declare fewer or shorter generic type instantiations"
                ));
            }
            let id = self.names.len();
            self.names.push(name.to_string());
            self.bytes += name.len();
            self.ids.insert(name.to_string(), id);
            Ok(id)
        }
    }

    let mut nodes = Nodes { names: Vec::new(), ids: HashMap::new(), bytes: 0 };
    let mut edges: Vec<Vec<usize>> = Vec::new();
    let mut index: Vec<usize> = Vec::new();
    let mut lowlink: Vec<usize> = Vec::new();
    let mut on_stack: Vec<bool> = Vec::new();
    let mut components: Vec<Vec<usize>> = Vec::new();
    let mut visited = 0usize;
    let mut stack: Vec<usize> = Vec::new();
    let mut calls: Vec<(usize, usize)> = Vec::new();

    for root in roots {
        calls.push((nodes.id(root)?, 0));
        while let Some((current, position)) = calls.last().copied() {
            while edges.len() <= current {
                edges.push(Vec::new());
                index.push(UNVISITED);
                lowlink.push(UNVISITED);
                on_stack.push(false);
            }
            if index[current] == UNVISITED {
                index[current] = visited;
                lowlink[current] = visited;
                visited += 1;
                stack.push(current);
                on_stack[current] = true;
                let mut resolved = Vec::new();
                for reference in children(&nodes.names[current]) {
                    let id = nodes.id(&reference)?;
                    while edges.len() <= id {
                        edges.push(Vec::new());
                        index.push(UNVISITED);
                        lowlink.push(UNVISITED);
                        on_stack.push(false);
                    }
                    resolved.push(id);
                }
                edges[current] = resolved;
                continue;
            }
            if position < edges[current].len() {
                calls.last_mut().expect("a call is present").1 += 1;
                let next = edges[current][position];
                if index[next] == UNVISITED {
                    calls.push((next, 0));
                } else if on_stack[next] {
                    lowlink[current] = lowlink[current].min(index[next]);
                }
            } else {
                calls.pop();
                if let Some(&(parent, _)) = calls.last() {
                    lowlink[parent] = lowlink[parent].min(lowlink[current]);
                }
                if lowlink[current] == index[current] {
                    let mut members = Vec::new();
                    while let Some(member) = stack.pop() {
                        on_stack[member] = false;
                        members.push(member);
                        if member == current {
                            break;
                        }
                    }
                    components.push(members);
                }
            }
        }
    }

    // Tarjan completes a component only after every component it can reach,
    // so creation order is reverse topological and successors are known.
    let mut component_of = vec![usize::MAX; nodes.names.len()];
    for (component, members) in components.iter().enumerate() {
        for &member in members {
            component_of[member] = component;
        }
    }
    let component_edges = |component: usize| {
        components[component]
            .iter()
            .flat_map(|&member| {
                let component_of = &component_of;
                edges[member].iter().map(move |&successor| (member, component_of[successor]))
            })
            .filter(move |(_, target)| *target != component)
    };
    let mut reach = vec![0usize; components.len()];
    let mut onward = vec![usize::MAX; components.len()];
    let mut paths = vec![1u64; components.len()];
    let mut total = 0u64;
    let mut deepest = 0usize;
    let mut widest = 0usize;
    for component in 0..components.len() {
        let mut best = 0usize;
        let mut path_sum = 0u64;
        for (_, target) in component_edges(component) {
            if reach[target] > best {
                best = reach[target];
                onward[component] = target;
            }
            path_sum = path_sum.saturating_add(paths[target]);
        }
        let size = components[component].len();
        // Saturating throughout: a dense graph drives these past `u64`, and a
        // wrapped sum would read as a small graph and admit the walks.
        reach[component] = size.saturating_add(best);
        let per_member = path_sum.saturating_add(1);
        paths[component] = (size as u64).saturating_mul(per_member);
        // Depth and paths cover the entire graph, including imported types.
        // Charge a declaration's whole walk (including imported descendants)
        // only to the module where that walk starts.
        let local_members = components[component].iter().filter(|&&id| split(&nodes.names[id]).0 == limits.owner).count() as u64;
        total = total.saturating_add(local_members.saturating_mul(per_member));
        if reach[component] > reach[deepest] {
            deepest = component;
        }
        if paths[component] > paths[widest] {
            widest = component;
        }
    }

    if !reach.is_empty() && reach[deepest] > limits.depth {
        let mut trail = Vec::new();
        let mut component = deepest;
        while component != usize::MAX && trail.len() < TRAIL_LENGTH {
            // The member visited first is where the chain starts.
            trail.push(nodes.names[*components[component].last().expect("a component is not empty")].clone());
            component = onward[component];
        }
        return Ok(Some(Excess::Depth { length: reach[deepest], trail }));
    }
    if !paths.is_empty() && paths[widest] > limits.paths {
        // The member visited first is where the most paths start.
        let start = nodes.names[*components[widest].last().expect("a component is not empty")].clone();
        return Ok(Some(Excess::Paths { count: paths[widest], start }));
    }
    if total > limits.steps {
        return Ok(Some(Excess::Steps(total)));
    }
    Ok(None)
}

/// A saturated total is reported as a lower bound, never as the exact number
/// `u64::MAX`.
fn counted(total: u64) -> String {
    if total == u64::MAX {
        format!("more than {}", u64::MAX - 1)
    } else {
        total.to_string()
    }
}

fn named_references(ty: &Type, references: &mut Vec<String>) {
    // Field types are parser-bounded, so this walk is too.
    match ty {
        Type::Named(name) => references.push(name.clone()),
        Type::Array(inner, _) | Type::ArrayBound(inner, _) | Type::Ref(inner) | Type::MutRef(inner) => {
            named_references(inner, references)
        }
        Type::Tuple(items) => items.iter().for_each(|item| named_references(item, references)),
        Type::Applied(application) => {
            application.arguments.iter().filter_map(TypeArgument::as_type).for_each(|argument| named_references(argument, references))
        }
        Type::Selection(_)
        | Type::U8
        | Type::U16
        | Type::U32
        | Type::I32
        | Type::U64
        | Type::U128
        | Type::Bool
        | Type::Unit
        | Type::Address
        | Type::Hash => {}
    }
}

fn declaration_name(item: &Item) -> Option<(&str, crate::error::Span)> {
    match item {
        Item::Struct(def) => Some((def.name.as_str(), def.span)),
        Item::Resource(def) => Some((def.name.as_str(), def.span)),
        Item::Enum(def) => Some((def.name.as_str(), def.span)),
        _ => None,
    }
}

/// Field types of the declarations written in the checked module, by name.
/// Checkers that own no resolver, or meet a module the resolver has not
/// registered, can follow references no further than this module.
struct LocalDeclarations<'a> {
    fields: HashMap<&'a str, LocalFields<'a>>,
}

#[derive(Clone, Copy)]
enum LocalFields<'a> {
    Record(&'a [Field]),
    Enum(&'a [EnumVariant]),
}

impl<'a> LocalDeclarations<'a> {
    fn new(module: &'a Module) -> Self {
        let fields = module
            .items
            .iter()
            .filter_map(|item: &Item| match item {
                Item::Struct(def) => Some((def.name.as_str(), LocalFields::Record(&def.fields))),
                Item::Resource(def) => Some((def.name.as_str(), LocalFields::Record(&def.fields))),
                Item::Enum(def) => Some((def.name.as_str(), LocalFields::Enum(&def.variants))),
                _ => None,
            })
            // A repeated name is reported as a duplicate symbol elsewhere.
            .fold(HashMap::new(), |mut fields, entry| {
                fields.entry(entry.0).or_insert(entry.1);
                fields
            });
        Self { fields }
    }

    fn contains(&self, name: &str) -> bool {
        self.fields.contains_key(name)
    }

    /// Adds every named type the declaration holds by value.
    fn references(&self, name: &str, references: &mut Vec<String>) {
        match self.fields.get(name) {
            Some(LocalFields::Record(fields)) => fields.iter().for_each(|field| named_references(&field.ty, references)),
            Some(LocalFields::Enum(variants)) => {
                variants.iter().flat_map(|variant| &variant.fields).for_each(|ty| named_references(ty, references))
            }
            None => {}
        }
    }
}

fn display(module: &Module, node: &str) -> String {
    let (owner, name) = split(node);
    if owner.is_empty() || owner == module.name {
        name.to_string()
    } else {
        format!("{owner}::{name}")
    }
}

impl TypeChecker<'_> {
    /// Rejects a module whose record references exceed a budget that bounds
    /// the recursive type walks, before the first of them runs.
    pub(super) fn check_named_type_nesting(&self, module: &Module) -> Result<()> {
        let roots: Vec<String> = match self.resolver {
            Some(resolver) => resolver.declared_types().map(|(owner, name)| key(owner, name)).collect(),
            None => module.items.iter().filter_map(|item| declaration_name(item).map(|(name, _)| key("", name))).collect(),
        };
        let limits = Limits {
            owner: if self.resolver.is_some() { &module.name } else { "" },
            depth: MAX_NAMED_TYPE_NESTING,
            paths: MAX_NAMED_TYPE_PATHS,
            steps: MAX_NESTED_RECORD_STEPS,
        };
        let locals = LocalDeclarations::new(module);
        let excess = match exceedance(&roots, |node| self.nested_type_references(module, &locals, node), limits) {
            Ok(None) => return Ok(()),
            Ok(Some(excess)) => excess,
            Err(message) => return Err(CompileError::new(message, module.span)),
        };
        let (message, node) = match excess {
            Excess::Depth { length, trail } => {
                let mut shown = trail.iter().map(|node| display(module, node)).collect::<Vec<_>>().join("' -> '");
                if length > trail.len() {
                    shown.push_str("' -> ...");
                }
                let first = trail[0].clone();
                let shown = format!(
                    "type nesting exceeds the compiler limit of {MAX_NAMED_TYPE_NESTING} by-value named types: '{}' reaches {length} through '{}; \
                     declare fewer levels of nested record types",
                    display(module, &first),
                    shown
                );
                (shown, first)
            }
            Excess::Paths { count, start } => (
                format!(
                    "type references exceed the compiler limit of {MAX_NAMED_TYPE_PATHS} nested paths from one record: '{}' has {}; \
                     let fewer records share the same nested records by value",
                    display(module, &start),
                    counted(count)
                ),
                start,
            ),
            Excess::Steps(total) => (
                format!(
                    "type references exceed the compiler limit of {MAX_NESTED_RECORD_STEPS} nested record steps in one module: {}; \
                     declare fewer or shallower nested record types",
                    counted(total)
                ),
                String::new(),
            ),
        };
        let (_, first) = split(&node);
        let span = module
            .items
            .iter()
            .find_map(|item| declaration_name(item).filter(|(name, _)| *name == first).map(|(_, span)| span))
            .unwrap_or(module.span);
        Err(CompileError::new(message, span))
    }

    /// Declaration identities of the named types a declaration holds by value.
    /// A reference the resolver cannot place is followed only while it names a
    /// declaration of the checked module, which is as far as any walk can go.
    fn nested_type_references(&self, module: &Module, locals: &LocalDeclarations, node: &str) -> Vec<String> {
        let (owner, name) = split(node);
        let mut references = Vec::new();
        let mut requester = owner.to_string();
        match self.resolver {
            Some(resolver) => match resolver.resolve_type_binding(owner, name) {
                Some((_, TypeDef::Struct(def))) => def.fields.iter().for_each(|field| named_references(&field.ty, &mut references)),
                Some((_, TypeDef::Resource(def))) => def.fields.iter().for_each(|field| named_references(&field.ty, &mut references)),
                Some((_, TypeDef::Enum(def))) => {
                    def.variants.iter().flat_map(|variant| &variant.fields).for_each(|ty| named_references(ty, &mut references))
                }
                None if owner == module.name => locals.references(name, &mut references),
                None => return Vec::new(),
            },
            None => {
                requester.clear();
                locals.references(name, &mut references);
            }
        }
        let mut resolved = Vec::with_capacity(references.len());
        for reference in references {
            if let Some(identity) = self.resolver.and_then(|resolver| resolver.resolve_type_identity(&requester, &reference)) {
                resolved.push(key(&identity.module, &identity.name));
            } else if requester.is_empty() && locals.contains(&reference) {
                resolved.push(key("", &reference));
            }
        }
        resolved.sort();
        resolved.dedup();
        resolved
    }
}

#[cfg(test)]
mod tests {
    use super::{exceedance, Excess, Limits, MAX_NAMED_TYPE_NESTING, TRAIL_LENGTH};

    fn chain(nodes: &[&str]) -> Vec<String> {
        nodes.iter().map(|name| name.to_string()).collect()
    }

    fn limits(depth: usize, paths: u64, steps: u64) -> Limits<'static> {
        Limits { owner: "", depth, paths, steps }
    }

    fn number(name: &str) -> usize {
        name.parse().expect("numeric name")
    }

    #[test]
    fn admits_chains_at_the_limit_and_rejects_one_level_deeper() {
        let edges = |name: &str| {
            let depth = number(name);
            if depth > 0 {
                vec![(depth - 1).to_string()]
            } else {
                Vec::new()
            }
        };
        // Records 63..0 form a chain of exactly the limit; 64..0 exceed it.
        let at_limit = chain(&[(MAX_NAMED_TYPE_NESTING - 1).to_string().as_str()]);
        assert!(exceedance(&at_limit, edges, limits(MAX_NAMED_TYPE_NESTING, u64::MAX, u64::MAX)).expect("bounded graph").is_none());
        let over = chain(&[MAX_NAMED_TYPE_NESTING.to_string().as_str()]);
        let Excess::Depth { length, trail } = exceedance(&over, edges, limits(MAX_NAMED_TYPE_NESTING, u64::MAX, u64::MAX))
            .expect("bounded graph")
            .expect("the chain is too long")
        else {
            panic!("a deep chain exceeds the depth budget");
        };
        assert_eq!(length, MAX_NAMED_TYPE_NESTING + 1);
        assert_eq!(trail.len(), TRAIL_LENGTH);
        assert_eq!(trail[0], MAX_NAMED_TYPE_NESTING.to_string());
    }

    #[test]
    fn a_long_cycle_is_one_unvisited_chain() {
        let ring = 4096;
        let edges = |name: &str| vec![((number(name) + 1) % ring).to_string()];
        let Excess::Depth { length, trail } = exceedance(&chain(&["0"]), edges, limits(MAX_NAMED_TYPE_NESTING, u64::MAX, u64::MAX))
            .expect("bounded graph")
            .expect("a ring is one chain")
        else {
            panic!("a long ring exceeds the depth budget");
        };
        assert_eq!(length, ring);
        assert_eq!(trail[0], "0");
    }

    #[test]
    fn a_short_cycle_keeps_ordinary_recursive_type_diagnostics() {
        let edges = |name: &str| match name {
            "a" => chain(&["b"]),
            "b" => chain(&["a"]),
            _ => Vec::new(),
        };
        let limits = limits(MAX_NAMED_TYPE_NESTING, 100, 100);
        assert!(exceedance(&chain(&["a"]), edges, limits).expect("bounded graph").is_none());
    }

    #[test]
    fn a_wide_record_is_not_a_deep_record() {
        let leaves: Vec<String> = (0..500).map(|leaf| format!("leaf{leaf}")).collect();
        let edges = |name: &str| if name == "root" { leaves.clone() } else { Vec::new() };
        assert!(exceedance(&chain(&["root"]), edges, limits(MAX_NAMED_TYPE_NESTING, 1000, 2000)).expect("bounded graph").is_none());
    }

    #[test]
    fn sharing_one_subrecord_does_not_sum_branches() {
        let edges = |name: &str| match name {
            "root" => chain(&["left", "right"]),
            "left" | "right" => chain(&["shared"]),
            _ => Vec::new(),
        };
        // root is five visits, each branch two and the leaf one: ten in total.
        let budget = limits(3, 100, 10);
        assert!(exceedance(&chain(&["root"]), edges, budget).expect("bounded graph").is_none());
        assert!(exceedance(&chain(&["root"]), edges, limits(2, 100, 100)).expect("bounded graph").is_some());
        assert!(matches!(exceedance(&chain(&["root"]), edges, limits(3, 100, 9)).expect("bounded graph"), Some(Excess::Steps(10))));
    }

    #[test]
    fn a_dense_diamond_is_bounded_by_paths_not_depth() {
        let layers = 10;
        let edges = |name: &str| {
            let mut parts = name.split('_');
            let depth = number(parts.next().expect("layer"));
            let width = number(parts.next_back().expect("member"));
            if depth + 1 < layers {
                (0..width).map(|member| format!("{}_{}", depth + 1, member)).collect()
            } else {
                Vec::new()
            }
        };
        // Each record of layer L with index k holds the k records of layer
        // L+1 with a smaller index: the first layer alone has 512 downward paths.
        let roots = (0..10).map(|member| format!("0_{member}")).collect::<Vec<_>>();
        let limits = limits(100, 400, u64::MAX);
        let Excess::Paths { count, start } =
            exceedance(&roots, edges, limits).expect("bounded graph").expect("a diamond has many paths")
        else {
            panic!("a dense diamond exceeds the path budget");
        };
        assert!(count > 400);
        assert!(start.starts_with("0_"));
    }

    /// A graph dense enough to drive the path count past `u64` is still the
    /// wide one. The count used to be formed as `1 + sum`, which overflowed
    /// once the sum saturated and then read as a graph without excess.
    #[test]
    fn a_saturated_path_count_is_still_an_excess() {
        let (roots, edges) = layered_graph(20, 20);
        let Excess::Paths { count, start } =
            exceedance(&roots, edges, limits(100, 8_192, u64::MAX)).expect("bounded graph").expect("the layered graph is too wide")
        else {
            panic!("a saturated path count must exceed the path budget");
        };
        assert_eq!(count, u64::MAX);
        // The record named is the first one past the count, found from the
        // leaves up: layer 4 here, with 21 to the 15th paths.
        assert!(start.starts_with("4_"), "{start}");
        // The visit total saturates with it and still exceeds the step budget.
        let (roots, edges) = layered_graph(20, 20);
        assert!(matches!(
            exceedance(&roots, edges, limits(100, u64::MAX, 25_000)).expect("bounded graph"),
            Some(Excess::Steps(u64::MAX))
        ));
    }

    /// Roots and edges of records in layers, each holding every record of the
    /// next layer.
    fn layered_graph(layers: usize, width: usize) -> (Vec<String>, impl Fn(&str) -> Vec<String>) {
        let roots = (0..width).map(|member| format!("0_{member}")).collect::<Vec<_>>();
        let edges = move |name: &str| {
            let (layer, _) = name.split_once('_').expect("layer_member");
            let layer = number(layer);
            if layer + 1 < layers {
                (0..width).map(|next| format!("{}_{}", layer + 1, next)).collect()
            } else {
                Vec::new()
            }
        };
        (roots, edges)
    }

    #[test]
    fn many_deep_chains_are_bounded_by_steps() {
        // A walk from a record visits one node per level below it, so one
        // chain of depth 20 takes 210 visits and forty take 8400.
        let chains = 40;
        let depth = 20;
        let roots = (0..chains).map(|chain| format!("c{chain}_{}", depth - 1)).collect::<Vec<_>>();
        let edges = |name: &str| {
            let (chain, level) = name.split_once('_').expect("chain_level");
            let level = number(level);
            if level > 0 {
                vec![format!("{chain}_{}", level - 1)]
            } else {
                Vec::new()
            }
        };
        let budget = limits(100, u64::MAX, 10_000);
        assert!(exceedance(&roots, edges, budget).expect("bounded graph").is_none());
        let Excess::Steps(total) =
            exceedance(&roots, edges, limits(100, u64::MAX, 8000)).expect("bounded graph").expect("the walks are too long")
        else {
            panic!("many deep chains exceed the step budget");
        };
        assert_eq!(total, 8400);
    }

    #[test]
    fn an_endless_type_reference_graph_is_rejected() {
        let edges = |name: &str| vec![format!("Wrap<{name}>")];
        let error = exceedance(&chain(&["u64"]), edges, limits(100, u64::MAX, u64::MAX)).expect_err("the audit budget is finite");
        assert!(error.contains("audit budget"));
    }

    #[test]
    fn an_unreachable_cycle_behind_a_chain_is_counted_once() {
        let edges = |name: &str| match name {
            "top" => chain(&["a", "b"]),
            "a" => chain(&["b"]),
            "b" => chain(&["a", "leaf"]),
            _ => Vec::new(),
        };
        // top -> {a, b} -> {a, b} -> leaf: two components, sizes 1 and 2.
        let Excess::Depth { length, .. } = exceedance(&chain(&["top"]), edges, limits(3, u64::MAX, u64::MAX))
            .expect("bounded graph")
            .expect("four types on one chain")
        else {
            panic!("the chain is too long");
        };
        assert_eq!(length, 4);
    }

    /// A small diamond named by many signatures: one walk per parameter.
    fn widely_named_diamond() -> String {
        let mut source = String::from("module walks;\n\npub struct N0_0 { v: u64 }\npub struct N0_1 { v: u64 }\n");
        for layer in 1..4 {
            for member in 0..2 {
                source.push_str(&format!("pub struct N{layer}_{member} {{ left: N{}_0, right: N{}_1 }}\n", layer - 1, layer - 1));
            }
        }
        for index in 0..40 {
            source.push_str(&format!("pub fn f{index}(value: N3_0) -> u64 {{\n    return 0;\n}}\n"));
        }
        source
    }

    #[test]
    fn type_checking_rejects_a_module_whose_walks_exceed_the_budget() {
        let module = crate::frontend::parse(&widely_named_diamond(), crate::CURRENT_EDITION).expect("parse");
        let diagnostics = crate::type_walk::with_test_limit(16, || {
            let mut checker = super::TypeChecker::new();
            checker.check_module_diagnostics(&module)
        });
        assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
        assert!(diagnostics[0].message.contains("named-type walks exceed the compiler limit"), "{diagnostics:?}");
    }

    #[test]
    fn a_module_within_the_walk_budget_compiles_unchanged() {
        crate::compile(&widely_named_diamond(), crate::CompileOptions::default()).expect("the walks stay within the budget");
    }

    /// The same layered graph as a module: the audit refuses it before any
    /// walk, with a count that says it stopped counting.
    #[test]
    fn compiling_rejects_a_layered_module_whose_path_count_saturates() {
        let mut source = String::from("module layered;\n\n");
        for member in 0..20 {
            source.push_str(&format!("pub struct N0_{member} {{ v: u64 }}\n"));
        }
        for layer in 1..20 {
            for member in 0..20 {
                let fields = (0..20).map(|next| format!("f{next}: N{}_{}", layer - 1, next)).collect::<Vec<_>>().join(", ");
                source.push_str(&format!("pub struct N{layer}_{member} {{ {fields} }}\n"));
            }
        }
        source.push_str("pub fn f(value: N0_0) -> u64 {\n    return 0;\n}\n");
        let error = crate::compile(&source, crate::CompileOptions::default()).expect_err("the layered graph exceeds the path limit");
        assert!(
            error.message.contains("nested paths from one record: 'N15_0' has more than 18446744073709551614; let fewer records"),
            "{error}"
        );
    }

    #[test]
    fn compiling_rejects_a_module_whose_walks_exceed_the_budget() {
        let error =
            crate::type_walk::with_test_limit(16, || crate::compile(&widely_named_diamond(), crate::CompileOptions::default()))
                .expect_err("the walks exceed the test budget");
        assert!(error.message.contains("named-type walks exceed the compiler limit"), "{error}");
    }
}
