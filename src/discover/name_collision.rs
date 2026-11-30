//! Public names that more than one module defines, which a search for the name cannot tell apart.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use serde::Serialize;

use crate::ledger::python_ast::top_level_definitions;
use crate::ledger::{FindingPlace, LedgerFinding};
use crate::{source, syntax};

use super::Kind;

/// Every public name at the top of a module, with the places that
/// define it, one place per module.
#[derive(Debug, Default)]
pub(super) struct PublicDefinitions {
    places: BTreeMap<String, Vec<FindingPlace>>,
}

/// How many public names a survey read, and how many of them one module alone defines.
#[derive(Debug, Clone, Copy, Serialize)]
pub(super) struct NameCounts {
    pub(super) public_names: usize,
    pub(super) defined_once: usize,
}

impl PublicDefinitions {
    pub(super) fn record(&mut self, name: &str, shown: &str, line: usize) {
        if name.starts_with('_') || matches!(name, "main" | "default") {
            return;
        }
        let places = self.places.entry(name.to_owned()).or_default();
        if places.last().is_none_or(|place| place.path != shown) {
            places.push(FindingPlace::line(shown, line));
        }
    }

    /// Record the public names of the Python file at `path`, shown as `shown`. A test file, an
    /// `__init__.py` and a module that imports hamilton, which names a column after its function,
    /// are left out, and so are `main` and names that start with an underscore.
    pub(super) fn read(&mut self, shown: &str, path: &Path, text: &str) {
        let skipped =
            source::is_test(path) || path.file_name().is_some_and(|name| name == "__init__.py");
        if skipped {
            return;
        }
        let root = syntax::parse(text);
        let module = root.root();
        let imports_hamilton = module.children().any(|item| {
            let words: Vec<_> = item
                .text()
                .split_whitespace()
                .take(2)
                .map(str::to_owned)
                .collect();
            matches!(words.first().map(String::as_str), Some("import" | "from"))
                && words
                    .get(1)
                    .is_some_and(|module| module == "hamilton" || module.starts_with("hamilton."))
        });
        if imports_hamilton {
            return;
        }
        for (definition, _) in top_level_definitions(&module) {
            let Some(name) = definition.field("name") else {
                continue;
            };
            let name = name.text();
            if name.starts_with('_') || name == "main" {
                continue;
            }
            let places = self.places.entry(name.into_owned()).or_default();
            if places.last().is_none_or(|place| place.path != shown) {
                places.push(FindingPlace::line(shown, definition.start_pos().line() + 1));
            }
        }
        let mut value_vars = HashSet::new();
        for item in module.children() {
            if item.kind() != "expression_statement" {
                continue;
            }
            let Some(expr) = item.named_children().next() else {
                continue;
            };
            if expr.kind() != "assignment" {
                continue;
            }
            let Some(left) = expr
                .field("left")
                .filter(|node| node.kind() == "identifier")
            else {
                continue;
            };
            if expr
                .field("right")
                .is_none_or(|right| right.kind() != "identifier")
            {
                value_vars.insert(left.text().into_owned());
            }
        }
        for item in module.children() {
            if item.kind() != "expression_statement" {
                continue;
            }
            let Some(expr) = item.named_children().next() else {
                continue;
            };
            if expr.kind() != "assignment" || expr.field("type").is_some() {
                continue;
            }
            let Some(left) = expr
                .field("left")
                .filter(|node| node.kind() == "identifier")
            else {
                continue;
            };
            let Some(right) = expr
                .field("right")
                .filter(|node| node.kind() == "identifier")
            else {
                continue;
            };
            let alias = left.text();
            let target = right.text();
            if alias.starts_with('_')
                || alias == "main"
                || value_vars.contains(target.as_ref())
                || (is_all_caps(&alias) && is_all_caps(&target))
            {
                continue;
            }
            let places = self.places.entry(alias.into_owned()).or_default();
            if places.last().is_none_or(|place| place.path != shown) {
                places.push(FindingPlace::line(shown, expr.start_pos().line() + 1));
            }
        }
    }

    /// A finding for each name that two or more modules define, and the counts of all names.
    pub(super) fn collisions(self, key_prefix: &str) -> (Vec<LedgerFinding<Kind>>, NameCounts) {
        let counts = NameCounts {
            public_names: self.places.len(),
            defined_once: self
                .places
                .values()
                .filter(|places| places.len() == 1)
                .count(),
        };
        let findings = self
            .places
            .into_iter()
            .filter(|(_, places)| places.len() > 1)
            .map(|(name, places)| {
                let modules = places.len();
                LedgerFinding {
                    kind: Kind::NameCollision,
                    evidence: format!(
                        "The name {name} is defined in {modules} modules, so a search for it finds {modules} definitions."
                    ),
                    key: format!("{key_prefix}{name}"),
                    weight: modules,
                    places,
                }
            })
            .collect();
        (findings, counts)
    }
}

fn is_all_caps(name: &str) -> bool {
    !name.is_empty()
        && name.starts_with(|ch: char| ch.is_ascii_uppercase())
        && name
            .chars()
            .all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit() || ch == '_')
}
