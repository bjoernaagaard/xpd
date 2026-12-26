//! The `rewrite` that a rule file describes in YAML.

use serde::Deserialize;
use xpd_fix::Edit;
use xpd_fix::edit::{range_of, text_of};
use xpd_fix::rewrite::{
    ArgWrapSpec, CallEditSpec, HoistBindingSpec, ImportMoveSpec, RngMigrateSpec,
};
use xpd_python::PyNode;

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

/// The edits that `spec` makes for a match.
pub(crate) fn build_rewrite(spec: &RewriteSpec, node: PyNode<'_>) -> Option<Vec<Replacement>> {
    let edits = match spec {
        RewriteSpec::CallEdit(spec) => spec.edits(node),
        RewriteSpec::ImportMove(spec) => spec.edits(node),
        RewriteSpec::HoistBinding(spec) => spec.edits(node),
        RewriteSpec::ScopeRngMigrate(spec) => spec.edits(node),
        RewriteSpec::ArgWrap(spec) => spec.edits(node),
    }?;
    Some(replacements(&edits))
}

pub(crate) fn replacements(edits: &[Edit]) -> Vec<Replacement> {
    (edits.iter())
        .map(|edit| Replacement {
            range: range_of(edit),
            text: text_of(edit).to_owned(),
        })
        .collect()
}
