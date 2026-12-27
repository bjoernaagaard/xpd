//! `untangle/package-cycle`: sibling subpackages that import one another in any import scope.

use std::collections::{BTreeMap, BTreeSet};

use super::{ModuleImportGraph, dependency_cycles};
use crate::{FindingKind, FindingPlace, GraphFinding, Zone};

/// The direct children of one package as graph nodes, and which child each surveyed module
/// belongs to.
struct Children {
    names: Vec<String>,
    member_of: Vec<Option<usize>>,
}

impl ModuleImportGraph<'_> {
    /// Each package's direct children (subpackages and flat modules, never the package's own
    /// `__init__.py`) that import one another in a circle, counting deferred and `TYPE_CHECKING`
    /// imports. Circles of flat modules only are left to `import-cycle`.
    pub fn package_cycles(&self) -> Vec<GraphFinding> {
        let modules = self.modules;
        let names: Vec<Option<&str>> = modules
            .iter()
            .map(|module| {
                matches!(module.zone, Zone::Production | Zone::Script)
                    .then_some(module.module_name.as_deref())
                    .flatten()
            })
            .collect();
        let packages: BTreeSet<&str> = modules
            .iter()
            .zip(&names)
            .filter(|(module, _)| module.entry_points.is_init)
            .filter_map(|(_, name)| *name)
            .collect();

        let mut findings = Vec::new();
        for &package in &packages {
            let children = children_of(package, &names);
            let mut edges: BTreeSet<(usize, usize)> = BTreeSet::new();
            for (from, member) in children.member_of.iter().enumerate() {
                let Some(from_child) = *member else { continue };
                for &to in self.import_lines(from).keys() {
                    if let Some(to_child) = children.member_of[to]
                        && to_child != from_child
                    {
                        edges.insert((from_child, to_child));
                    }
                }
            }
            for component in dependency_cycles(children.names.len(), &edges) {
                if component
                    .iter()
                    .any(|&child| packages.contains(children.names[child].as_str()))
                {
                    findings.extend(cycle_finding(self, &children, component));
                }
            }
        }
        findings
    }
}

/// Groups the surveyed modules under `package` by its direct child that holds them.
fn children_of(package: &str, names: &[Option<&str>]) -> Children {
    let child_of = |name: &str| -> Option<String> {
        let rest = name.strip_prefix(package)?.strip_prefix('.')?;
        let first = rest.split('.').next()?;
        Some(format!("{package}.{first}"))
    };
    let mut children = Children {
        names: Vec::new(),
        member_of: vec![None; names.len()],
    };
    let mut index: BTreeMap<String, usize> = BTreeMap::new();
    for (nth, name) in names.iter().enumerate() {
        let Some(child) = name.and_then(child_of) else {
            continue;
        };
        let next = index.len();
        let slot = *index.entry(child.clone()).or_insert_with(|| {
            children.names.push(child);
            next
        });
        children.member_of[nth] = Some(slot);
    }
    children
}

/// One finding for a circle of children, anchored on the first import into the circle from its
/// alphabetically first member, with one witness import per member.
fn cycle_finding(
    graph: &ModuleImportGraph<'_>,
    children: &Children,
    mut members: Vec<usize>,
) -> Option<GraphFinding> {
    let modules = graph.modules();
    members.sort_by(|&a, &b| children.names[a].cmp(&children.names[b]));
    let witness = |member: usize| -> Option<(FindingPlace, String)> {
        let mut files: Vec<usize> = (0..modules.len())
            .filter(|&nth| children.member_of[nth] == Some(member))
            .collect();
        files.sort_by(|&a, &b| modules[a].shown.cmp(&modules[b].shown));
        files.into_iter().find_map(|nth| {
            let (target, line) = graph
                .import_lines(nth)
                .iter()
                .filter(|(to, _)| {
                    children.member_of[**to]
                        .is_some_and(|child| child != member && members.contains(&child))
                })
                .min_by_key(|(_, line)| **line)?;
            let target_child = &children.names[children.member_of[*target]?];
            Some((
                FindingPlace::line(&modules[nth].shown, *line),
                format!("{}:{line} imports {target_child}", modules[nth].shown),
            ))
        })
    };
    let witnesses: Vec<(FindingPlace, String)> = members
        .iter()
        .filter_map(|&member| witness(member))
        .collect();
    if witnesses.is_empty() {
        return None;
    }
    let member_names: Vec<&str> = members
        .iter()
        .map(|&member| children.names[member].as_str())
        .collect();
    let evidence = format!(
        "Packages {} import one another in a circle, counting imports inside functions and TYPE_CHECKING blocks, so none of them can change alone: {}.",
        member_names.join(", "),
        witnesses
            .iter()
            .map(|(_, text)| text.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    );
    Some(GraphFinding {
        kind: FindingKind::PackageCycle,
        places: witnesses.into_iter().map(|(place, _)| place).collect(),
        evidence,
        symbol: None,
    })
}
