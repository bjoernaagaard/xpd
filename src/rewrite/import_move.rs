//! Declarative multi-item Python `from ... import ...` splitter and mover.

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;

use crate::scan::Replacement;
use crate::syntax::Node;

/// Moves selected symbols out of a `from ... import ...` statement into destination modules.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ImportMoveSpec {
    #[serde(default)]
    pub(crate) from_module: Option<String>,
    #[serde(default)]
    pub(crate) symbol_map: BTreeMap<String, String>,
    #[serde(default)]
    pub(crate) default_module: Option<String>,
    #[serde(default)]
    pub(crate) rename_symbol: BTreeMap<String, String>,
    #[serde(default)]
    pub(crate) to_parent_module: bool,
    #[serde(default)]
    pub(crate) module_map: BTreeMap<String, String>,
    #[serde(default)]
    pub(crate) drop_alias_on_rename: bool,
}

/// Splits or redirects an `import_from_statement` or `import_statement` matching `spec`.
pub(crate) fn apply_import_move(
    spec: &ImportMoveSpec,
    matched: &Node<'_>,
    source: &str,
) -> Option<Vec<Replacement>> {
    if let Some(stmt) = find_ancestor_kind(matched, "import_statement") {
        return apply_plain_import_move(spec, &stmt, source);
    }
    let stmt = find_ancestor_kind(matched, "import_from_statement")?;
    if stmt.children().any(|c| c.kind() == "wildcard_import")
        || stmt.dfs().any(|c| c.kind() == "comment")
    {
        return None;
    }
    let module_node = stmt.field("module_name")?;
    let current_module = module_node.text();
    if let Some(expected) = &spec.from_module
        && current_module != *expected
    {
        return None;
    }
    let parent_fallback = if spec.to_parent_module {
        current_module
            .rsplit_once('.')
            .map(|(head, _)| head.to_owned())
    } else {
        spec.module_map.get(current_module.as_ref()).cloned()
    };
    let existing_in_block = sibling_from_imports(&stmt);
    let mut kept = Vec::new();
    let mut kept_seen: BTreeSet<String> = BTreeSet::new();
    let mut moved: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut moved_seen: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut changed = false;
    for item in stmt.field_children("name") {
        let (orig, alias) = match item.kind().as_ref() {
            "aliased_import" => (
                item.field("name")?.text().into_owned(),
                Some(item.field("alias")?.text().into_owned()),
            ),
            "dotted_name" => (item.text().into_owned(), None),
            _ => return None,
        };
        let dest = spec
            .symbol_map
            .get(&orig)
            .cloned()
            .or_else(|| spec.default_module.clone())
            .or_else(|| parent_fallback.clone())
            .or_else(|| {
                spec.rename_symbol
                    .contains_key(&orig)
                    .then(|| current_module.as_ref().to_owned())
            });
        let Some(target_mod) = dest else {
            let formatted = format_import_item(&orig, alias.as_deref());
            if kept_seen.insert(formatted.clone()) {
                kept.push(formatted);
            }
            continue;
        };
        let renamed = spec
            .rename_symbol
            .get(&orig)
            .map_or(orig.as_str(), String::as_str);
        if target_mod == current_module.as_ref() && renamed == orig {
            let formatted = format_import_item(&orig, alias.as_deref());
            if kept_seen.insert(formatted.clone()) {
                kept.push(formatted);
            }
            continue;
        }
        changed = true;
        let formatted = if let Some(alias) = alias {
            format!("{renamed} as {alias}")
        } else if renamed != orig && !spec.drop_alias_on_rename {
            format!("{renamed} as {orig}")
        } else {
            renamed.to_owned()
        };
        if existing_in_block.contains(&(target_mod.clone(), formatted.clone())) {
            continue;
        }
        if target_mod == current_module.as_ref() {
            if kept_seen.insert(formatted.clone()) {
                kept.push(formatted);
            }
        } else {
            let seen = moved_seen.entry(target_mod.clone()).or_default();
            if seen.insert(formatted.clone()) {
                moved.entry(target_mod).or_default().push(formatted);
            }
        }
    }
    if !changed {
        return None;
    }
    render_from_import_move(&stmt, source, &current_module, &kept, &moved)
}

fn render_from_import_move(
    stmt: &Node<'_>,
    source: &str,
    current_module: &str,
    kept: &[String],
    moved: &BTreeMap<String, Vec<String>>,
) -> Option<Vec<Replacement>> {
    let range = stmt.range();
    let line_start = source[..range.start].rfind('\n').map_or(0, |pos| pos + 1);
    let indent = &source[line_start..range.start];
    if !indent.bytes().all(|b| b == b' ' || b == b'\t') {
        return None;
    }
    let mut lines = Vec::with_capacity(moved.len() + usize::from(!kept.is_empty()));
    if !kept.is_empty() {
        lines.push(format!("from {current_module} import {}", kept.join(", ")));
    }
    for (target_mod, items) in moved {
        lines.push(format!("from {target_mod} import {}", items.join(", ")));
    }
    if lines.is_empty() {
        let mut end = range.end;
        if source[end..].starts_with('\n') {
            end += 1;
        }
        return Some(vec![Replacement {
            range: line_start..end,
            text: String::new(),
        }]);
    }
    let replacement = lines.join(&format!("\n{indent}"));
    if replacement == source[range.clone()] {
        return None;
    }
    Some(vec![Replacement {
        range,
        text: replacement,
    }])
}

fn find_ancestor_kind<'t>(node: &Node<'t>, kind: &str) -> Option<Node<'t>> {
    if node.kind() == kind {
        return Some(node.clone());
    }
    node.ancestors().find(|n| n.kind() == kind)
}

fn sibling_from_imports(stmt: &Node<'_>) -> BTreeSet<(String, String)> {
    let mut set = BTreeSet::new();
    let Some(parent) = stmt.parent() else {
        return set;
    };
    for child in parent.named_children() {
        if child.kind() != "import_from_statement" || child.range() == stmt.range() {
            continue;
        }
        let Some(module) = child.field("module_name") else {
            continue;
        };
        let mod_name = module.text().into_owned();
        for item in child.field_children("name") {
            set.insert((mod_name.clone(), item.text().into_owned()));
        }
    }
    set
}

fn sibling_plain_imports(stmt: &Node<'_>) -> BTreeSet<String> {
    let mut set = BTreeSet::new();
    let Some(parent) = stmt.parent() else {
        return set;
    };
    for child in parent.named_children() {
        if child.kind() != "import_statement" || child.range() == stmt.range() {
            continue;
        }
        for item in child.field_children("name") {
            set.insert(item.text().into_owned());
        }
    }
    set
}

fn apply_plain_import_move(
    spec: &ImportMoveSpec,
    stmt: &Node<'_>,
    source: &str,
) -> Option<Vec<Replacement>> {
    if stmt.dfs().any(|c| c.kind() == "comment") {
        return None;
    }
    let existing = sibling_plain_imports(stmt);
    let mut kept = Vec::new();
    let mut seen = BTreeSet::new();
    let mut changed = false;
    for item in stmt.field_children("name") {
        let (current, alias) = match item.kind().as_ref() {
            "aliased_import" => (
                item.field("name")?.text().into_owned(),
                Some(item.field("alias")?.text().into_owned()),
            ),
            "dotted_name" => (item.text().into_owned(), None),
            _ => return None,
        };
        let mapped = spec
            .module_map
            .get(&current)
            .cloned()
            .or_else(|| spec.default_module.clone())
            .or_else(|| {
                spec.to_parent_module
                    .then(|| current.rsplit_once('.').map(|(head, _)| head.to_owned()))
                    .flatten()
            });
        let target_mod = mapped.unwrap_or_else(|| current.clone());
        if target_mod != current {
            changed = true;
        }
        let formatted = format_import_item(&target_mod, alias.as_deref());
        if target_mod != current && existing.contains(&formatted) {
            continue;
        }
        if seen.insert(formatted.clone()) {
            kept.push(formatted);
        }
    }
    if !changed {
        return None;
    }
    let range = stmt.range();
    if kept.is_empty() {
        let line_start = source[..range.start].rfind('\n').map_or(0, |pos| pos + 1);
        let indent = &source[line_start..range.start];
        if !indent.bytes().all(|b| b == b' ' || b == b'\t') {
            return None;
        }
        let sole_in_block = stmt
            .parent()
            .is_some_and(|p| p.kind() == "block" && p.named_children().count() == 1);
        if sole_in_block {
            return Some(vec![Replacement {
                range,
                text: "pass".to_owned(),
            }]);
        }
        let line_end = source[range.end..]
            .find('\n')
            .map_or(source.len(), |off| range.end + off + 1);
        return Some(vec![Replacement {
            range: line_start..line_end,
            text: String::new(),
        }]);
    }
    let replacement = format!("import {}", kept.join(", "));
    if replacement == source[range.clone()] {
        return None;
    }
    Some(vec![Replacement {
        range,
        text: replacement,
    }])
}

fn format_import_item(name: &str, alias: Option<&str>) -> String {
    match alias {
        Some(alias) => format!("{name} as {alias}"),
        None => name.to_owned(),
    }
}
