//! Strongly connected components in a directed module dependency graph.

use std::collections::{BTreeMap, BTreeSet};

/// Returns groups of two or more modules connected by a dependency cycle.
pub(super) fn dependency_cycles(
    node_count: usize,
    edges: &BTreeSet<(usize, usize)>,
) -> Vec<Vec<usize>> {
    let mut adj: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for &(from, to) in edges {
        adj.entry(from).or_default().push(to);
    }
    let mut state = TarjanState {
        index: 0,
        indices: vec![None; node_count],
        lowlink: vec![0; node_count],
        on_stack: vec![false; node_count],
        stack: Vec::new(),
        sccs: Vec::new(),
    };
    for node in 0..node_count {
        if state.indices[node].is_none() {
            tarjan_visit(node, &adj, &mut state);
        }
    }
    state.sccs
}

struct TarjanState {
    index: usize,
    indices: Vec<Option<usize>>,
    lowlink: Vec<usize>,
    on_stack: Vec<bool>,
    stack: Vec<usize>,
    sccs: Vec<Vec<usize>>,
}

fn tarjan_visit(node: usize, adj: &BTreeMap<usize, Vec<usize>>, state: &mut TarjanState) {
    state.indices[node] = Some(state.index);
    state.lowlink[node] = state.index;
    state.index += 1;
    state.stack.push(node);
    state.on_stack[node] = true;

    if let Some(neighbors) = adj.get(&node) {
        for &next in neighbors {
            if state.indices[next].is_none() {
                tarjan_visit(next, adj, state);
                state.lowlink[node] = state.lowlink[node].min(state.lowlink[next]);
            } else if state.on_stack[next] {
                state.lowlink[node] =
                    state.lowlink[node].min(state.indices[next].expect("visited node has index"));
            }
        }
    }

    if state.lowlink[node] == state.indices[node].expect("node has index") {
        let mut component = Vec::new();
        while let Some(member) = state.stack.pop() {
            state.on_stack[member] = false;
            component.push(member);
            if member == node {
                break;
            }
        }
        if component.len() > 1 {
            component.sort_unstable();
            state.sccs.push(component);
        }
    }
}
