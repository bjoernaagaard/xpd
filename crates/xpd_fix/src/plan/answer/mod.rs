//! The edits that an answered plan makes in its file.

mod call;
mod chain;
mod code;

use anyhow::{Context, Result, bail, ensure};
use ruff_diagnostics::Edit;
use ruff_python_stdlib::identifiers::is_identifier;
use serde_json::{Map, Value};
use xpd_python::authoring::import_block_end;
use xpd_python::{PyNode, SynField, SynKind, parses_python};

use super::evidence::{is_import, refactor_target, replace_target};
use super::{FixPlanSpec, PlanAnswer, ReplaceTarget};
use crate::edit::{insert, replace};
use crate::rewrite::{RngChoice, RngSource};

impl PlanAnswer {
    fn expression(&self, hole: &str) -> Result<&str> {
        let code = self.text(hole)?.trim();
        check_expression(code)?;
        Ok(code)
    }

    fn identifier(&self, hole: &str) -> Result<&str> {
        let name = self.text(hole)?.trim();
        check_identifier(name)?;
        Ok(name)
    }

    /// [`PlanAnswer::identifier`] for a hole that the answer may leave out.
    fn identifier_or<'a>(&'a self, hole: &str, default: &'a str) -> Result<&'a str> {
        let name = (self.params.get(hole).and_then(Value::as_str)).unwrap_or(default);
        check_identifier(name.trim())?;
        Ok(name.trim())
    }

    fn choice(&self, hole: &str, choices: &[&str]) -> Result<&str> {
        let choice = self.text(hole)?.trim();
        ensure!(
            choices.contains(&choice),
            "`{hole}` must be one of {choices:?}, got `{choice}`"
        );
        Ok(choice)
    }

    fn list(&self, hole: &str) -> Result<&[Value]> {
        let list = (self.params.get(hole).and_then(Value::as_array))
            .with_context(|| format!("missing `{hole}` array for plan `{}`", self.plan_id))?;
        ensure!(!list.is_empty(), "`{hole}` must not be empty");
        Ok(list)
    }

    fn objects(&self, hole: &str) -> Result<Vec<&Map<String, Value>>> {
        (self.list(hole)?.iter())
            .map(|entry| {
                (entry.as_object())
                    .with_context(|| format!("every entry of `{hole}` must be an object"))
            })
            .collect()
    }
}

fn entry_text<'a>(entry: &'a Map<String, Value>, key: &str) -> Result<&'a str> {
    (entry.get(key).and_then(Value::as_str)).with_context(|| format!("an entry lacks `{key}`"))
}

fn check_identifier(name: &str) -> Result<()> {
    ensure!(is_identifier(name), "invalid Python identifier `{name}`");
    Ok(())
}

fn check_expression(code: &str) -> Result<()> {
    ensure!(
        !code.is_empty() && parses_python(&format!("_x = ({code})\n")),
        "invalid Python expression `{code}`"
    );
    Ok(())
}

/// `text` as a Python string in double quotes.
fn quoted(text: &str) -> String {
    Value::from(text).to_string()
}

/// Adds the import `statement` after the other imports of the file.
fn add_import(node: PyNode<'_>, statement: &str) -> Edit {
    insert(
        import_block_end(node).unwrap_or(0),
        format!("{statement}\n"),
    )
}

/// Whether the file has `from module import name`.
fn imports_member(node: PyNode<'_>, module: &str, name: &str) -> bool {
    node.root().dfs().any(|import| {
        import.kind() == SynKind::ImportFromStatement
            && (import.field(SynField::ModuleName)).is_some_and(|found| found.text() == module)
            && (import.field_children(SynField::Name)).any(|found| found.text() == name)
    })
}

/// Whether the file has the import `statement`, or one of the names that it imports.
pub fn has_import(node: PyNode<'_>, statement: &str) -> bool {
    let statement = statement.trim();
    let member = (statement.strip_prefix("from ")).and_then(|rest| rest.split_once(" import "));
    if let Some((module, names)) = member {
        return (names.split(',').map(str::trim))
            .any(|name| !name.is_empty() && imports_member(node, module.trim(), name));
    }
    statement.strip_prefix("import ").is_some_and(|module| {
        node.root().dfs().any(|import| {
            import.kind() == SynKind::ImportStatement
                && (import.field_children(SynField::Name))
                    .any(|found| found.text() == module.trim())
        })
    })
}

impl FixPlanSpec {
    /// The edits for the finding at `node`, in the order in which they go into the file when two
    /// start at one place.
    ///
    /// # Errors
    ///
    /// Returns an error if the answer lacks a value, if a value is not valid, if the code does not
    /// have the shape for it, or if the plan changes more than its file.
    pub fn answer(&self, node: PyNode<'_>, answer: &PlanAnswer) -> Result<Vec<Edit>> {
        match self {
            Self::InjectCallArg {
                target_kwarg,
                alt_kwarg,
                positional_index,
                replace_existing,
                ..
            } => {
                let slot = call::Slot {
                    keyword: target_kwarg.as_deref(),
                    other_keyword: alt_kwarg.as_deref(),
                    position: *positional_index,
                };
                let value = answer.expression("expr")?;
                slot.pass(node, value, *replace_existing).map(Vec::from)
            }
            Self::ChooseKwargEnum {
                kwarg,
                positional_index,
                choices,
                replace_existing,
                upsert,
            } => {
                let slot = call::Slot {
                    keyword: Some(kwarg),
                    other_keyword: None,
                    position: *positional_index,
                };
                let choices: Vec<&str> = choices.iter().map(String::as_str).collect();
                let value = answer.choice("value", &choices)?;
                check_expression(value)?;
                let may_replace = *replace_existing || *upsert;
                slot.pass(node, value, may_replace).map(Vec::from)
            }
            Self::ReplaceCallArgs {
                slots,
                extra_kwargs,
                delete_kwargs,
                ..
            } => call::replace_arguments(node, slots, extra_kwargs, delete_kwargs, answer),
            Self::InjectBindingArg {
                target_kwarg,
                target_mode,
                ..
            } => call::pass_to_binding(node, target_kwarg, *target_mode, answer).map(Vec::from),
            Self::ReplaceKwargEnumDtype => call::enum_dtype(node, answer).map(Vec::from),
            Self::RewriteCallTarget { mode, .. } => call::rewrite(node, *mode, answer),
            Self::ChainReceiverMethod { mode, method, .. } => {
                chain::edit(node, *mode, method.as_deref(), answer).map(Vec::from)
            }
            Self::InsertStatementBefore { template, .. } => {
                code::insert_before(node, template, answer).map(Vec::from)
            }
            Self::ExtractTypedSchema { mode } => code::extract_schema(node, *mode, answer),
            Self::AddNewTypes => code::add_new_types(node, answer),
            Self::CastBinaryOperand => code::cast_operand(node, answer).map(Vec::from),
            Self::PrependStringPrefix => code::prepend_text(node, answer).map(Vec::from),
            Self::ExtractLookupTable => code::extract_table(node, answer).map(Vec::from),
            Self::ScaleComparisonSide => code::scale_operand(node, answer).map(Vec::from),
            Self::RouteSampleWeight => code::route_sample_weight(node, answer),
            Self::DeferImportSideEffect => code::defer(node, answer).map(Vec::from),
            Self::MigrateScopeRng => migrate_random(node, answer),
            Self::ReplaceNode {
                choices, target, ..
            } => replace_node(node, choices, *target, answer).map(Vec::from),
            Self::RefactorBrief { .. } => {
                let target = refactor_target(node).unwrap_or(node);
                Ok(vec![replace(target.range(), answer.text("replacement")?)])
            }
            Self::RenameModule
            | Self::RenameSymbol
            | Self::RemoveProjectDependency
            | Self::DeleteOrphanedModule
            | Self::DeleteUnreferencedDef => {
                bail!("a `{}` plan changes more than one file", self.kind_name())
            }
        }
    }
}

fn migrate_random(node: PyNode<'_>, answer: &PlanAnswer) -> Result<Vec<Edit>> {
    let source = match answer.choice("scope", &["local", "param"])? {
        "param" => RngSource::Parameter,
        _ => RngSource::Local,
    };
    let choice = RngChoice {
        source,
        seed: answer.expression("seed")?,
        name: answer.identifier_or("var_name", "rng")?,
    };
    (choice.edits(node)).context("scope contains unsupported legacy random construct")
}

fn replace_node(
    node: PyNode<'_>,
    choices: &[String],
    target: ReplaceTarget,
    answer: &PlanAnswer,
) -> Result<[Edit; 1]> {
    let code = answer.text("replacement")?.trim();
    ensure!(
        choices.is_empty() || choices.iter().any(|choice| choice == code),
        "replacement `{code}` is not among allowed choices {choices:?}"
    );
    let target = replace_target(node, target)
        .context("matched node has no enclosing target for replace-node")?;
    let repeats_import = is_import(target) && has_import(node, code);
    let code = if repeats_import { "pass" } else { code };
    Ok([replace(target.range(), code)])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::splice;
    use ruff_text_size::Ranged;
    use serde_json::json;
    use xpd_python::SyntaxView;

    /// `source` after the plan `spec` with the answer `params` for its first node with `text`.
    fn answered(spec: &Value, source: &str, text: &str, params: Value) -> Result<String> {
        let spec: FixPlanSpec = serde_json::from_value(spec.clone())?;
        let answer = PlanAnswer {
            plan_id: String::new(),
            file_sha256: None,
            params: serde_json::from_value(params)?,
        };
        let view = SyntaxView::parse(source);
        let node = (view.root(source).dfs())
            .filter(|node| node.text() == text)
            .last()
            .context("the source lacks the text")?;
        let mut edits = spec.answer(node, &answer)?;
        edits.sort_by_key(|edit| (edit.start(), edit.end()));
        assert!(!crate::edit::overlap(&edits), "{edits:?}");
        let after = splice(source, &edits);
        assert!(parses_python(&after), "{after}");
        Ok(after)
    }

    #[test]
    fn a_call_gets_the_chosen_arguments() {
        let inject = |upsert: bool| json!({"kind": "injectCallArg", "targetKwarg": "n", "altKwarg": "m", "replaceExisting": upsert});
        for (upsert, source, expected) in [
            (false, "f(a, **b)\n", "f(a, n=3, **b)\n"),
            (true, "f(a, m=1)\n", "f(a, m=3)\n"),
            (true, "f(a)\n", "f(a, n=3)\n"),
        ] {
            let call = source.trim_end();
            let after = answered(&inject(upsert), source, call, json!({"expr": "3"}));
            assert_eq!(after.unwrap(), expected);
        }
        for value in ["", "3)", "x ="] {
            let after = answered(&inject(true), "f(a)\n", "f(a)", json!({"expr": value}));
            assert!(after.is_err(), "{value}");
        }
        let replace = json!({
            "kind": "replaceCallArgs",
            "slots": [{"name": "x", "positionalIndex": 0}, {"name": "y", "kwarg": "y"}],
            "extraKwargs": {"z": "1"},
            "deleteKwargs": ["old"],
        });
        for (source, expected) in [
            ("f(a, old=1)\n", "f(X, y=Y, z=1)\n"),
            ("f(a, old=1,)\n", "f(X, y=Y, z=1)\n"),
            ("f(a, old=1, z=2)\n", "f(X, z=1, y=Y)\n"),
            ("f(old=1)\n", "f(y=Y, z=1)\n"),
        ] {
            let answer = json!({"x": "X", "y": "Y"});
            let after = answered(&replace, source, source.trim_end(), answer).unwrap();
            assert_eq!(after, expected);
        }
    }

    #[test]
    fn a_statement_keeps_its_own_indent() {
        let source = "def f():\n    for x in y:\n        fit(\n            x,\n        )\n";
        let call = "fit(\n            x,\n        )";
        let after = answered(
            &json!({"kind": "routeSampleWeight"}),
            source,
            call,
            json!({"routing_scope": "context"}),
        );
        assert_eq!(
            after.unwrap(),
            "import sklearn\ndef f():\n    for x in y:\n        \
             with sklearn.config_context(enable_metadata_routing=True):\n            \
             fit(\n                x,\n            )\n"
        );
        let after = answered(
            &json!({"kind": "deferImportSideEffect"}),
            "for x in y:\n    run(x)\n",
            "run(x)",
            json!({"strategy": "wrap_main"}),
        );
        assert_eq!(
            after.unwrap(),
            "def main() -> None:\n    for x in y:\n        run(x)\n\n\n\
             if __name__ == \"__main__\":\n    main()\n"
        );
    }

    #[test]
    fn a_table_and_a_type_go_before_the_statement() {
        let after = answered(
            &json!({"kind": "extractLookupTable"}),
            "x = f'{a}-{b}'\n",
            "f'{a}-{b}'",
            json!({"table_name": "T", "entries": [{"key": "é\"", "value": "\u{7f}"}]}),
        );
        let table = "T = {\n    \"é\\\"\": \"\u{7f}\",\n}\n\nx = T[(a, b)]\n";
        assert_eq!(after.unwrap(), table);
        let after = answered(
            &json!({"kind": "extractTypedSchema"}),
            "def f(row: dict):\n    row[\"a\"] = 1\n    return row[\"a\"] + row[\"b\"]\n",
            "dict",
            json!({"type_name": "Row", "kind": "NamedTuple", "fields": [{"name": "a", "type": "int"}]}),
        );
        assert_eq!(
            after.unwrap(),
            "from typing import NamedTuple\nclass Row(NamedTuple):\n    a: int\n\n\n\
             def f(row: Row):\n    row[\"a\"] = 1\n    return row.a + row[\"b\"]\n"
        );
    }

    #[test]
    fn a_repeated_import_becomes_pass() {
        let spec = json!({"kind": "replaceNode", "target": "import"});
        let source = "from a import b\nimport c\n";
        for (code, expected) in [
            ("from a import b", "from a import b\npass\n"),
            ("from a import d", "from a import b\nfrom a import d\n"),
        ] {
            let after = answered(&spec, source, "import c", json!({"replacement": code}));
            assert_eq!(after.unwrap(), expected);
        }
    }
}
