//! `op: importMove`, which takes names from another module.

use std::collections::{BTreeMap, BTreeSet};

use ruff_diagnostics::Edit;
use serde::Deserialize;
use xpd_python::{PyNode, SynField, SynKind};

use crate::build::StmtEditor;

/// Where the names of an import come from now. A name that nothing here covers stays.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ImportMoveSpec {
    /// Only an import from this module changes.
    #[serde(default)]
    pub from_module: Option<String>,
    /// The new module of each name.
    #[serde(default)]
    pub symbol_map: BTreeMap<String, String>,
    #[serde(default)]
    pub default_module: Option<String>,
    /// The new name of each name. The file keeps the old one as an alias.
    #[serde(default)]
    pub rename_symbol: BTreeMap<String, String>,
    #[serde(default)]
    pub to_parent_module: bool,
}

/// One name of an import statement.
struct Imported<'t> {
    name: &'t str,
    alias: Option<&'t str>,
}

impl<'t> Imported<'t> {
    fn of(node: PyNode<'t>) -> Option<Self> {
        match node.kind() {
            SynKind::AliasedImport => Some(Self {
                name: node.field(SynField::Name)?.text(),
                alias: Some(node.field(SynField::Alias)?.text()),
            }),
            SynKind::DottedName => Some(Self {
                name: node.text(),
                alias: None,
            }),
            _ => None,
        }
    }
}

fn written(name: &str, alias: Option<&str>) -> String {
    alias.map_or_else(|| name.to_owned(), |alias| format!("{name} as {alias}"))
}

fn parent_module(module: &str) -> Option<&str> {
    module.rsplit_once('.').map(|(parent, _)| parent)
}

/// Texts without repeats, in the order in which they came.
#[derive(Default)]
struct Names(Vec<String>);

impl Names {
    fn add(&mut self, name: String) {
        if !self.0.contains(&name) {
            self.0.push(name);
        }
    }
}

/// The other statements of the kind of `statement` in its block.
fn siblings(statement: PyNode<'_>) -> impl Iterator<Item = PyNode<'_>> {
    (statement.parent().into_iter())
        .flat_map(PyNode::named_children)
        .filter(move |other| other.kind() == statement.kind() && *other != statement)
}

/// Writes `lines` over `statement`, or takes it out when there is none.
fn write(statement: PyNode<'_>, lines: &[String]) -> Option<Vec<Edit>> {
    let editor = StmtEditor::new(statement)?;
    if lines.is_empty() {
        return Some(vec![editor.remove()]);
    }
    let code = lines.join("\n");
    (code != statement.text()).then(|| vec![editor.replace(&code)])
}

impl ImportMoveSpec {
    /// The edits of the import that `matched` is or belongs to. `None` when nothing in it moves,
    /// or a comment inside it would be lost.
    pub fn edits(&self, matched: PyNode<'_>) -> Option<Vec<Edit>> {
        let statement = (std::iter::once(matched).chain(matched.ancestors())).find(|node| {
            matches!(
                node.kind(),
                SynKind::ImportStatement | SynKind::ImportFromStatement
            )
        })?;
        let is_fixed =
            |node: PyNode<'_>| matches!(node.kind(), SynKind::Comment | SynKind::WildcardImport);
        let source = statement.source();
        let line = &source[..statement.range().start];
        let starts_line = line.rsplit('\n').next()?.trim().is_empty();
        if !starts_line || statement.dfs().any(is_fixed) {
            return None;
        }
        if statement.kind() == SynKind::ImportStatement {
            self.move_modules(statement)
        } else {
            self.move_names(statement)
        }
    }

    /// The module that `name` of `module` comes from now.
    fn new_module<'a>(&'a self, module: &'a str, name: &str) -> Option<&'a str> {
        let parent = self.to_parent_module.then(|| parent_module(module));
        let mapped = self.symbol_map.get(name).or(self.default_module.as_ref());
        mapped
            .map(String::as_str)
            .or(parent.flatten())
            .or_else(|| self.rename_symbol.contains_key(name).then_some(module))
    }

    /// Changes `from module import names`.
    fn move_names(&self, statement: PyNode<'_>) -> Option<Vec<Edit>> {
        let module = statement.field(SynField::ModuleName)?.text();
        if (self.from_module.as_ref()).is_some_and(|expected| expected != module) {
            return None;
        }
        let is_imported = |module: &str, name: &str| {
            siblings(statement).any(|other| {
                (other.field(SynField::ModuleName)).is_some_and(|from| from.text() == module)
                    && (other.field_children(SynField::Name)).any(|item| item.text() == name)
            })
        };
        let mut kept = Names::default();
        let mut moved: BTreeMap<&str, Names> = BTreeMap::new();
        let mut changed = false;
        for item in statement.field_children(SynField::Name) {
            let Imported { name, alias } = Imported::of(item)?;
            let target = self.new_module(module, name).unwrap_or(module);
            let renamed = self.rename_symbol.get(name).map_or(name, String::as_str);
            let stays = target == module;
            if stays && renamed == name {
                kept.add(written(name, alias));
                continue;
            }
            changed = true;
            let alias = alias.or((renamed != name).then_some(name));
            let text = written(renamed, alias);
            if is_imported(target, &text) {
                continue;
            }
            let names = if stays {
                &mut kept
            } else {
                moved.entry(target).or_default()
            };
            names.add(text);
        }
        let kept = (!kept.0.is_empty()).then_some((module, kept));
        let lines: Vec<String> = (kept.into_iter().chain(moved))
            .map(|(module, names)| format!("from {module} import {}", names.0.join(", ")))
            .collect();
        changed.then(|| write(statement, &lines))?
    }

    /// Changes `import modules`.
    fn move_modules(&self, statement: PyNode<'_>) -> Option<Vec<Edit>> {
        let imported: BTreeSet<&str> = siblings(statement)
            .flat_map(|other| other.field_children(SynField::Name))
            .map(PyNode::text)
            .collect();
        let mut kept = Names::default();
        let mut changed = false;
        for item in statement.field_children(SynField::Name) {
            let Imported { name, alias } = Imported::of(item)?;
            let parent = self.to_parent_module.then(|| parent_module(name));
            let target = self.default_module.as_deref().or(parent.flatten());
            let target = target.unwrap_or(name);
            let text = written(target, alias);
            if target != name {
                changed = true;
                if imported.contains(text.as_str()) {
                    continue;
                }
            }
            kept.add(text);
        }
        let line = (!kept.0.is_empty()).then(|| format!("import {}", kept.0.join(", ")));
        changed.then(|| write(statement, line.as_slice()))?
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::rewritten;
    use super::*;

    fn moved(spec: &ImportMoveSpec, source: &str) -> Option<String> {
        let kind = if source.contains("from ") {
            SynKind::ImportFromStatement
        } else {
            SynKind::ImportStatement
        };
        rewritten(source, kind, |import| spec.edits(import))
    }

    fn spec(yaml: serde_json::Value) -> ImportMoveSpec {
        serde_json::from_value(yaml).unwrap()
    }

    #[test]
    fn names_go_to_their_new_modules() {
        let spec = spec(serde_json::json!({
            "fromModule": "old", "symbolMap": {"a": "new"}, "renameSymbol": {"b": "c"}
        }));
        for (source, expected) in [
            ("from old import a\n", "from new import a\n"),
            (
                "from old import a, b, d as e\n",
                "from old import c as b, d as e\nfrom new import a\n",
            ),
            (
                "from old import a  # why\nfrom new import a\n",
                "from new import a\n",
            ),
            (
                "if x:\n    from old import a, d\n",
                "if x:\n    from old import d\n    from new import a\n",
            ),
        ] {
            assert_eq!(moved(&spec, source).as_deref(), Some(expected), "{source}");
        }
        for source in [
            "from old import d\n",
            "from other import a\n",
            "from old import *\n",
            "from old import (\n    a,  # why\n)\n",
            "x = 1; from old import a\n",
        ] {
            assert_eq!(moved(&spec, source), None, "{source}");
        }
    }

    #[test]
    fn a_block_that_loses_its_only_import_keeps_a_statement() {
        let to_parent = spec(serde_json::json!({"toParentModule": true}));
        for (source, expected) in [
            ("import a.b\n", "import a\n"),
            ("import a.b as c, d\n", "import a as c, d\n"),
            ("import a.b\nimport a\n", "import a\n"),
            ("from a.b import c\n", "from a import c\n"),
        ] {
            assert_eq!(moved(&to_parent, source).as_deref(), Some(expected));
        }
        assert_eq!(moved(&to_parent, "import a\n"), None);
        let view = xpd_python::SyntaxView::parse("if x:\n    import a.b\n");
        let root = view.root("if x:\n    import a.b\n");
        let import = root
            .dfs()
            .find(|node| node.kind() == SynKind::ImportStatement);
        let edits = write(import.unwrap(), &[]).unwrap();
        assert_eq!(crate::edit::text_of(&edits[0]), "pass");
    }
}
