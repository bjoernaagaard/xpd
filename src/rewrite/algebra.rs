//! Zero-hole declarative AST rewrite operators configured directly in rule YAML metadata.

use serde::Deserialize;

use super::call_edit::{CallEditSpec, apply_call_edit, target_call};
use super::import_move::{ImportMoveSpec, apply_import_move};
use super::rng_migrate::{RngMigrateSpec, scope_rng_migrate};
use super::scope::{enclosing_def_or_class, fresh_name, indent_of, scope_allows_rewrite};
use crate::names::FileIndex;
use crate::syntax::Node;
use crate::text_edit::Replacement;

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
        RewriteSpec::HoistBinding(hoist_spec) => {
            apply_hoist_binding(hoist_spec, matched, source, index)
        }
        RewriteSpec::ScopeRngMigrate(rng_spec) => {
            scope_rng_migrate(rng_spec, matched, source, index)
        }
        RewriteSpec::ArgWrap(wrap_spec) => apply_arg_wrap(wrap_spec, matched),
    }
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
    let scope = enclosing_def_or_class(&stmt).unwrap_or_else(|| stmt.root().root());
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
