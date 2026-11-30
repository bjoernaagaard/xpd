//! Go package coupling, cycle detection, and surplus/symbol findings from imports and `go.mod`.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use crate::ledger::{FindingPlace, Tree, gix_source::Listing};
use crate::native_code;
use crate::syntax::Root;

use super::go_symbols::{self, GoFileFacts, GoFileRole, GoPackageMeta};
use super::{
    Finding, UntangleKind,
    dependency_cycles::dependency_cycles,
    module_graph::{self, ModuleImportEdge, VolatileEdge},
};

/// Minimum production lines before an unimported internal Go package is flagged as orphaned.
const ORPHANED_MIN_LOC: usize = 10;
/// Minimum production lines for a single-use internal Go package to be flagged.
const SINGLE_USE_MIN_LOC: usize = 20;
/// Maximum production lines for a single-use internal Go package to be flagged.
const SINGLE_USE_MAX_LOC: usize = 300;

pub(super) struct GoFile {
    pub(super) shown: String,
    pub(super) tracked: Option<String>,
    pub(super) lines: usize,
    pub(super) production: bool,
    pub(super) directory: PathBuf,
    pub(super) facts: GoFileFacts,
    imports: Vec<String>,
}

impl GoFile {
    pub(super) fn read(
        shown: String,
        tracked: Option<String>,
        path: &Path,
        text: &str,
        root: &Root,
    ) -> Option<Self> {
        let production = !native_code::is_go_test(path);
        let role = if production {
            GoFileRole::Production
        } else {
            GoFileRole::Test
        };
        let facts = go_symbols::extract_facts(path, text, role, root);
        Some(Self {
            shown,
            tracked,
            lines: text.lines().count(),
            production,
            directory: path.parent()?.to_path_buf(),
            facts,
            imports: native_code::go_imports(&root.root())
                .map(|(_, import_path)| import_path)
                .collect(),
        })
    }

    pub(super) fn key(&self) -> &str {
        self.tracked.as_deref().unwrap_or(&self.shown)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PackageKind {
    Main,
    Internal,
    Public,
}

struct GoPackage {
    directory: PathBuf,
    module_root: PathBuf,
    import_path: String,
    entry: Option<usize>,
    kind: PackageKind,
    has_init: bool,
    has_non_generated_prod: bool,
    prod_loc: usize,
}

struct ResolvedGoEdges {
    prod_packages: BTreeSet<(usize, usize)>,
    all_packages: BTreeSet<(usize, usize)>,
    files: BTreeSet<(usize, usize, bool)>,
}

pub(super) fn package_graph(
    files: &[GoFile],
    tree: Tree<'_>,
    listing: &Listing,
    changes: &HashMap<&str, Vec<usize>>,
) -> (Vec<ModuleImportEdge>, Vec<Finding>) {
    let (packages, by_directory) = build_packages(files, tree, listing);
    let mut packages_per_module: HashMap<&Path, usize> = HashMap::new();
    for package in &packages {
        if package.entry.is_some() {
            *packages_per_module
                .entry(package.module_root.as_path())
                .or_default() += 1;
        }
    }
    let resolved = resolve_edges(files, &packages, &by_directory);

    let mut prod_importers: Vec<Vec<usize>> = vec![Vec::new(); packages.len()];
    let mut all_importers: Vec<Vec<usize>> = vec![Vec::new(); packages.len()];
    let mut prod_imports_count: Vec<usize> = vec![0; packages.len()];
    for &(from, to) in &resolved.prod_packages {
        prod_importers[to].push(from);
        prod_imports_count[from] += 1;
    }
    for &(from, to) in &resolved.all_packages {
        all_importers[to].push(from);
    }

    let mut findings = go_cycle_findings(
        files,
        &packages,
        &by_directory,
        &resolved.prod_packages,
        &resolved.files,
    );
    findings.extend(go_orphaned_package_findings(
        files,
        &packages,
        &all_importers,
        &packages_per_module,
    ));
    findings.extend(go_single_use_package_findings(
        files,
        &packages,
        &prod_importers,
        &all_importers,
        &prod_imports_count,
        &packages_per_module,
    ));

    let package_meta: HashMap<&PathBuf, GoPackageMeta> = packages
        .iter()
        .enumerate()
        .map(|(id, pkg)| {
            (
                &pkg.directory,
                GoPackageMeta {
                    is_internal: pkg.kind == PackageKind::Internal,
                    module_package_count: packages_per_module
                        .get(pkg.module_root.as_path())
                        .copied()
                        .unwrap_or(0),
                    has_importers: !all_importers[id].is_empty(),
                },
            )
        })
        .collect();
    findings.extend(go_symbols::symbol_findings(files, &package_meta));
    findings.extend(go_vague_module_findings(files));

    let edges: Vec<ModuleImportEdge> = resolved
        .files
        .into_iter()
        .map(|(from, to, eager)| ModuleImportEdge { from, to, eager })
        .collect();
    findings.extend(go_volatile_findings(files, &edges, changes));
    (edges, findings)
}

fn go_vague_module_findings(files: &[GoFile]) -> Vec<Finding> {
    files
        .iter()
        .filter(|file| {
            file.production
                && !file.facts.generated_or_vendor
                && crate::discover::conventions::is_vague_module_path(Path::new(&file.shown))
        })
        .map(|file| Finding {
            kind: UntangleKind::VagueModule,
            key: format!("{}\nvague-module", file.key()),
            places: vec![FindingPlace::line(&file.shown, 1)],
            evidence: "This module's name does not say what it holds. Name it after its contents, and split it when the contents have no single name.".to_owned(),
            weight: 1,
        })
        .collect()
}

fn go_volatile_findings(
    files: &[GoFile],
    edges: &[ModuleImportEdge],
    changes: &HashMap<&str, Vec<usize>>,
) -> Vec<Finding> {
    let volatile_input = edges.iter().filter_map(|edge| {
        let caller = &files[edge.from];
        let target = &files[edge.to];
        if !caller.production || caller.facts.generated_or_vendor {
            return None;
        }
        Some(VolatileEdge {
            importer_shown: &caller.shown,
            importer_key: caller.key(),
            importer_tracked: caller.tracked.as_deref()?,
            imported_shown: &target.shown,
            imported_key: target.key(),
            imported_tracked: target.tracked.as_deref()?,
            line: None,
        })
    });
    module_graph::volatile_edges(volatile_input, changes)
}

fn build_packages<'f>(
    files: &'f [GoFile],
    tree: Tree<'_>,
    listing: &Listing,
) -> (Vec<GoPackage>, HashMap<&'f PathBuf, Option<usize>>) {
    let mut module_cache = HashMap::new();
    let mut by_directory = HashMap::new();
    let mut packages = Vec::<GoPackage>::new();
    for (file_id, file) in files.iter().enumerate() {
        let package_id = by_directory.entry(&file.directory).or_insert_with(|| {
            let (root, module) = go_module(&file.directory, tree, listing, &mut module_cache)?;
            let relative = file.directory.strip_prefix(root).ok()?;
            let mut import_path = module.to_owned();
            let mut is_internal = false;
            for part in relative.components() {
                let text = part.as_os_str().to_str()?;
                if text == "internal" {
                    is_internal = true;
                }
                import_path.push('/');
                import_path.push_str(text);
            }
            let id = packages.len();
            packages.push(GoPackage {
                directory: file.directory.clone(),
                module_root: root.to_path_buf(),
                import_path,
                entry: None,
                kind: if is_internal {
                    PackageKind::Internal
                } else {
                    PackageKind::Public
                },
                has_init: false,
                has_non_generated_prod: false,
                prod_loc: 0,
            });
            Some(id)
        });
        if file.production
            && let Some(id) = *package_id
        {
            let pkg = &mut packages[id];
            pkg.entry.get_or_insert(file_id);
            if file.facts.package_name == "main" {
                pkg.kind = PackageKind::Main;
            }
            if file.facts.has_init {
                pkg.has_init = true;
            }
            if !file.facts.generated_or_vendor && !file.facts.build_ignored {
                if !pkg.has_non_generated_prod {
                    pkg.entry = Some(file_id);
                }
                pkg.has_non_generated_prod = true;
                pkg.prod_loc += file.lines;
            }
        }
    }
    (packages, by_directory)
}

fn resolve_edges(
    files: &[GoFile],
    packages: &[GoPackage],
    by_directory: &HashMap<&PathBuf, Option<usize>>,
) -> ResolvedGoEdges {
    let mut by_import_path: HashMap<&str, Vec<usize>> = HashMap::new();
    for (id, package) in packages.iter().enumerate() {
        if package.entry.is_some() {
            by_import_path
                .entry(package.import_path.as_str())
                .or_default()
                .push(id);
        }
    }

    let mut package_edges = BTreeSet::new();
    let mut all_package_edges = BTreeSet::new();
    let mut file_edges = BTreeSet::new();
    for (file_id, file) in files.iter().enumerate() {
        let Some(from) = by_directory[&file.directory] else {
            continue;
        };
        for import in &file.imports {
            let Some(candidates) = by_import_path.get(import.as_str()) else {
                continue;
            };
            let to = match candidates.as_slice() {
                [id] => *id,
                ids => {
                    let Some(id) = ids
                        .iter()
                        .find(|&&id| packages[id].module_root == packages[from].module_root)
                    else {
                        continue;
                    };
                    *id
                }
            };
            if from == to {
                continue;
            }
            all_package_edges.insert((from, to));
            if file.production {
                package_edges.insert((from, to));
            }
            if let Some(entry) = packages[to].entry {
                file_edges.insert((file_id, entry, file.production));
            }
        }
    }
    ResolvedGoEdges {
        prod_packages: package_edges,
        all_packages: all_package_edges,
        files: file_edges,
    }
}

fn go_orphaned_package_findings(
    files: &[GoFile],
    packages: &[GoPackage],
    all_importers: &[Vec<usize>],
    packages_per_module: &HashMap<&Path, usize>,
) -> Vec<Finding> {
    let mut findings = Vec::new();
    for (id, pkg) in packages.iter().enumerate() {
        let module_count = packages_per_module
            .get(pkg.module_root.as_path())
            .copied()
            .unwrap_or(0);
        if module_count < 2
            || pkg.kind != PackageKind::Internal
            || pkg.has_init
            || !pkg.has_non_generated_prod
            || pkg.prod_loc < ORPHANED_MIN_LOC
            || !all_importers[id].is_empty()
        {
            continue;
        }
        let Some(entry_id) = pkg.entry else {
            continue;
        };
        let entry = &files[entry_id];
        findings.push(Finding {
            kind: UntangleKind::OrphanedModule,
            key: entry.key().to_owned(),
            places: vec![FindingPlace::file(&entry.shown)],
            evidence: format!(
                "No surveyed Go file imports internal package `{}` ({} lines).",
                pkg.import_path, pkg.prod_loc
            ),
            weight: pkg.prod_loc,
        });
    }
    findings
}

fn go_single_use_package_findings(
    files: &[GoFile],
    packages: &[GoPackage],
    prod_importers: &[Vec<usize>],
    all_importers: &[Vec<usize>],
    prod_imports_count: &[usize],
    packages_per_module: &HashMap<&Path, usize>,
) -> Vec<Finding> {
    let mut findings = Vec::new();
    for (id, pkg) in packages.iter().enumerate() {
        let module_count = packages_per_module
            .get(pkg.module_root.as_path())
            .copied()
            .unwrap_or(0);
        if module_count < 2
            || pkg.kind != PackageKind::Internal
            || !pkg.has_non_generated_prod
            || pkg.prod_loc < SINGLE_USE_MIN_LOC
            || pkg.prod_loc > SINGLE_USE_MAX_LOC
        {
            continue;
        }
        let [sole_all] = all_importers[id].as_slice() else {
            continue;
        };
        let [sole_prod] = prod_importers[id].as_slice() else {
            continue;
        };
        if sole_all != sole_prod {
            continue;
        }
        let sole = &packages[*sole_prod];
        if !sole.has_non_generated_prod
            || sole.prod_loc + pkg.prod_loc > SINGLE_USE_MAX_LOC
            || prod_imports_count[*sole_prod] >= 5
        {
            continue;
        }
        let (Some(entry_id), Some(sole_entry_id)) = (pkg.entry, sole.entry) else {
            continue;
        };
        let entry = &files[entry_id];
        let sole_entry = &files[sole_entry_id];
        findings.push(Finding {
            kind: UntangleKind::SingleUseModule,
            key: entry.key().to_owned(),
            places: vec![
                FindingPlace::file(&entry.shown),
                FindingPlace::file(&sole_entry.shown),
            ],
            evidence: format!(
                "Only package `{}` imports internal package `{}` ({} lines), so it may belong in its sole caller.",
                sole.import_path, pkg.import_path, pkg.prod_loc
            ),
            weight: pkg.prod_loc,
        });
    }
    findings
}

fn go_cycle_findings(
    files: &[GoFile],
    packages: &[GoPackage],
    by_directory: &HashMap<&PathBuf, Option<usize>>,
    package_edges: &BTreeSet<(usize, usize)>,
    file_edges: &BTreeSet<(usize, usize, bool)>,
) -> Vec<Finding> {
    dependency_cycles(packages.len(), package_edges)
        .into_iter()
        .map(|cycle| {
            let mut names: Vec<_> = cycle
                .iter()
                .map(|&id| packages[id].import_path.as_str())
                .collect();
            names.sort_unstable();
            let members: BTreeSet<_> = cycle.into_iter().collect();
            let mut keys = BTreeSet::new();
            let mut places = BTreeSet::new();
            for &(from, to, eager) in file_edges {
                if eager
                    && by_directory[&files[from].directory].is_some_and(|id| members.contains(&id))
                    && by_directory[&files[to].directory].is_some_and(|id| members.contains(&id))
                {
                    for file in [&files[from], &files[to]] {
                        keys.insert(file.key());
                        places.insert(FindingPlace::file(&file.shown));
                    }
                }
            }
            Finding {
                kind: UntangleKind::ImportCycle,
                key: format!(
                    "go-cycle\n{}",
                    keys.into_iter().collect::<Vec<_>>().join("\n")
                ),
                evidence: format!("Go packages form an import cycle: {}.", names.join(", ")),
                weight: members.len() * 100,
                places: places.into_iter().collect(),
            }
        })
        .collect()
}

fn go_module<'a>(
    directory: &'a Path,
    tree: Tree<'_>,
    listing: &Listing,
    cache: &'a mut HashMap<PathBuf, Option<String>>,
) -> Option<(&'a Path, &'a str)> {
    let root = directory
        .ancestors()
        .take_while(|dir| tree.top.is_none_or(|top| dir.starts_with(top)))
        .find(|dir| {
            cache
                .entry(dir.to_path_buf())
                .or_insert_with(|| {
                    listing
                        .text_at_absolute_path(&dir.join("go.mod"))
                        .map(|text| {
                            text.lines()
                                .find_map(|line| {
                                    let mut words = line.split_whitespace();
                                    (words.next()? == "module")
                                        .then(|| {
                                            words
                                                .next()
                                                .map(|path| path.trim_matches('"').to_owned())
                                        })
                                        .flatten()
                                })
                                .unwrap_or_default()
                        })
                })
                .is_some()
        })?;
    let module = cache.get(root)?.as_deref()?;
    (!module.is_empty()).then_some((root, module))
}
