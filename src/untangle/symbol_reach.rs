//! Project-wide Python symbol reachability, dynamic reference checks, and parameter analysis.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};

use crate::ledger::FindingPlace;
use crate::syntax::Node;

use super::python_facts::{FunctionParameter, ParsedCall, SurveyedModule, is_init_py};
use super::zones::{EntryPoints, Zone};
use super::{Finding, UntangleKind};

/// The fewest calls of a function before one caller's argument is called a special case.
const CALLS_FOR_ONE_CALLER: usize = 3;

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
                if direct_test_ref[idx] {
                    push_symbol_finding(
                        &mut findings,
                        UntangleKind::TestOnlyHelper,
                        module.key(),
                        &module.shown,
                        name,
                        definition.line,
                        format!("Production definition {name} is only referenced by test files."),
                    );
                } else if !test_live[idx] {
                    push_symbol_finding(
                        &mut findings,
                        UntangleKind::Unreferenced,
                        module.key(),
                        &module.shown,
                        name,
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

    /// The parameters that every call gives the same value, and the ones that one call alone
    /// passes. Only a function whose every use is a call that can be matched is judged.
    pub(super) fn parameters(&self) -> Vec<Finding> {
        let mut findings = Vec::new();
        for module in self.modules {
            for definition in &module.facts.definitions {
                let Some(parameters) = &definition.parameters else {
                    continue;
                };
                let name = definition.name.as_str();
                let calls = self.calls.get(name).map_or(&[][..], Vec::as_slice);
                let mentions = self.mentions.get(name).copied().unwrap_or(0);
                let imported = self.import_mentions.get(name).copied().unwrap_or(0);
                let only_called = self.defined.get(name) == Some(&1)
                    && mentions == 1 + imported + calls.len()
                    && !self.quoted.contains(name);
                if !only_called || calls.len() < 2 {
                    continue;
                }
                let Some(passed) = passed_arguments(parameters, calls) else {
                    continue;
                };
                let at = FindingPlace::line(&module.shown, definition.line);
                for (parameter, values) in parameters.iter().zip(&passed) {
                    let count = calls.len();
                    let parameter_name = &parameter.name;
                    let key = format!("{}\n{name}\n{parameter_name}", module.key());
                    if values.is_empty() && parameter.default {
                        findings.push(Finding {
                            kind: UntangleKind::ConstantParameter,
                            key: key.clone(),
                            places: vec![at.clone()],
                            evidence: format!(
                                "None of the {count} calls of {name} passes {parameter_name}, so it always has its default."
                            ),
                            weight: count,
                        });
                    } else if values.len() == count
                        && let Some(value) = &values[0].1
                        && values
                            .iter()
                            .all(|(_, other)| other.as_ref() == Some(value))
                    {
                        findings.push(Finding {
                            kind: UntangleKind::ConstantParameter,
                            key: key.clone(),
                            places: vec![at.clone()],
                            evidence: format!(
                                "Each of the {count} calls of {name} passes {parameter_name}={value}."
                            ),
                            weight: count,
                        });
                    } else if values.len() == 1
                        && parameter.default
                        && count >= CALLS_FOR_ONE_CALLER
                    {
                        let (module, call) = calls[values[0].0];
                        findings.push(Finding {
                            kind: UntangleKind::OneCallerParameter,
                            key: key.clone(),
                            places: vec![at.clone(), FindingPlace::line(&module.shown, call.line)],
                            evidence: format!(
                                "One of the {count} calls of {name} passes {parameter_name}, and the others leave it at its default."
                            ),
                            weight: count,
                        });
                    }
                }
            }
        }
        findings
    }
}

/// One call that passes a parameter: the index of the call, and the literal it passes.
type PassedArg = (usize, Option<String>);

/// Appends a single-symbol line finding (`TestOnlyHelper` or `Unreferenced`).
pub(super) fn push_symbol_finding(
    findings: &mut Vec<Finding>,
    kind: UntangleKind,
    module_key: &str,
    shown: &str,
    name: &str,
    line: usize,
    evidence: String,
) {
    findings.push(Finding {
        kind,
        key: format!("{module_key}\n{name}"),
        places: vec![FindingPlace::line(shown, line)],
        evidence,
        weight: 1,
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
    tree: crate::ledger::Tree<'_>,
    surveyed: &HashSet<&std::path::Path>,
    is_lang: impl Fn(&std::path::Path) -> bool + Sync,
    is_test: impl Fn(&std::path::Path) -> bool + Sync,
) -> ProdAndTestMentions {
    use rayon::prelude::*;
    let Some(root) = tree.top else {
        return (HashMap::new(), HashMap::new());
    };
    let external: Vec<std::path::PathBuf> = (crate::ledger::gix_source::walked_repo_files(root)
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

/// For each parameter, the calls that pass it. `None` when a call cannot be matched to the parameters.
fn passed_arguments(
    parameters: &[FunctionParameter],
    calls: &[(&SurveyedModule, &ParsedCall)],
) -> Option<Vec<Vec<PassedArg>>> {
    let mut passed = vec![Vec::new(); parameters.len()];
    let positional = parameters.iter().filter(|p| p.positional).count();
    let names: BTreeSet<&str> = parameters.iter().map(|p| p.name.as_str()).collect();
    for (nth, (_, call)) in calls.iter().enumerate() {
        let fits = !call.splat
            && call.positional.len() <= positional
            && (call.keywords.iter()).all(|(name, _)| names.contains(name.as_str()));
        if !fits {
            return None;
        }
        for (slot, value) in call.positional.iter().enumerate() {
            passed[slot].push((nth, value.clone()));
        }
        for (name, value) in &call.keywords {
            let slot = parameters.iter().position(|p| p.name == *name)?;
            passed[slot].push((nth, value.clone()));
        }
    }
    Some(passed)
}
