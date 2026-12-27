//! Go imports name directories. Package analysis combines the files in each directory.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use ast_grep_language::{LanguageExt, SupportLang};
use xpd_graph::{
    ExtractContext, FindingKind, FindingPlace, GraphFinding, GraphLanguage, ImportEdge,
    ImportScope, LanguageBackend, ModuleGraphFacts, Zone, dependency_cycles,
};

use crate::{Node, ancestors, definition, facts, identifiers};

pub struct GoBackend;

/// A Go source file and the nearest module boundary in the same workspace snapshot.
pub struct GoWorkspaceModule {
    pub facts: ModuleGraphFacts,
    pub module_root: Option<PathBuf>,
}

impl LanguageBackend for GoBackend {
    fn language(&self) -> GraphLanguage {
        GraphLanguage::Go
    }

    fn supports_path(&self, path: &Path) -> bool {
        path.extension().is_some_and(|ext| ext == "go")
    }

    fn extract_facts(&self, ctx: &ExtractContext<'_>) -> Option<ModuleGraphFacts> {
        self.extract_module(ctx).map(|file| file.facts)
    }
}

impl GoBackend {
    /// Individual files cannot be orphaned independently of their package.
    /// Pass these results to [`analyze_go_workspace`] for package findings.
    pub fn extract_module(&self, ctx: &ExtractContext<'_>) -> Option<GoWorkspaceModule> {
        if !self.supports_path(ctx.absolute) {
            return None;
        }
        let parsed = SupportLang::Go.ast_grep(ctx.text);
        let root = parsed.root();
        let mut result = facts(ctx, self.language(), &root);
        let name = ctx.absolute.file_name()?.to_str()?;
        if !result.zone.is_generated_or_vendor() {
            if name.ends_with("_test.go") {
                result.zone = Zone::Test;
            } else if name.starts_with("mock_")
                || name.ends_with("_string.go")
                || ctx.text.lines().take(10).any(|line| {
                    let line = line.trim();
                    (line.starts_with("//go:build") || line.starts_with("// +build"))
                        && (line.contains("ignore") || line.contains("tools"))
                })
            {
                result.zone = Zone::Generated;
            }
        }
        let module = go_module(ctx);
        if let Some((dir, path)) = &module {
            let relative = ctx.absolute.parent()?.strip_prefix(dir).ok()?;
            let package = Path::new(path).join(relative);
            result.module_name = Some(
                package
                    .to_string_lossy()
                    .trim_end_matches(['/', '\\'])
                    .replace('\\', "/"),
            );
            result.imports = imports(&root, dir, path, result.zone);
        }
        result.suppress_orphan = true;
        collect_symbols(&root, &mut result);
        Some(GoWorkspaceModule {
            facts: result,
            module_root: module.map(|(dir, _)| dir.to_owned()),
        })
    }
}

fn go_module<'a>(ctx: &'a ExtractContext<'_>) -> Option<(&'a Path, String)> {
    let (dir, text) = ancestors(ctx)
        .find_map(|dir| (ctx.read_file)(&dir.join("go.mod")).map(|text| (dir, text)))?;
    let module = text.lines().find_map(|line| {
        let mut words = line.split_whitespace();
        if words.next()? != "module" {
            return None;
        }
        let name = words.next()?.trim_matches(['"', '`']);
        (!name.is_empty()).then(|| name.to_owned())
    })?;
    Some((dir, module))
}

fn imports(root: &Node<'_>, dir: &Path, module: &str, zone: Zone) -> Vec<ImportEdge> {
    root.dfs()
        .filter(|n| n.kind() == "import_spec")
        .filter_map(|spec| {
            let literal = spec.field("path")?;
            let text = literal.text();
            let path = text.trim_matches(['"', '`']);
            let relative = Path::new(path).strip_prefix(module).ok()?;
            if relative
                .components()
                .any(|c| !matches!(c, std::path::Component::Normal(_)))
            {
                return None;
            }
            let bound = spec.field("name").map_or_else(
                || path.rsplit('/').next().unwrap_or(path).to_owned(),
                |alias| alias.text().into_owned(),
            );
            Some(ImportEdge {
                target: dir.join(relative),
                bound,
                name: None,
                line: spec.start_pos().line() + 1,
                scope: if zone == Zone::Test {
                    ImportScope::Deferred
                } else {
                    ImportScope::TopLevel
                },
            })
        })
        .collect()
}

fn collect_symbols(root: &Node<'_>, result: &mut ModuleGraphFacts) {
    let mut directive = false;
    for item in root.named_children() {
        if item.kind() == "comment" {
            let text = item.text();
            if text.starts_with("//go:linkname ") || text.starts_with("//export ") {
                directive = true;
                result
                    .references
                    .top_level_mentions
                    .extend(text.split_whitespace().skip(1).map(str::to_owned));
            }
            continue;
        }
        let decorated = std::mem::take(&mut directive);
        match item.kind().as_ref() {
            "package_clause" => {
                result.entry_points.is_entrypoint =
                    item.named_children().any(|id| id.text() == "main");
            }
            "import_declaration" => {}
            "function_declaration" => {
                let Some(name) = item.field("name") else {
                    continue;
                };
                result
                    .references
                    .function_names
                    .push(name.text().into_owned());
                if name.text() == "init" {
                    result.entry_points.is_entrypoint = true;
                    result
                        .references
                        .top_level_mentions
                        .extend(identifiers(&item, Some(name.node_id())));
                } else {
                    result.definitions.push(definition(
                        &item,
                        &name,
                        decorated,
                        name.text().starts_with(char::is_uppercase),
                    ));
                }
            }
            "type_declaration" => {
                for spec in item
                    .named_children()
                    .filter(|n| matches!(n.kind().as_ref(), "type_alias" | "type_spec"))
                {
                    if let Some(name) = spec.field("name") {
                        result.definitions.push(definition(
                            &spec,
                            &name,
                            decorated,
                            name.text().starts_with(char::is_uppercase),
                        ));
                    }
                }
            }
            _ => result
                .references
                .top_level_mentions
                .extend(identifiers(&item, None)),
        }
    }
    for node in root.dfs() {
        match node.kind().as_ref() {
            "identifier" | "type_identifier" | "field_identifier" => {
                *result
                    .references
                    .mentions
                    .entry(node.text().into_owned())
                    .or_default() += 1;
            }
            "interpreted_string_literal_content" | "raw_string_literal_content" => {
                let text = node.text();
                if !text.is_empty()
                    && text.len() <= 120
                    && text.chars().all(|c| c.is_alphanumeric() || c == '_')
                {
                    result.references.quoted.insert(text.into_owned());
                }
            }
            _ => {}
        }
    }
    result.exports.static_exports = Some(
        result
            .definitions
            .iter()
            .filter(|d| d.is_exported)
            .map(|d| d.name.clone())
            .collect(),
    );
}

struct Package<'a> {
    entry: &'a ModuleGraphFacts,
    name: &'a str,
    root: &'a Path,
    internal: bool,
    entrypoint: bool,
    lines: usize,
    importers: BTreeSet<&'a Path>,
    imports: BTreeMap<usize, BTreeSet<&'a str>>,
}

/// Test imports protect packages from orphan reports but cannot create production cycles.
pub fn analyze_go_workspace(modules: &[GoWorkspaceModule]) -> Vec<GraphFinding> {
    let mut packages = Vec::<Package<'_>>::new();
    let mut index = BTreeMap::new();
    let mut counts = BTreeMap::<&Path, usize>::new();
    for file in modules {
        let facts = &file.facts;
        let (Some(dir), Some(root), Some(name)) = (
            facts.file.parent(),
            file.module_root.as_deref(),
            facts.module_name.as_deref(),
        ) else {
            continue;
        };
        if facts.zone != Zone::Production {
            continue;
        }
        let id = *index.entry(dir).or_insert_with(|| {
            *counts.entry(root).or_default() += 1;
            let internal = dir
                .strip_prefix(root)
                .is_ok_and(|relative| relative.iter().any(|part| part == "internal"));
            packages.push(Package {
                entry: facts,
                name,
                root,
                internal,
                entrypoint: false,
                lines: 0,
                importers: BTreeSet::new(),
                imports: BTreeMap::new(),
            });
            packages.len() - 1
        });
        let pkg = &mut packages[id];
        pkg.lines += facts.loc;
        pkg.entrypoint |= facts.entry_points.is_entrypoint;
        if facts.shown < pkg.entry.shown {
            pkg.entry = facts;
        }
    }

    for module in modules {
        let file = &module.facts;
        let Some(dir) = file.file.parent() else {
            continue;
        };
        let from = index.get(dir).copied();
        for edge in &file.imports {
            let Some(&to) = index.get(edge.target.as_path()) else {
                continue;
            };
            if from == Some(to) || module.module_root.as_deref() != Some(packages[to].root) {
                continue;
            }
            packages[to].importers.insert(dir);
            if let Some(id) = from
                && file.zone == Zone::Production
                && edge.scope == ImportScope::TopLevel
            {
                packages[id]
                    .imports
                    .entry(to)
                    .or_default()
                    .insert(&file.shown);
            }
        }
    }
    let edges = packages
        .iter()
        .enumerate()
        .flat_map(|(from, package)| package.imports.keys().map(move |&to| (from, to)))
        .collect();
    let mut findings = Vec::new();
    for group in dependency_cycles(packages.len(), &edges) {
        let mut names = Vec::new();
        let mut places = BTreeSet::new();
        for &id in &group {
            names.push(packages[id].name);
            for (&to, sources) in &packages[id].imports {
                if group.binary_search(&to).is_ok() {
                    places.extend(sources.iter().copied().map(FindingPlace::file));
                    places.insert(FindingPlace::file(&packages[to].entry.shown));
                }
            }
        }
        names.sort_unstable();
        findings.push(GraphFinding {
            kind: FindingKind::ImportCycle,
            places: places.into_iter().collect(),
            evidence: format!("Go packages form an import cycle: {}.", names.join(", ")),
            symbol: None,
        });
    }
    for (id, pkg) in packages.iter().enumerate() {
        if !pkg.internal || pkg.entrypoint || counts[pkg.root] < 2 {
            continue;
        }
        let name = pkg.name;
        let lines = pkg.lines;
        let place = FindingPlace::file(&pkg.entry.shown);
        if pkg.importers.is_empty() && lines >= 10 {
            findings.push(GraphFinding {
                kind: FindingKind::OrphanedModule,
                places: vec![place],
                evidence: format!(
                    "No surveyed Go file imports internal package `{name}` ({lines} lines)."
                ),
                symbol: None,
            });
        } else if pkg.importers.len() == 1
            && (20..=300).contains(&lines)
            && let Some(sole) = pkg
                .importers
                .first()
                .and_then(|dir| index.get(dir))
                .map(|&i| &packages[i])
            && sole.imports.contains_key(&id)
            && sole.imports.len() < 5
            && sole.lines + lines <= 300
        {
            findings.push(GraphFinding {
                kind: FindingKind::SingleUseModule,
                places: vec![place, FindingPlace::file(&sole.entry.shown)],
                evidence: format!(
                    "Only package `{}` imports internal package `{name}` ({lines} lines), so it may belong in its sole caller.",
                    sole.name
                ),
                symbol: None,
            });
        }
    }
    findings
}
