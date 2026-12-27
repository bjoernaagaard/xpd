//! Project-declared API equivalents, checked without importing the project.

use std::collections::{BTreeMap, HashSet};
use std::path::{Component, Path, PathBuf};

use super::{AnalyzerLocation, Parsed, RustAnalyzerSink, active_pack_rules};
use crate::imports;
use crate::python_ast::{imports_of, resolved_name};
use crate::zones::{Zone, classify_file_zone};

/// The dotted names that the file at `path` can have, the likeliest first. A source folder settles
/// the name. Elsewhere, both the project folder and the outermost `__init__.py` can start a package.
fn project_module_names(path: &Path) -> Vec<String> {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let path = &normalized_path(&absolute);
    let regular = imports::module_name(path, Path::is_file);
    let manifest = path
        .parent()
        .and_then(crate::package_check::nearest_pyproject);
    let project = manifest.as_deref().and_then(Path::parent);
    let Some((project, relative)) =
        project.and_then(|project| Some((project, path.strip_prefix(project).ok()?)))
    else {
        return regular.into_iter().collect();
    };
    let in_source = imports::SOURCE_DIRS.iter().find_map(|dir| {
        let module = relative.strip_prefix(dir).ok()?;
        (!project.join(dir).join("__init__.py").is_file()).then_some(module)
    });
    match in_source {
        Some(module) => imports::relative_module_name(module).into_iter().collect(),
        None => imports::relative_module_name(relative)
            .into_iter()
            .chain(regular)
            .collect(),
    }
}

fn within(name: &str, module: &str) -> bool {
    name == module
        || name
            .strip_prefix(module)
            .is_some_and(|tail| tail.starts_with('.'))
}

pub(super) fn check(
    sink: &mut RustAnalyzerSink<'_>,
    parsed: &Parsed<'_>,
    mapping: &BTreeMap<String, String>,
) {
    let file = sink.file;
    if mapping.is_empty() || classify_file_zone(file.path) != Zone::Production {
        return;
    }
    let Some((pack, rules)) = active_pack_rules(sink.catalog, "python") else {
        return;
    };
    let Some(&rule) = rules
        .get("canonical-api")
        .filter(|rule| rule.runs_on(file.path))
    else {
        return;
    };
    let names = project_module_names(file.disk.unwrap_or(file.path));
    let index = parsed.index();
    for (external, canonical) in mapping {
        let Some((owner, _)) = canonical.rsplit_once('.') else {
            continue;
        };
        let package = owner.split('.').next().unwrap_or(owner);
        let Some(module) = names.iter().find(|name| within(name, package)) else {
            continue;
        };
        if module == owner || (owner != package && within(module, owner)) {
            continue;
        }

        let mut modules = HashSet::new();
        let direct = index.import_nodes.iter().find(|node| {
            imports_of(node).into_iter().any(|(bound, name)| {
                if name == *external {
                    return true;
                }
                if within(external, &name) {
                    modules.insert(bound);
                }
                false
            })
        });
        let usage = direct.or_else(|| {
            let (_, leaf) = external.rsplit_once('.')?;
            index.occurrences(leaf).iter().find(|node| {
                node.parent().is_some_and(|attr| {
                    attr.kind() == "attribute"
                        && crate::python_ast::root_name(&attr)
                            .is_some_and(|head| modules.contains(&head))
                        && resolved_name(&attr).as_ref() == Some(external)
                })
            })
        });
        if let Some(node) = usage {
            let message = format!(
                "Use `{canonical}` instead of `{external}`. Adapt calls to the project's API."
            );
            sink.push_with_fix(
                pack,
                rule,
                AnalyzerLocation {
                    lines: &[node.start_pos().line() + 1],
                    primary_span: crate::names::statement_around(node.clone()).map(|s| s.range()),
                },
                message,
                None,
                rule.fix_plan.clone(),
            );
        }
    }
}

fn normalized_path(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            part => normalized.push(part),
        }
    }
    normalized
}
