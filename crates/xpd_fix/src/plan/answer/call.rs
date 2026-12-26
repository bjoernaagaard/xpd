//! Answers that change the arguments or the callee of one call.

use std::collections::BTreeMap;

use anyhow::{Context, Result, ensure};
use ruff_diagnostics::Edit;
use serde_json::Value;
use xpd_python::query::{call_receiver, code_children};
use xpd_python::{PyNode, SynField, SynKind};

use super::super::evidence::calls_method;
use super::{PlanAnswer, add_import, check_expression, quoted};
use crate::build::{CallEditor, call_around};
use crate::edit::{delete, insert, replace};
use crate::plan::{ArgSlotSpec, BindingTargetMode, RewriteTargetMode};
use crate::scope::enclosing_scope;

const NO_CALL: &str = "matched node is not inside a call";

/// Where a call takes one value.
pub(super) struct Slot<'a> {
    pub(super) keyword: Option<&'a str>,
    /// Another name of `keyword`, whose value is replaced too.
    pub(super) other_keyword: Option<&'a str>,
    pub(super) position: Option<usize>,
}

impl Slot<'_> {
    /// Passes `value` to the call around `node`, over an argument there when `may_replace`.
    pub(super) fn pass(
        &self,
        node: PyNode<'_>,
        value: &str,
        may_replace: bool,
    ) -> Result<[Edit; 1]> {
        let call = CallEditor::around(node).context(NO_CALL)?;
        let replaced = may_replace.then(|| self.replace(&call, value)).flatten();
        let edit = replaced.or_else(|| match self.keyword {
            Some(keyword) => call.add_keyword_before_unpacked(keyword, value),
            None => call.insert_positional(self.position.unwrap_or(0), value),
        });
        let name = self.keyword.unwrap_or("a positional argument");
        Ok([edit.with_context(|| format!("cannot set {name} to `{value}`"))?])
    }

    fn replace(&self, call: &CallEditor<'_>, value: &str) -> Option<Edit> {
        let keyword = |name: Option<&str>| call.set_value(name?, value);
        let old = self.position.and_then(|index| call.positional().get(index));
        keyword(self.keyword)
            .or_else(|| keyword(self.other_keyword))
            .or_else(|| Some(replace(old?.range(), value)))
    }
}

/// Fills each slot, sets `extra` keywords, and takes the keywords `deleted` out.
pub(super) fn replace_arguments(
    node: PyNode<'_>,
    slots: &[ArgSlotSpec],
    extra: &BTreeMap<String, String>,
    deleted: &[String],
    answer: &PlanAnswer,
) -> Result<Vec<Edit>> {
    let call = CallEditor::around(node).context(NO_CALL)?;
    let mut edits = Vec::new();
    let mut added: Vec<(&str, &str)> = Vec::new();
    for slot in slots {
        let Some(value) = answer.params.get(&slot.name).and_then(Value::as_str) else {
            continue;
        };
        let value = value.trim();
        check_expression(value)?;
        if slot.nested_predict {
            let input = predict_input(call.call());
            edits.extend(input.map(|input| replace(input.range(), value)));
            continue;
        }
        let keyword = slot.kwarg.as_deref();
        let old = (slot.positional_index).and_then(|index| call.positional().get(index));
        if let Some(edit) = keyword.and_then(|name| call.set_value(name, value)) {
            edits.push(edit);
        } else if let Some(old) = old {
            edits.push(replace(old.range(), value));
        } else if let Some(name) = keyword {
            added.push((name, value));
        } else if let Some(index) = slot.positional_index {
            edits.extend(call.insert_positional(index, value));
        }
    }
    for (name, value) in extra {
        if let Some(edit) = call.set_value(name, value) {
            edits.push(edit);
        } else if call.keyword(name).is_none() {
            added.push((name, value));
        }
    }
    let removed: Vec<Edit> = (deleted.iter())
        .filter_map(|name| remove_keyword(&call, name))
        .collect();
    let added: Vec<String> = (added.iter())
        .map(|(name, value)| format!("{name}={value}"))
        .collect();
    let added = added.join(", ");
    let list = call.call().field(SynField::Arguments).context(NO_CALL)?;
    let inside = list.range().start + 1..list.range().end - 1;
    let removes_all = !call.arguments().is_empty() && removed.len() >= call.arguments().len();
    if removes_all && !added.is_empty() {
        return Ok(vec![replace(inside, added)]);
    }
    edits.extend(removed);
    if !added.is_empty() {
        let gap = match call.arguments().last() {
            None => "",
            Some(last) if has_comma(&node.source()[last.range().end..inside.end]) => " ",
            Some(_) => ", ",
        };
        edits.push(insert(inside.end, format!("{gap}{added}")));
    }
    ensure!(!edits.is_empty(), "replace-call-args produced no edits");
    Ok(edits)
}

/// Whether `text` has a comma outside its comments.
fn has_comma(text: &str) -> bool {
    text.lines().any(|line| {
        line.split('#')
            .next()
            .is_some_and(|code| code.contains(','))
    })
}

/// Takes `name=value` out with the comma before or after it. A comma at the end of the arguments
/// stays, so that [`replace_arguments`] can add others after it.
fn remove_keyword(call: &CallEditor<'_>, name: &str) -> Option<Edit> {
    let keyword = call.keyword(name)?;
    let index = (call.arguments().iter()).position(|argument| *argument == keyword)?;
    let range = keyword.range();
    if let Some(next) = call.arguments().get(index + 1) {
        return Some(delete(range.start..next.range().start));
    }
    let Some(before) = index.checked_sub(1) else {
        let list = call.call().field(SynField::Arguments)?.range();
        return Some(delete(list.start + 1..list.end - 1));
    };
    let before = call.arguments()[before].range().end;
    let comma = keyword.source()[before..range.start].find(',')?;
    Some(delete(before + comma..range.end))
}

/// What the first call of `predict`, `predict_proba` or `decision_function` in `call` reads.
fn predict_input(call: PyNode<'_>) -> Option<PyNode<'_>> {
    (call.dfs().skip(1))
        .filter(|inner| calls_method(*inner, &["predict", "predict_proba", "decision_function"]))
        .find_map(|inner| arguments(inner).next())
}

/// Passes a keyword to the call that made the receiver, or to `super().__init__` of the class.
pub(super) fn pass_to_binding(
    node: PyNode<'_>,
    keyword: &str,
    mode: BindingTargetMode,
    answer: &PlanAnswer,
) -> Result<[Edit; 1]> {
    let value = answer.expression("expr")?;
    let target = match mode {
        BindingTargetMode::ReceiverCtor => {
            let receiver = call_around(node)
                .and_then(call_receiver)
                .context("matched call has no receiver")?
                .text();
            constructor(node, receiver)
                .with_context(|| format!("cannot find constructor binding for `{receiver}`"))?
        }
        BindingTargetMode::EnclosingInit => (node.ancestors())
            .find(|around| around.kind() == SynKind::ClassDefinition)
            .and_then(|class| class.dfs().find(|call| calls_method(*call, &["__init__"])))
            .context("cannot find super().__init__(...) in class")?,
    };
    let edit = CallEditor::new(target).and_then(|call| {
        (call.set_value(keyword, value))
            .or_else(|| call.add_keyword_before_unpacked(keyword, value))
    });
    Ok([edit.with_context(|| format!("cannot set `{keyword}={value}` on target call"))?])
}

/// The last call before `node` in its scope whose result `name` holds.
fn constructor<'t>(node: PyNode<'t>, name: &str) -> Option<PyNode<'t>> {
    (enclosing_scope(node).dfs())
        .filter(|assignment| {
            assignment.kind() == SynKind::Assignment
                && assignment.range().end <= node.range().start
                && (assignment.field(SynField::Left)).is_some_and(|left| left.text() == name)
        })
        .filter_map(|assignment| assignment.field(SynField::Right))
        .filter(|value| value.kind() == SynKind::Call)
        .last()
}

pub(super) fn enum_dtype(node: PyNode<'_>, answer: &PlanAnswer) -> Result<[Edit; 1]> {
    let categories = (answer.list("categories")?.iter())
        .map(|category| Some(quoted(category.as_str()?)))
        .collect::<Option<Vec<_>>>()
        .context("every category must be a string")?;
    let kind = format!("pl.Enum([{}])", categories.join(", "));
    let call = CallEditor::around(node).context(NO_CALL)?;
    let edit = call.set_value("dtype", &kind);
    Ok([edit.context("cannot find `dtype=` argument")?])
}

fn arguments(call: PyNode<'_>) -> impl Iterator<Item = PyNode<'_>> {
    (call.field(SynField::Arguments).into_iter()).flat_map(code_children)
}

pub(super) fn rewrite(
    node: PyNode<'_>,
    mode: RewriteTargetMode,
    answer: &PlanAnswer,
) -> Result<Vec<Edit>> {
    let call = || call_around(node).context(NO_CALL);
    match mode {
        RewriteTargetMode::WaldTestRestrictions => {
            let restrictions = answer.expression("restrictions")?;
            let call = call()?;
            let model = call_receiver(call).context("matched call has no receiver")?;
            let code = format!("{}.wald_test({restrictions}, scalar=True)", model.text());
            Ok(vec![replace(call.range(), code)])
        }
        RewriteTargetMode::ShapBarPlot => {
            let mut passed = vec![answer.expression("expr")?];
            let call = call()?;
            passed.extend(
                arguments(call)
                    .filter(|argument| {
                        argument.kind() == SynKind::KeywordArgument
                            && (argument.field(SynField::Name))
                                .is_some_and(|name| matches!(name.text(), "max_display" | "show"))
                    })
                    .map(PyNode::text),
            );
            let code = format!("shap.plots.bar({})", passed.join(", "));
            Ok(vec![replace(call.range(), code)])
        }
        RewriteTargetMode::Iv2sls => {
            let exog = answer.expression("exog")?;
            let endog = answer.expression("endog")?;
            let instruments = answer.expression("instruments")?;
            let call = call()?;
            let dependent = arguments(call)
                .next()
                .context("missing dependent argument")?
                .text();
            let code = format!("IV2SLS({dependent}, {exog}, {endog}, {instruments})");
            let import = (!node.source().contains("IV2SLS"))
                .then(|| add_import(node, "from linearmodels.iv import IV2SLS"));
            Ok((import.into_iter())
                .chain([replace(call.range(), code)])
                .collect())
        }
        RewriteTargetMode::ReplaceMapeMetric => {
            let metric = answer.choice("metric", &["mae", "mase", "rmsse"])?;
            let name = (node.dfs())
                .find(|name| name.kind() == SynKind::Identifier && name.text() == "mape")
                .context("cannot locate `mape` identifier")?;
            Ok(vec![replace(name.range(), metric)])
        }
        RewriteTargetMode::BootstrapBagging => bagging(node, answer),
    }
}

/// Fits a bagging estimator in place of the loop `node` over bootstrap samples.
fn bagging(node: PyNode<'_>, answer: &PlanAnswer) -> Result<Vec<Edit>> {
    let class = answer.choice("bagging_class", &["BaggingRegressor", "BaggingClassifier"])?;
    let estimator = (node.dfs())
        .find(|call| calls_method(*call, &["fit"]))
        .and_then(call_receiver)
        .context("cannot find .fit(...) inside bootstrap loop")?
        .text();
    let rounds = (node.dfs())
        .find(|call| {
            call.kind() == SynKind::Call
                && (call.field(SynField::Function)).is_some_and(|name| name.text() == "range")
        })
        .and_then(|call| arguments(call).next())
        .map_or("100", PyNode::text);
    let code =
        format!("{class}(estimator={estimator}, n_estimators={rounds}, bootstrap=True, n_jobs=-1)");
    let import = (!node.source().contains(class))
        .then(|| add_import(node, &format!("from sklearn.ensemble import {class}")));
    Ok((import.into_iter())
        .chain([replace(node.range(), code)])
        .collect())
}
