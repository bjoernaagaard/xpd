//! Project-declared API equivalents, checked without importing the project.

use std::collections::{BTreeMap, HashSet};

use super::{AnalyzerLocation, Parsed, RustAnalyzerSink, active_pack_rules};
use crate::python_ast::{imports_of, resolved_name};
use crate::zones::{Zone, classify_file_zone};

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
    let Some(module) =
        crate::imports::module_name(file.disk.unwrap_or(file.path), std::path::Path::is_file)
    else {
        return;
    };
    let index = parsed.index();
    for (external, canonical) in mapping {
        let Some((owner, _)) = canonical.rsplit_once('.') else {
            continue;
        };
        let package = owner.split('.').next().unwrap_or(owner);
        let implementation = module == owner || (owner != package && within(&module, owner));
        if !within(&module, package) || implementation {
            continue;
        }

        // Direct imports are evidence even if the binding is never called. For module
        // imports, resolve only occurrences of the configured leaf in their lexical scope.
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
                    primary_span: Some(node.range()),
                },
                message,
                None,
                rule.fix_plan.clone(),
            );
        }
    }
}
