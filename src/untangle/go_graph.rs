//! Go package coupling from imports and the nearest go.mod in the surveyed tree.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use crate::ledger::{FindingPlace, Tree, gix_source::Listing};
use crate::native_code;
use crate::syntax::Root;

use super::{
    Finding, UntangleKind, dependency_cycles::dependency_cycles, module_graph::ModuleImportEdge,
};

pub(super) struct GoFile {
    pub(super) shown: String,
    pub(super) tracked: Option<String>,
    pub(super) lines: usize,
    pub(super) production: bool,
    directory: PathBuf,
    imports: Vec<String>,
}

impl GoFile {
    pub(super) fn read(
        shown: String,
        tracked: Option<String>,
        path: &Path,
        lines: usize,
        root: &Root,
    ) -> Option<Self> {
        Some(Self {
            shown,
            tracked,
            lines,
            production: !native_code::is_go_test(path),
            directory: path.parent()?.to_path_buf(),
            imports: native_code::go_imports(&root.root())
                .map(|(_, path)| path)
                .collect(),
        })
    }

    pub(super) fn key(&self) -> &str {
        self.tracked.as_deref().unwrap_or(&self.shown)
    }
}

struct GoPackage {
    module_root: PathBuf,
    import_path: String,
    entry: Option<usize>,
}

pub(super) fn package_graph(
    files: &[GoFile],
    tree: Tree<'_>,
    listing: &Listing,
) -> (Vec<ModuleImportEdge>, Vec<Finding>) {
    let mut module_cache = HashMap::new();
    let mut by_directory = HashMap::new();
    let mut packages = Vec::<GoPackage>::new();
    for (file_id, file) in files.iter().enumerate() {
        let package_id = by_directory.entry(&file.directory).or_insert_with(|| {
            let (root, module) = go_module(&file.directory, tree, listing, &mut module_cache)?;
            let mut import_path = module.to_owned();
            for part in file.directory.strip_prefix(root).ok()?.components() {
                import_path.push('/');
                import_path.push_str(part.as_os_str().to_str()?);
            }
            let id = packages.len();
            packages.push(GoPackage {
                module_root: root.to_path_buf(),
                import_path,
                entry: None,
            });
            Some(id)
        });
        if file.production
            && let Some(id) = *package_id
        {
            packages[id].entry.get_or_insert(file_id);
        }
    }
    let mut by_import_path: HashMap<_, Vec<_>> = HashMap::new();
    for (id, package) in packages.iter().enumerate() {
        if package.entry.is_some() {
            by_import_path
                .entry(package.import_path.as_str())
                .or_default()
                .push(id);
        }
    }

    let mut package_edges = BTreeSet::new();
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
            if file.production {
                package_edges.insert((from, to));
            }
            if let Some(entry) = packages[to].entry {
                file_edges.insert((file_id, entry, file.production));
            }
        }
    }
    let findings = go_cycle_findings(files, &packages, &by_directory, &package_edges, &file_edges);
    let edges = file_edges
        .into_iter()
        .map(|(from, to, eager)| ModuleImportEdge { from, to, eager })
        .collect();
    (edges, findings)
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
