//! Project-wide Python symbol reachability, dynamic reference checks, and parameter analysis.

use std::collections::{HashMap, HashSet, VecDeque};

use crate::repo_tree::FindingPlace;
use crate::syntax::Node;

use super::python_facts::{ParsedCall, SurveyedModule, is_init_py};
use super::{Finding, UntangleKind};
use crate::zones::{EntryPoints, Zone};

/// The most statements a helper body may hold for `untangle/single-use-helper` to report it.
const SHALLOW_HELPER_STATEMENTS: usize = 5;

/// Cross-module symbol index counted over all surveyed Python modules.
pub(super) struct ProjectSymbolIndex<'m> {
    modules: &'m [SurveyedModule],
    mentions: HashMap<&'m str, usize>,
    prod_mentions: HashMap<&'m str, usize>,
    test_mentions: HashMap<&'m str, usize>,
    import_mentions: HashMap<&'m str, usize>,
    quoted: HashSet<&'m str>,
    prod_quoted: HashSet<&'m str>,
    test_quoted: HashSet<&'m str>,
    /// How many `def` statements carry each name.
    defined: HashMap<&'m str, usize>,
    /// The calls of each name, with the module of each.
    calls: HashMap<&'m str, Vec<(&'m SurveyedModule, &'m ParsedCall)>>,
}

impl<'m> ProjectSymbolIndex<'m> {
    /// Builds the cross-module mention, definition, and call index for `modules`.
    pub(super) fn new(modules: &'m [SurveyedModule]) -> Self {
        let mut project = Self {
            modules,
            mentions: HashMap::new(),
            prod_mentions: HashMap::new(),
            test_mentions: HashMap::new(),
            import_mentions: HashMap::new(),
            quoted: HashSet::new(),
            prod_quoted: HashSet::new(),
            test_quoted: HashSet::new(),
            defined: HashMap::new(),
            calls: HashMap::new(),
        };
        for module in modules {
            let facts = &module.facts;
            let is_test = facts.zone == Zone::Test;
            for (name, count) in &facts.mentions {
                *project.mentions.entry(name).or_default() += count;
                if is_test {
                    *project.test_mentions.entry(name).or_default() += count;
                } else {
                    *project.prod_mentions.entry(name).or_default() += count;
                }
            }
            for (name, count) in &facts.import_mentions {
                *project.import_mentions.entry(name).or_default() += count;
            }
            project
                .quoted
                .extend(facts.quoted.iter().map(String::as_str));
            if is_test {
                project
                    .test_quoted
                    .extend(facts.quoted.iter().map(String::as_str));
            } else {
                project
                    .prod_quoted
                    .extend(facts.quoted.iter().map(String::as_str));
            }
            for name in &facts.function_names {
                *project.defined.entry(name).or_default() += 1;
            }
            for call in &facts.calls {
                (project.calls.entry(&call.name).or_default()).push((module, call));
            }
        }
        project
    }

    /// Whether another surveyed module references `module` dynamically by dotted name or via
    /// `importlib` with the module's stem.
    pub(super) fn is_dynamically_referenced(&self, idx: usize, module: &SurveyedModule) -> bool {
        let dotted = module.facts.module_name.as_deref();
        let stem = module.file.file_stem().and_then(|part| part.to_str());
        for (other_idx, other) in self.modules.iter().enumerate() {
            if other_idx == idx {
                continue;
            }
            if let Some(name) = dotted
                && other.facts.quoted_modules.contains(name)
            {
                return true;
            }
            let dynamic_loader = other.facts.mentions.contains_key("import_module")
                || other.facts.mentions.contains_key("__import__")
                || other.facts.mentions.contains_key("importlib");
            if dynamic_loader
                && let Some(stem) = stem
                && other.facts.quoted.contains(stem)
            {
                return true;
            }
        }
        false
    }

    /// Each top-level function or class unreachable from any cross-file reference, decorator,
    /// quoted string, `main`, dunder, entry-point callable, module top-level code, or name in a
    /// repository file outside the survey. Catches
    /// self-recursive and mutually recursive dead helpers as well as single-mention definitions.
    pub(super) fn unreferenced(&self, entry_points: &EntryPoints) -> Vec<Finding> {
        let mut findings = Vec::new();
        for module in self.modules {
            let skipped = module.facts.zone == Zone::Test
                || module.facts.zone.is_generated_or_vendor()
                || is_init_py(&module.file);
            if skipped {
                continue;
            }
            let defs = &module.facts.definitions;
            let mut by_name: HashMap<&str, Vec<usize>> = HashMap::new();
            for (idx, definition) in defs.iter().enumerate() {
                by_name
                    .entry(definition.name.as_str())
                    .or_default()
                    .push(idx);
            }
            let mut prod_live = vec![false; defs.len()];
            let mut prod_queue = VecDeque::new();
            let mut direct_test_ref = vec![false; defs.len()];
            for (idx, definition) in defs.iter().enumerate() {
                let name = definition.name.as_str();
                let prod_total = self.prod_mentions.get(name).copied().unwrap_or(0);
                let local_mentions = module.facts.mentions.get(name).copied().unwrap_or(0);
                let mentioned_in_other_prod = prod_total > local_mentions;
                let mentioned_in_tests = self.test_mentions.get(name).copied().unwrap_or(0) > 0
                    || self.test_quoted.contains(name);
                let declared_entry = module
                    .facts
                    .module_name
                    .as_deref()
                    .is_some_and(|dotted| entry_points.is_callable(dotted, name));
                let prod_root = definition.decorated
                    || name == "main"
                    || name.starts_with("__")
                    || declared_entry
                    || entry_points.is_named_outside(name)
                    || self.prod_quoted.contains(name)
                    || module.facts.top_level_mentions.contains(name)
                    || mentioned_in_other_prod;
                if prod_root {
                    prod_live[idx] = true;
                    prod_queue.push_back(idx);
                } else if mentioned_in_tests {
                    direct_test_ref[idx] = true;
                }
            }
            propagate_name_refs(
                defs,
                |def| &def.references,
                &by_name,
                &mut prod_live,
                &mut prod_queue,
            );
            let mut test_live = prod_live.clone();
            let mut test_queue = VecDeque::new();
            for (idx, &is_test_root) in direct_test_ref.iter().enumerate() {
                if is_test_root && !test_live[idx] {
                    test_live[idx] = true;
                    test_queue.push_back(idx);
                }
            }
            propagate_name_refs(
                defs,
                |def| &def.references,
                &by_name,
                &mut test_live,
                &mut test_queue,
            );
            for (idx, definition) in defs.iter().enumerate() {
                if prod_live[idx] {
                    continue;
                }
                let name = definition.name.as_str();
                if !direct_test_ref[idx] && !test_live[idx] {
                    push_symbol_finding(
                        &mut findings,
                        UntangleKind::Unreferenced,
                        &module.shown,
                        definition.line,
                        format!(
                            "No live code path in the surveyed Python files reaches {name}, and no documentation, notebook or Python file outside them names it."
                        ),
                    );
                }
            }
        }
        findings
    }

    /// Top-level production wrapper functions that delegate to one call and have only one caller.
    pub(super) fn single_use_wrappers(&self, entry_points: &EntryPoints) -> Vec<Finding> {
        let mut findings = Vec::new();
        for module in self.modules {
            let skipped = module.facts.zone != Zone::Production || is_init_py(&module.file);
            if skipped {
                continue;
            }
            for definition in &module.facts.definitions {
                let Some(callee) = definition.thin_wrapper_callee.as_deref() else {
                    continue;
                };
                let name = definition.name.as_str();
                let declared_entry = module
                    .facts
                    .module_name
                    .as_deref()
                    .is_some_and(|dotted| entry_points.is_callable(dotted, name));
                if definition.decorated
                    || name == "main"
                    || name.starts_with("__")
                    || declared_entry
                    || entry_points.is_named_outside(name)
                    || self.quoted.contains(name)
                    || module.facts.top_level_mentions.contains(name)
                    || self.defined.get(name).copied().unwrap_or(0) != 1
                {
                    continue;
                }
                let Some(calls) = self.calls.get(name) else {
                    continue;
                };
                let [(caller_mod, caller_call)] = calls.as_slice() else {
                    continue;
                };
                let total_mentions = self.mentions.get(name).copied().unwrap_or(0);
                let import_mentions = self.import_mentions.get(name).copied().unwrap_or(0);
                if total_mentions.saturating_sub(import_mentions) != 2 {
                    continue;
                }
                findings.push(Finding {
                    kind: UntangleKind::SingleUseWrapper,
                    places: vec![
                        FindingPlace::line(&module.shown, definition.line),
                        FindingPlace::line(&caller_mod.shown, caller_call.line),
                    ],
                    evidence: format!(
                        "`{name}` wraps `{callee}` and is called only once ({}:{}). Call `{callee}` there instead, then remove `{name}` only with explicit confirmation (`confirm_delete: true`).",
                        caller_mod.shown, caller_call.line
                    ),
                    symbol: Some(name.to_owned()),
                });
            }
        }
        findings
    }

    /// Unexported top-level production functions of at most [`SHALLOW_HELPER_STATEMENTS`]
    /// statements called from exactly one place in their own module and named nowhere else: not
    /// passed as a callback, not recursive, not decorated, and not named by tests or files outside
    /// the survey.
    pub(super) fn single_use_helpers(&self, entry_points: &EntryPoints) -> Vec<Finding> {
        let mut findings = Vec::new();
        for module in self.modules {
            if module.facts.zone != Zone::Production || is_init_py(&module.file) {
                continue;
            }
            for definition in &module.facts.definitions {
                let Some(statements) = definition.body_statements else {
                    continue;
                };
                let name = definition.name.as_str();
                let declared_entry = module
                    .facts
                    .module_name
                    .as_deref()
                    .is_some_and(|dotted| entry_points.is_callable(dotted, name));
                let excluded = statements > SHALLOW_HELPER_STATEMENTS
                    || definition.decorated
                    || definition.thin_wrapper_callee.is_some()
                    || module.facts.has_dunder_all && module.facts.static_all.is_none()
                    || module.facts.exports(name)
                    || name == "main"
                    || name.starts_with("__")
                    || declared_entry
                    || entry_points.is_named_outside(name)
                    || self.quoted.contains(name)
                    || self.test_mentions.contains_key(name)
                    || module.facts.top_level_mentions.contains(name)
                    || self.defined.get(name).copied().unwrap_or(0) != 1;
                if excluded {
                    continue;
                }
                let Some([(caller_mod, caller_call)]) = self.calls.get(name).map(Vec::as_slice)
                else {
                    continue;
                };
                if !std::ptr::eq(*caller_mod, module) {
                    continue;
                }
                let total_mentions = self.mentions.get(name).copied().unwrap_or(0);
                let import_mentions = self.import_mentions.get(name).copied().unwrap_or(0);
                if total_mentions.saturating_sub(import_mentions) != 2 {
                    continue;
                }
                findings.push(Finding {
                    kind: UntangleKind::SingleUseHelper,
                    places: vec![
                        FindingPlace::line(&module.shown, caller_call.statement_line),
                        FindingPlace::line(&module.shown, definition.line),
                    ],
                    evidence: format!(
                        "`{name}` (line {}) is an unexported {statements}-statement helper, and this statement holds its only call. Inline its body here, then remove `{name}` only with explicit confirmation (`confirm_delete: true`).",
                        definition.line
                    ),
                    symbol: Some(name.to_owned()),
                });
            }
        }
        findings
    }

    /// Public top-level functions or classes defined with the same name in two or more distinct
    /// production modules, excluding conventional entry points, migrations, and route/overload defs.
    pub(super) fn colliding_exports(&self) -> Vec<Finding> {
        const CONVENTIONAL: &[&str] = &[
            "Input",
            "Output",
            "app",
            "cli",
            "downgrade",
            "lifespan",
            "main",
            "register",
            "setup",
            "upgrade",
        ];
        let mut by_name: std::collections::BTreeMap<&str, Vec<(&SurveyedModule, usize)>> =
            std::collections::BTreeMap::new();
        for module in self.modules {
            let is_main = module
                .file
                .file_name()
                .is_some_and(|name| name == "__main__.py");
            if module.facts.zone != Zone::Production
                || is_init_py(&module.file)
                || is_main
                || is_migration_path(&module.shown)
            {
                continue;
            }
            let mut seen_here: HashSet<&str> = HashSet::new();
            for def in &module.facts.definitions {
                let name = def.name.as_str();
                if name.starts_with('_')
                    || def.route_or_overload_decorated
                    || CONVENTIONAL.contains(&name)
                {
                    continue;
                }
                if seen_here.insert(name) {
                    by_name.entry(name).or_default().push((module, def.line));
                }
            }
        }
        let mut findings = Vec::new();
        for (name, mut locs) in by_name {
            if locs.len() < 2 {
                continue;
            }
            locs.sort_by(|(a, la), (b, lb)| (&a.shown, la).cmp(&(&b.shown, lb)));
            let where_list: Vec<String> = locs
                .iter()
                .map(|(m, line)| format!("{}:{line}", m.shown))
                .collect();
            let places = locs
                .iter()
                .map(|(m, line)| FindingPlace::line(&m.shown, *line))
                .collect();
            findings.push(Finding {
                kind: UntangleKind::CollidingExport,
                places,
                evidence: format!(
                    "Public symbol `{name}` is defined in {} production modules ({}). Rename or consolidate to one canonical module.",
                    locs.len(),
                    where_list.join(", ")
                ),
                symbol: Some(name.to_owned()),
            });
        }
        findings
    }

    /// `__init__` parameters stored on `self.<attr>` and never read inside the class hierarchy
    /// or anywhere in the surveyed workspace.
    pub(super) fn unread_init_params(&self, entry_points: &EntryPoints) -> Vec<Finding> {
        let mut external_reads: HashSet<&str> = HashSet::new();
        let mut direct_reads: HashMap<&str, HashSet<&str>> = HashMap::new();
        let mut neighbors: HashMap<&str, Vec<&str>> = HashMap::new();
        for module in self.modules {
            external_reads.extend(module.facts.external_attr_reads.iter().map(String::as_str));
            for (cls, reads) in &module.facts.class_self_reads {
                direct_reads
                    .entry(cls.as_str())
                    .or_default()
                    .extend(reads.iter().map(String::as_str));
            }
            for (cls, bases) in &module.facts.class_bases {
                for base in bases {
                    neighbors
                        .entry(cls.as_str())
                        .or_default()
                        .push(base.as_str());
                    neighbors
                        .entry(base.as_str())
                        .or_default()
                        .push(cls.as_str());
                }
            }
        }
        let mut findings = Vec::new();
        for module in self.modules {
            if module.facts.zone != Zone::Production {
                continue;
            }
            for cand in &module.facts.unread_init_candidates {
                let attr = cand.attr.as_str();
                if external_reads.contains(attr)
                    || self.quoted.contains(attr)
                    || entry_points.is_named_outside(attr)
                    || hierarchy_reads_attr(&cand.class_name, attr, &neighbors, &direct_reads)
                {
                    continue;
                }
                findings.push(Finding {
                    kind: UntangleKind::UnreadInitParam,
                    places: vec![FindingPlace::line(&module.shown, cand.line)],
                    evidence: format!(
                        "`{}.__init__` stores parameter `{}` on `self.{attr}`, but `{attr}` is never read in the class hierarchy or surveyed workspace.",
                        cand.class_name, cand.param
                    ),
                    symbol: Some(cand.attr.clone()),
                });
            }
        }
        findings
    }
}

fn is_migration_path(shown: &str) -> bool {
    let norm = shown.replace('\\', "/");
    norm.split('/')
        .any(|seg| matches!(seg, "migrations" | "versions" | "alembic"))
}

fn hierarchy_reads_attr(
    start: &str,
    attr: &str,
    neighbors: &HashMap<&str, Vec<&str>>,
    direct_reads: &HashMap<&str, HashSet<&str>>,
) -> bool {
    let mut visited: HashSet<&str> = HashSet::new();
    let mut queue = VecDeque::new();
    visited.insert(start);
    queue.push_back(start);
    while let Some(cls) = queue.pop_front() {
        if direct_reads
            .get(cls)
            .is_some_and(|reads| reads.contains(attr))
        {
            return true;
        }
        if let Some(adj) = neighbors.get(cls) {
            for &next in adj {
                if visited.insert(next) {
                    queue.push_back(next);
                }
            }
        }
    }
    false
}

/// Appends a single-symbol line finding (`Unreferenced`).
pub(super) fn push_symbol_finding(
    findings: &mut Vec<Finding>,
    kind: UntangleKind,
    shown: &str,
    line: usize,
    evidence: String,
) {
    findings.push(Finding {
        kind,
        places: vec![FindingPlace::line(shown, line)],
        evidence,
        symbol: None,
    });
}

/// Propagates reachability across definitions indexed by symbol name.
pub(super) fn propagate_name_refs<T>(
    defs: &[T],
    refs_of: impl Fn(&T) -> &HashSet<String>,
    by_name: &HashMap<&str, Vec<usize>>,
    live: &mut [bool],
    queue: &mut VecDeque<usize>,
) {
    while let Some(idx) = queue.pop_front() {
        for reference in refs_of(&defs[idx]) {
            if let Some(targets) = by_name.get(reference.as_str()) {
                for &target in targets {
                    if !live[target] {
                        live[target] = true;
                        queue.push_back(target);
                    }
                }
            }
        }
    }
}

/// Collects identifier, type identifier, and one language-specific extra identifier kind under `node`.
pub(super) fn collect_identifier_refs(
    node: &Node<'_>,
    skip_id: Option<usize>,
    extra_kind: &str,
    out: &mut HashSet<String>,
) {
    for item in node.dfs() {
        if skip_id.is_some_and(|id| item.node_id() == id) {
            continue;
        }
        let kind = item.kind();
        if matches!(kind.as_ref(), "identifier" | "type_identifier") || kind == extra_kind {
            out.insert(item.text().into_owned());
        }
    }
}

/// Identifier counts in production files and in test files.
type ProdAndTestMentions = (HashMap<String, usize>, HashMap<String, usize>);

/// Counts each identifier of `contents`, borrowing the names from it.
fn identifier_counts(contents: &str) -> HashMap<&str, usize> {
    let mut counts = HashMap::new();
    let bytes = contents.as_bytes();
    let mut idx = 0;
    while idx < bytes.len() {
        let b = bytes[idx];
        if b.is_ascii_alphabetic() || b == b'_' || b == b'$' {
            let start = idx;
            idx += 1;
            while idx < bytes.len()
                && (bytes[idx].is_ascii_alphanumeric() || bytes[idx] == b'_' || bytes[idx] == b'$')
            {
                idx += 1;
            }
            *counts.entry(&contents[start..idx]).or_default() += 1;
        } else {
            idx += 1;
        }
    }
    counts
}

/// Adds the counts of `from` into `into`.
fn merge_mentions(mut into: ProdAndTestMentions, from: ProdAndTestMentions) -> ProdAndTestMentions {
    for (target, source) in [(&mut into.0, from.0), (&mut into.1, from.1)] {
        for (name, count) in source {
            *target.entry(name).or_default() += count;
        }
    }
    into
}

/// Counts identifier tokens across repository files outside `surveyed` matching `is_lang`,
/// split into `(prod_mentions, test_mentions)` so subpath scans respect repo-wide callers. The
/// files are read in parallel, from one walk of the repository per process.
pub(super) fn repo_external_mentions(
    tree: crate::repo_tree::Tree<'_>,
    surveyed: &HashSet<&std::path::Path>,
    is_lang: impl Fn(&std::path::Path) -> bool + Sync,
    is_test: impl Fn(&std::path::Path) -> bool + Sync,
) -> ProdAndTestMentions {
    use rayon::prelude::*;
    let Some(root) = tree.top else {
        return (HashMap::new(), HashMap::new());
    };
    let external: Vec<std::path::PathBuf> = (crate::repo_tree::gix_source::walked_repo_files(root)
        .into_iter())
    .filter(|path| {
        is_lang(path)
            && !surveyed.contains(path.as_path())
            && !path
                .strip_prefix(root)
                .is_ok_and(|rel| surveyed.contains(rel))
    })
    .collect();
    external
        .par_iter()
        .filter_map(|path| {
            let contents = std::fs::read_to_string(path).ok()?;
            let counts: HashMap<String, usize> = (identifier_counts(&contents).into_iter())
                .map(|(name, count)| (name.to_owned(), count))
                .collect();
            Some(if is_test(path) {
                (HashMap::new(), counts)
            } else {
                (counts, HashMap::new())
            })
        })
        .reduce(|| (HashMap::new(), HashMap::new()), merge_mentions)
}
