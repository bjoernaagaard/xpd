//! Zero-hole declarative AST rewrite operators configured directly in rule YAML metadata.

use serde::Deserialize;

use super::call_edit::{CallEditSpec, apply_call_edit, target_call};
use super::import_move::{ImportMoveSpec, apply_import_move};
use super::rng_migrate::{RngMigrateSpec, scope_rng_migrate};
use super::scope::{enclosing_scope, fresh_name, indent_of, scope_allows_rewrite};
use crate::names::FileIndex;
use crate::scan::Replacement;
use crate::syntax::Node;

/// Renames an attribute or drops a private submodule segment (for example `np.core.X -> np.X`).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct AttrRenameSpec {
    #[serde(default)]
    pub(crate) new_attr: Option<String>,
    #[serde(default)]
    pub(crate) drop_segment: Option<String>,
    #[serde(default)]
    pub(crate) call_edit: Option<CallEditSpec>,
}

/// Hoists a matched expression out of an enclosing statement into a fresh local binding.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct HoistBindingSpec {
    pub(crate) base_name: String,
}

/// Wraps the matched node (or a captured call argument) in a template containing `{expr}`.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ArgWrapSpec {
    pub(crate) template: String,
    #[serde(default)]
    pub(crate) kwarg: Option<String>,
}

/// Generic YAML-parameterized zero-hole AST rewrite operator.
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum RewriteSpec {
    CallEdit(CallEditSpec),
    ImportMove(ImportMoveSpec),
    AttrRename(AttrRenameSpec),
    HoistBinding(HoistBindingSpec),
    ScopeRngMigrate(RngMigrateSpec),
    ArgWrap(ArgWrapSpec),
}

/// Builds zero-hole replacements for `spec` at `matched`.
pub(crate) fn build_rewrite(
    spec: &RewriteSpec,
    matched: &Node<'_>,
    source: &str,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    match spec {
        RewriteSpec::CallEdit(call_spec) => apply_call_edit(call_spec, matched, source),
        RewriteSpec::ImportMove(import_spec) => apply_import_move(import_spec, matched, source),
        RewriteSpec::AttrRename(attr_spec) => apply_attr_rename(attr_spec, matched, source),
        RewriteSpec::HoistBinding(hoist_spec) => {
            apply_hoist_binding(hoist_spec, matched, source, index)
        }
        RewriteSpec::ScopeRngMigrate(rng_spec) => {
            scope_rng_migrate(rng_spec, matched, source, index)
        }
        RewriteSpec::ArgWrap(wrap_spec) => apply_arg_wrap(wrap_spec, matched),
    }
}

fn apply_attr_rename(
    spec: &AttrRenameSpec,
    matched: &Node<'_>,
    source: &str,
) -> Option<Vec<Replacement>> {
    let mut edits = Vec::new();
    let attr = if matched.kind() == "attribute" {
        matched.clone()
    } else if matched.kind() == "call" {
        matched
            .field("function")
            .filter(|f| f.kind() == "attribute")?
    } else {
        return None;
    };
    if let Some(new_attr) = &spec.new_attr {
        let leaf = attr.field("attribute")?;
        if leaf.text() != *new_attr {
            edits.push(Replacement {
                range: leaf.range(),
                text: new_attr.clone(),
            });
        }
    }
    if let Some(segment) = &spec.drop_segment {
        let obj = attr.field("object")?;
        if obj.kind() == "attribute" && obj.field("attribute").is_some_and(|a| a.text() == *segment)
        {
            let root = obj.field("object")?;
            let leaf = attr.field("attribute")?;
            edits.push(Replacement {
                range: attr.range(),
                text: format!("{}.{}", root.text(), leaf.text()),
            });
        }
    }
    if let Some(call_spec) = &spec.call_edit
        && let Some(call) = target_call(&attr)
        && let Some(call_edits) = apply_call_edit(call_spec, &call, source)
    {
        edits.extend(call_edits);
    }
    if edits.is_empty() {
        return None;
    }
    edits.sort_by_key(|r| (r.range.start, r.range.end));
    if edits.windows(2).any(|w| w[0].range.end > w[1].range.start) {
        return None;
    }
    Some(edits)
}

fn apply_hoist_binding(
    spec: &HoistBindingSpec,
    matched: &Node<'_>,
    source: &str,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    if matched.dfs().any(|n| {
        matches!(
            n.kind().as_ref(),
            "lambda" | "named_expression" | "yield" | "await" | "comment"
        )
    }) {
        return None;
    }
    let stmt = matched.ancestors().find(|n| {
        matches!(
            n.kind().as_ref(),
            "expression_statement" | "return_statement"
        ) && n
            .parent()
            .is_some_and(|p| matches!(p.kind().as_ref(), "block" | "module"))
    })?;
    if stmt.ancestors().any(|a| {
        matches!(
            a.kind().as_ref(),
            "list_comprehension"
                | "dictionary_comprehension"
                | "set_comprehension"
                | "generator_expression"
        )
    }) {
        return None;
    }
    let scope = enclosing_scope(&stmt).unwrap_or_else(|| stmt.root().root());
    scope_allows_rewrite(&scope)?;
    let indent = indent_of(source, &stmt)?;
    let var = fresh_name(index, &spec.base_name);
    let expr_text = matched.text();
    Some(vec![
        Replacement {
            range: stmt.range().start..stmt.range().start,
            text: format!("{var} = {expr_text}\n{indent}"),
        },
        Replacement {
            range: matched.range(),
            text: var,
        },
    ])
}

fn apply_arg_wrap(spec: &ArgWrapSpec, matched: &Node<'_>) -> Option<Vec<Replacement>> {
    if !spec.template.contains("{expr}") {
        return None;
    }
    let target = if let Some(kw) = &spec.kwarg {
        let call = target_call(matched)?;
        let args = call.field("arguments")?;
        args.named_children()
            .find(|n| {
                n.kind() == "keyword_argument" && n.field("name").is_some_and(|k| k.text() == *kw)
            })?
            .field("value")?
    } else {
        matched.clone()
    };
    let wrapped = spec.template.replace("{expr}", &target.text());
    if wrapped == target.text() {
        return None;
    }
    Some(vec![Replacement {
        range: target.range(),
        text: wrapped,
    }])
}
