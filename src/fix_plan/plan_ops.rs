//! Edits for a plan that changes one Python file.

use anyhow::{Context, Result, ensure};
use serde_json::Value;
use xpd_fix::edit::{range_of, text_of};
use xpd_project::codemod::{files::ByteEdit, single_file_rename};
use xpd_python::PyNode;

use super::plan::{FixPlanSpec, PlanAnswer};

pub(super) fn execute_single_file_plan(
    spec: &FixPlanSpec,
    node: PyNode<'_>,
    answer: &PlanAnswer,
) -> Result<Vec<ByteEdit>> {
    match spec {
        FixPlanSpec::RenameSymbol => single_file_rename::apply_rename_symbol(
            node.root(),
            &node.range(),
            answer.text("new_name")?,
        ),
        FixPlanSpec::DeleteUnreferencedDef => {
            ensure!(
                answer.params.get("confirm_delete").and_then(Value::as_bool) == Some(true),
                "delete-unreferenced-def requires explicit confirm_delete: true"
            );
            crate::codemod::untangle_fixes::fix_unreferenced_def(node.source(), node.line())
                .context("could not locate top-level definition to delete")
        }
        _ => Ok(spec
            .answer(node, answer)?
            .iter()
            .map(|edit| {
                let range = range_of(edit);
                ByteEdit {
                    start: range.start,
                    end: range.end,
                    replacement: text_of(edit).to_owned(),
                }
            })
            .collect()),
    }
}
