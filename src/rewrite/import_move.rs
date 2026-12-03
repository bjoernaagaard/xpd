//! Declarative multi-item Python `from ... import ...` splitter and mover.

use std::collections::BTreeMap;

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
}

/// Splits or redirects an `import_from_statement` matching `spec`.
pub(crate) fn apply_import_move(
    spec: &ImportMoveSpec,
    matched: &Node<'_>,
    source: &str,
) -> Option<Vec<Replacement>> {
    let stmt = if matched.kind() == "import_from_statement" {
        matched.clone()
    } else {
        matched
            .ancestors()
            .find(|n| n.kind() == "import_from_statement")?
    };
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
    let mut kept = Vec::new();
    let mut moved: BTreeMap<&str, Vec<String>> = BTreeMap::new();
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
            .map(String::as_str)
            .or(spec.default_module.as_deref());
        let Some(target_mod) = dest else {
            kept.push(format_import_item(&orig, alias.as_deref()));
            continue;
        };
        let renamed = spec
            .rename_symbol
            .get(&orig)
            .map_or(orig.as_str(), String::as_str);
        if target_mod == current_module && renamed == orig {
            kept.push(format_import_item(&orig, alias.as_deref()));
            continue;
        }
        let formatted = if let Some(alias) = alias {
            format!("{renamed} as {alias}")
        } else if renamed != orig {
            format!("{renamed} as {orig}")
        } else {
            renamed.to_owned()
        };
        moved.entry(target_mod).or_default().push(formatted);
    }
    if moved.is_empty() {
        return None;
    }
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
    let replacement = lines.join(&format!("\n{indent}"));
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
