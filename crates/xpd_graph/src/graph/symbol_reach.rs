//! Workspace symbol reachability, call sites, and class attribute reads.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use crate::{
    EntryPoints, FindingKind, FindingPlace, GraphFinding, GraphLanguage, ModuleGraphFacts,
    SymbolCall, SymbolDefinition, Zone,
};

const SHALLOW_HELPER_STATEMENTS: usize = 5;

/// Aggregates borrowed names once for the surveyed workspace.
pub struct ProjectSymbolIndex<'m> {
    modules: &'m [ModuleGraphFacts],
    mentions: HashMap<&'m str, usize>,
    test_mentions: HashSet<&'m str>,
    import_mentions: HashMap<&'m str, usize>,
    quoted: HashSet<&'m str>,
    quoted_modules: HashMap<&'m str, Vec<usize>>,
    loaded_stems: HashMap<&'m str, Vec<usize>>,
    defined: HashMap<&'m str, usize>,
    calls: HashMap<&'m str, Vec<(&'m ModuleGraphFacts, &'m SymbolCall)>>,
}

impl<'m> ProjectSymbolIndex<'m> {
    pub fn new(modules: &'m [ModuleGraphFacts]) -> Self {
        let mut project = Self {
            modules,
            mentions: HashMap::new(),
            test_mentions: HashSet::new(),
            import_mentions: HashMap::new(),
            quoted: HashSet::new(),
            quoted_modules: HashMap::new(),
            loaded_stems: HashMap::new(),
            defined: HashMap::new(),
            calls: HashMap::new(),
        };
        for (i, module) in modules.iter().enumerate() {
            let refs = &module.references;
            for (name, count) in &refs.mentions {
                *project.mentions.entry(name).or_default() += count;
                if module.zone == Zone::Test {
                    project.test_mentions.insert(name);
                }
            }
            for (name, count) in &refs.import_mentions {
                *project.import_mentions.entry(name).or_default() += count;
            }
            project
                .quoted
                .extend(refs.quoted.iter().map(String::as_str));
            for name in &refs.quoted_modules {
                project.quoted_modules.entry(name).or_default().push(i);
            }
            if ["import_module", "__import__", "importlib"]
                .iter()
                .any(|name| refs.mentions.contains_key(*name))
            {
                for name in &refs.quoted {
                    project.loaded_stems.entry(name).or_default().push(i);
                }
            }
            for name in &refs.function_names {
                *project.defined.entry(name).or_default() += 1;
            }
            for call in &refs.calls {
                project
                    .calls
                    .entry(&call.name)
                    .or_default()
                    .push((module, call));
            }
        }
        project
    }

    /// A module's own quoted name does not count as an external reference.
    pub fn is_dynamically_referenced(&self, idx: usize, module: &ModuleGraphFacts) -> bool {
        let elsewhere = |sources: &Vec<usize>| sources.iter().any(|&source| source != idx);
        module
            .module_name
            .as_deref()
            .and_then(|name| self.quoted_modules.get(name))
            .is_some_and(elsewhere)
            || module
                .file
                .file_stem()
                .and_then(|stem| stem.to_str())
                .and_then(|stem| self.loaded_stems.get(stem))
                .is_some_and(elsewhere)
    }

    fn is_root(
        &self,
        module: &ModuleGraphFacts,
        definition: &SymbolDefinition,
        entry_points: &EntryPoints,
    ) -> bool {
        let name = definition.name.as_str();
        definition.decorated
            || name == "main"
            || name.starts_with("__")
            || module
                .module_name
                .as_deref()
                .is_some_and(|dotted| entry_points.is_callable(dotted, name))
            || entry_points.is_named_outside(name)
            || self.quoted.contains(name)
            || module.references.top_level_mentions.contains(name)
            || (module.language != GraphLanguage::Python && definition.is_exported)
    }

    /// Follow references from all roots, including tests. A dead recursive group cannot mark
    /// itself live, even when each definition is mentioned several times in the same file.
    pub fn unreferenced(&self, entry_points: &EntryPoints) -> Vec<GraphFinding> {
        let mut findings = Vec::new();
        for module in self.modules {
            if module.zone == Zone::Test
                || module.zone.is_generated_or_vendor()
                || module.entry_points.is_init
            {
                continue;
            }
            let defs = &module.definitions;
            let mut by_name: HashMap<&str, Vec<usize>> = HashMap::new();
            let mut live = vec![false; defs.len()];
            let mut queue = VecDeque::new();
            for (i, definition) in defs.iter().enumerate() {
                let name = definition.name.as_str();
                by_name.entry(name).or_default().push(i);
                if self.is_root(module, definition, entry_points)
                    || self.mentions.get(name).copied().unwrap_or(0)
                        > module.references.mentions.get(name).copied().unwrap_or(0)
                {
                    live[i] = true;
                    queue.push_back(i);
                }
            }
            while let Some(i) = queue.pop_front() {
                for reference in &defs[i].references {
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
            for (i, definition) in defs.iter().enumerate() {
                if live[i] {
                    continue;
                }
                let language = module.language.label();
                let name = &definition.name;
                findings.push(GraphFinding {
                    kind: FindingKind::Unreferenced,
                    places: vec![FindingPlace::line(&module.shown, definition.line)],
                    evidence: format!("No live code path in the surveyed {language} files reaches {name}, and no documentation, notebook or {language} file outside them names it."),
                    symbol: None,
                });
            }
        }
        findings
    }

    /// A single definition and call must account for every non-import mention.
    fn sole_call(
        &self,
        module: &ModuleGraphFacts,
        definition: &SymbolDefinition,
        entry_points: &EntryPoints,
    ) -> Option<(&'m ModuleGraphFacts, &'m SymbolCall)> {
        let name = definition.name.as_str();
        let [call] = self.calls.get(name)?.as_slice() else {
            return None;
        };
        let total = self.mentions.get(name).copied().unwrap_or(0);
        let imports = self.import_mentions.get(name).copied().unwrap_or(0);
        (total.saturating_sub(imports) == 2
            && self.defined.get(name) == Some(&1)
            && !self.is_root(module, definition, entry_points))
        .then_some(*call)
    }

    /// Top-level production wrapper functions that delegate to one call and have only one caller.
    pub fn single_use_wrappers(&self, entry_points: &EntryPoints) -> Vec<GraphFinding> {
        let mut findings = Vec::new();
        for module in self.modules {
            if module.zone != Zone::Production || module.entry_points.is_init {
                continue;
            }
            for definition in &module.definitions {
                let Some(callee) = definition.thin_wrapper_callee.as_deref() else {
                    continue;
                };
                let name = definition.name.as_str();
                let Some((caller_mod, caller_call)) =
                    self.sole_call(module, definition, entry_points)
                else {
                    continue;
                };
                findings.push(GraphFinding {
                    kind: FindingKind::SingleUseWrapper,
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

    /// Unexported top-level production functions of at most five
    /// statements called from exactly one place in their own module and named nowhere else: not
    /// passed as a callback, not recursive, not decorated, and not named by tests or files outside
    /// the survey.
    pub fn single_use_helpers(&self, entry_points: &EntryPoints) -> Vec<GraphFinding> {
        let mut findings = Vec::new();
        for module in self.modules {
            if module.zone != Zone::Production || module.entry_points.is_init {
                continue;
            }
            for definition in &module.definitions {
                let Some(statements) = definition.body_statements else {
                    continue;
                };
                let name = definition.name.as_str();
                if statements > SHALLOW_HELPER_STATEMENTS
                    || definition.thin_wrapper_callee.is_some()
                    || definition.is_exported
                    || module.exports.has_explicit_all && module.exports.static_exports.is_none()
                    || module.exports.exports(name)
                    || self.test_mentions.contains(name)
                {
                    continue;
                }
                let Some((caller_mod, caller_call)) =
                    self.sole_call(module, definition, entry_points)
                else {
                    continue;
                };
                if !std::ptr::eq(caller_mod, module) {
                    continue;
                }
                findings.push(GraphFinding {
                    kind: FindingKind::SingleUseHelper,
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
    pub fn colliding_exports(&self) -> Vec<GraphFinding> {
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
        let mut by_name: BTreeMap<&str, Vec<(&ModuleGraphFacts, usize)>> = BTreeMap::new();
        for module in self.modules {
            let is_main = module
                .file
                .file_name()
                .is_some_and(|name| name == "__main__.py");
            if module.zone != Zone::Production
                || module.entry_points.is_init
                || is_main
                || is_migration_path(&module.shown)
            {
                continue;
            }
            let mut seen_here: HashSet<&str> = HashSet::new();
            for def in &module.definitions {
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
            findings.push(GraphFinding {
                kind: FindingKind::CollidingExport,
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
    pub fn unread_init_params(&self, entry_points: &EntryPoints) -> Vec<GraphFinding> {
        let mut external_reads: HashSet<&str> = HashSet::new();
        let mut direct_reads: HashMap<&str, HashSet<&str>> = HashMap::new();
        let mut neighbors: HashMap<&str, Vec<&str>> = HashMap::new();
        for module in self.modules {
            external_reads.extend(
                module
                    .references
                    .external_attr_reads
                    .iter()
                    .map(String::as_str),
            );
            for (cls, reads) in &module.references.class_self_reads {
                direct_reads
                    .entry(cls.as_str())
                    .or_default()
                    .extend(reads.iter().map(String::as_str));
            }
            for (cls, bases) in &module.references.class_bases {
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
            if module.zone != Zone::Production {
                continue;
            }
            for cand in &module.unread_init_candidates {
                let attr = cand.attr.as_str();
                if external_reads.contains(attr)
                    || self.quoted.contains(attr)
                    || entry_points.is_named_outside(attr)
                    || hierarchy_reads_attr(&cand.class_name, attr, &neighbors, &direct_reads)
                {
                    continue;
                }
                findings.push(GraphFinding {
                    kind: FindingKind::UnreadInitParam,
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
