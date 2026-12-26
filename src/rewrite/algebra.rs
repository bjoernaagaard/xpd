//! The `rewrite` that a rule file describes in YAML.

use serde::Deserialize;
use xpd_fix::edit::{range_of, text_of};
use xpd_fix::rewrite::{ArgWrapSpec, CallEditSpec, HoistBindingSpec, ImportMoveSpec};
use xpd_python::PyNode;

use super::rng_migrate::{RngMigrateSpec, scope_rng_migrate};
use crate::names::FileIndex;
use crate::syntax::Node;
use crate::text_edit::Replacement;

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase", deny_unknown_fields)]
pub(crate) enum RewriteSpec {
    CallEdit(CallEditSpec),
    ImportMove(ImportMoveSpec),
    HoistBinding(HoistBindingSpec),
    ScopeRngMigrate(RngMigrateSpec),
    ArgWrap(ArgWrapSpec),
}

/// The edits that `spec` makes for a match. `node` is `matched` in the tree of Ruff.
pub(crate) fn build_rewrite(
    spec: &RewriteSpec,
    matched: &Node<'_>,
    node: PyNode<'_>,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    let edits = match spec {
        RewriteSpec::CallEdit(spec) => spec.edits(node),
        RewriteSpec::ImportMove(spec) => spec.edits(node),
        RewriteSpec::HoistBinding(spec) => spec.edits(node),
        RewriteSpec::ScopeRngMigrate(spec) => return scope_rng_migrate(spec, matched, index),
        RewriteSpec::ArgWrap(spec) => spec.edits(node),
    }?;
    let replacements = edits.iter().map(|edit| Replacement {
        range: range_of(edit),
        text: text_of(edit).to_owned(),
    });
    Some(replacements.collect())
}
