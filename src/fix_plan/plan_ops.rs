//! Renames of a symbol in one file.

use std::collections::BTreeSet;

use anyhow::{Context, Result, bail, ensure};

use super::plan::PlanAnswer;
use super::plan_apply::{required_str, validate_identifier};
use crate::syntax::{Node, Root};
use crate::text_edit::Replacement;

/// Executes [`super::plan::FixPlanSpec::RenameSymbol`] in a single file.
pub(crate) fn apply_rename_symbol(
    tree: &Root,
    node: &Node<'_>,
    answer: &PlanAnswer,
) -> Result<Vec<Replacement>> {
    let new_name = required_str(answer, "new_name")?.trim();
    if node.kind() == "string" {
        ensure!(
            !new_name.is_empty() && !new_name.contains('\n'),
            "invalid literal name"
        );
        return Ok(vec![Replacement {
            range: node.range(),
            text: format!("{new_name:?}"),
        }]);
    }
    validate_identifier(new_name)?;
    let name_node = if matches!(
        node.kind().as_ref(),
        "function_definition" | "class_definition"
    ) {
        node.field("name").context("missing definition name")?
    } else {
        node.clone()
    };
    ensure!(
        name_node.kind() == "identifier",
        "cannot rename non-identifier node `{}`",
        name_node.kind()
    );
    let old = name_node.text();
    ensure!(
        new_name != old.as_ref(),
        "new_name `{new_name}` must differ from `{old}`"
    );
    ensure!(
        !crate::codemod::python_workspace::dynamic(tree),
        "refusing to rename `{old}` in file with syntax errors or dynamic scope access"
    );
    let owner_scope = single_file_rename_owner(&name_node, &old)?;
    let owner_id = owner_scope.node_id();
    let mut seen: BTreeSet<usize> = BTreeSet::new();
    let mut edits = Vec::new();
    for ident in owner_scope.dfs() {
        if ident.kind() != "identifier"
            || !is_in_scope(&ident, &owner_scope)
            || crate::codemod::python_workspace::label(&ident)
        {
            continue;
        }
        if crate::codemod::python_workspace::imported_name(&ident)
            && !crate::names::is_bound(&ident)
        {
            continue;
        }
        let mut inner_scopes = enclosing_scopes(&ident, Some(owner_id));
        if is_walrus_target(&ident) {
            let skip = inner_scopes
                .iter()
                .take_while(|scope| is_comprehension_kind(&scope.kind()))
                .count();
            inner_scopes.drain(..skip);
        }
        if ident
            .parent()
            .is_some_and(|p| matches!(p.kind().as_ref(), "global_statement" | "nonlocal_statement"))
        {
            if ident.text() == old {
                bail!("`{old}` is declared global/nonlocal and cannot be renamed safely");
            }
            if ident.text() == new_name
                && (inner_scopes.is_empty()
                    || ident
                        .parent()
                        .is_some_and(|p| p.kind() == "nonlocal_statement"))
            {
                bail!(
                    "renaming `{old}` to `{new_name}` conflicts with a global/nonlocal declaration"
                );
            }
            continue;
        }
        if ident.text() == new_name {
            if inner_scopes.is_empty() {
                bail!(
                    "renaming `{old}` to `{new_name}` collides with existing `{new_name}` in the same scope"
                );
            }
            let shadowed_inner = inner_scopes.iter().enumerate().any(|(idx, scope)| {
                if scope.kind() == "class_definition" {
                    idx == 0
                        && crate::names::is_bound(&ident)
                        && local_scope_directly_binds(scope, new_name)
                } else {
                    local_scope_directly_binds(scope, new_name)
                }
            });
            if !shadowed_inner {
                bail!(
                    "renaming `{old}` to `{new_name}` would capture `{new_name}` referenced in a nested scope"
                );
            }
            continue;
        }
        if ident.text() != old {
            continue;
        }
        if inner_scopes.is_empty() {
            ensure!(
                !crate::codemod::python_workspace::imported_name(&ident),
                "refusing to rename imported binding `{old}` in single-file mode"
            );
            if seen.insert(ident.range().start) {
                edits.push(Replacement {
                    range: ident.range(),
                    text: new_name.to_owned(),
                });
            }
            continue;
        }
        let mut shadowed = false;
        let mut captured_new = false;
        for (idx, scope) in inner_scopes.iter().enumerate() {
            if scope.kind() == "class_definition" {
                if idx == 0 {
                    if local_scope_directly_binds(scope, &old) {
                        bail!("class body may read `{old}` before binding it");
                    }
                    if local_scope_directly_binds(scope, new_name) {
                        captured_new = true;
                    }
                }
                continue;
            }
            if local_scope_directly_binds(scope, &old) {
                shadowed = true;
                break;
            }
            if local_scope_directly_binds(scope, new_name) {
                captured_new = true;
            }
        }
        if !shadowed {
            ensure!(
                !captured_new,
                "renaming `{old}` to `{new_name}` would be captured by a local `{new_name}` binding"
            );
            ensure!(
                !crate::codemod::python_workspace::imported_name(&ident),
                "refusing to rename imported binding `{old}` in single-file mode"
            );
            if seen.insert(ident.range().start) {
                edits.push(Replacement {
                    range: ident.range(),
                    text: new_name.to_owned(),
                });
            }
        }
    }
    if edits.is_empty() {
        bail!("no occurrences of `{old}` found");
    }
    Ok(edits)
}

fn is_comprehension_kind(kind: &str) -> bool {
    matches!(
        kind,
        "list_comprehension"
            | "set_comprehension"
            | "dictionary_comprehension"
            | "generator_expression"
    )
}

fn is_walrus_target(ident: &Node<'_>) -> bool {
    ident.parent().is_some_and(|p| {
        p.kind() == "named_expression"
            && p.field("name")
                .is_some_and(|name| name.node_id() == ident.node_id())
    })
}

fn parameter_binding_owner<'t>(ident: &Node<'t>) -> Option<(Node<'t>, bool)> {
    let mut current = ident.clone();
    let mut is_splat = false;
    loop {
        let parent = current.parent()?;
        match parent.kind().as_ref() {
            "parameters" | "lambda_parameters" => {
                let owner = parent.parent()?;
                if !matches!(owner.kind().as_ref(), "function_definition" | "lambda") {
                    return None;
                }
                let positional_only = parent.children().any(|sibling| {
                    sibling.kind() == "positional_separator"
                        && sibling.range().start >= current.range().end
                });
                return Some((owner, !is_splat && !positional_only));
            }
            "typed_parameter" => {
                if parent
                    .child(0)
                    .is_none_or(|first| first.node_id() != current.node_id())
                {
                    return None;
                }
                current = parent;
            }
            "default_parameter" | "typed_default_parameter" => {
                if parent
                    .field("name")
                    .is_none_or(|name| name.node_id() != current.node_id())
                {
                    return None;
                }
                current = parent;
            }
            "list_splat_pattern" | "dictionary_splat_pattern" => {
                is_splat = true;
                current = parent;
            }
            _ => return None,
        }
    }
}

fn is_in_scope(ident: &Node<'_>, scope: &Node<'_>) -> bool {
    match scope.kind().as_ref() {
        "function_definition" | "lambda" => {
            scope.field("body").is_some_and(|body| {
                body.range().start <= ident.range().start && ident.range().end <= body.range().end
            }) || parameter_binding_owner(ident)
                .is_some_and(|(owner, _)| owner.node_id() == scope.node_id())
        }
        "class_definition" => scope.field("body").is_some_and(|body| {
            body.range().start <= ident.range().start && ident.range().end <= body.range().end
        }),
        kind if is_comprehension_kind(kind) => {
            scope.range().start <= ident.range().start
                && ident.range().end <= scope.range().end
                && !scope
                    .named_children()
                    .find(|c| c.kind() == "for_in_clause")
                    .and_then(|clause| clause.field("right"))
                    .is_some_and(|right| {
                        right.range().start <= ident.range().start
                            && ident.range().end <= right.range().end
                    })
        }
        _ => false,
    }
}

fn enclosing_scopes<'t>(ident: &Node<'t>, stop_at: Option<usize>) -> Vec<Node<'t>> {
    let mut scopes = Vec::new();
    let mut current = ident.clone();
    while let Some(parent) = current.parent() {
        if stop_at.is_some_and(|id| parent.node_id() == id) {
            break;
        }
        if matches!(
            parent.kind().as_ref(),
            "function_definition"
                | "lambda"
                | "class_definition"
                | "list_comprehension"
                | "set_comprehension"
                | "dictionary_comprehension"
                | "generator_expression"
        ) && is_in_scope(ident, &parent)
        {
            scopes.push(parent.clone());
        }
        current = parent;
    }
    scopes
}

fn single_file_rename_owner<'t>(name_node: &Node<'t>, old: &str) -> Result<Node<'t>> {
    if let Some((owner, keyword_addressable)) = parameter_binding_owner(name_node) {
        ensure!(
            !keyword_addressable,
            "refusing to rename parameter `{old}` in single-file mode: callers may pass it by keyword"
        );
        return Ok(owner);
    }
    ensure!(
        !crate::codemod::python_workspace::imported_name(name_node),
        "refusing to rename imported binding `{old}` in single-file mode"
    );
    ensure!(
        !name_node.parent().is_some_and(|p| {
            matches!(
                p.kind().as_ref(),
                "global_statement" | "nonlocal_statement" | "delete_statement"
            )
        }),
        "refusing to rename `{old}` from a global, nonlocal, or delete statement"
    );
    ensure!(
        crate::names::is_bound(name_node),
        "refusing to rename `{old}`: target is not a local declaration"
    );
    if let Some(def) = name_node.parent().filter(|p| {
        matches!(
            p.kind().as_ref(),
            "function_definition" | "class_definition"
        ) && p
            .field("name")
            .is_some_and(|n| n.node_id() == name_node.node_id())
    }) {
        ensure!(
            def.parent()
                .is_none_or(|p| p.kind() != "decorated_definition"),
            "refusing to rename decorated definition `{old}` in single-file mode"
        );
    }
    let owner = enclosing_scopes(name_node, None)
        .into_iter()
        .find(|scope| !(is_walrus_target(name_node) && is_comprehension_kind(&scope.kind())));
    match owner {
        None => bail!("refusing to rename module-level symbol `{old}` in single-file mode"),
        Some(scope) if scope.kind() == "class_definition" => {
            bail!("refusing to rename class member `{old}` in single-file mode")
        }
        Some(scope) => Ok(scope),
    }
}

fn local_scope_directly_binds(scope: &Node<'_>, name: &str) -> bool {
    let scope_id = scope.node_id();
    for node in scope.dfs() {
        if node.kind() != "identifier"
            || node.text() != name
            || crate::codemod::python_workspace::label(&node)
            || !is_in_scope(&node, scope)
        {
            continue;
        }
        if node
            .parent()
            .is_some_and(|p| matches!(p.kind().as_ref(), "global_statement" | "nonlocal_statement"))
        {
            continue;
        }
        let is_binding = crate::names::is_bound(&node) || parameter_binding_owner(&node).is_some();
        if !is_binding {
            continue;
        }
        let owner = enclosing_scopes(&node, None)
            .into_iter()
            .find(|anc| !(is_walrus_target(&node) && is_comprehension_kind(&anc.kind())));
        if owner.is_some_and(|anc| anc.node_id() == scope_id) {
            return true;
        }
    }
    false
}

pub(crate) fn line_indent(source: &str, offset: usize) -> &str {
    let start = source[..offset].rfind('\n').map_or(0, |p| p + 1);
    let prefix = &source[start..offset];
    let n = prefix
        .bytes()
        .take_while(|b| *b == b' ' || *b == b'\t')
        .count();
    &prefix[..n]
}
