//! Answers that change a chain of method calls.

use anyhow::{Context, Result};
use ruff_diagnostics::Edit;
use xpd_python::query::{call_receiver, called_method_name, code_children, keyword_arg};
use xpd_python::{PyNode, SynField, SynKind};

use super::super::evidence::calls_method;
use super::PlanAnswer;
use crate::build::{CallEditor, call_around};
use crate::edit::{insert, replace};
use crate::plan::ChainMethodMode;

const NO_RECEIVER: &str = "matched call has no receiver";

/// Calls `method` on what `receiver` gives.
fn call_after(receiver: PyNode<'_>, method: &str, arguments: &str) -> Edit {
    insert(receiver.range().end, format!(".{method}({arguments})"))
}

pub(super) fn edit(
    node: PyNode<'_>,
    mode: ChainMethodMode,
    method: Option<&str>,
    answer: &PlanAnswer,
) -> Result<[Edit; 1]> {
    let call = call_around(node).context("matched node is not inside a call")?;
    let receiver = || call_receiver(call).context(NO_RECEIVER);
    let edit = match mode {
        ChainMethodMode::InsertBeforeHead => {
            let expression = answer.expression("expr")?;
            let sorted = (call.dfs())
                .find(|call| calls_method(*call, &["head"]))
                .and_then(call_receiver)
                .context("cannot find .head(...) in chain")?;
            call_after(sorted, method.unwrap_or("sort"), expression)
        }
        ChainMethodMode::PrependBeforeCall => {
            let expression = answer.expression("expr")?;
            call_after(receiver()?, method.unwrap_or("asfreq"), expression)
        }
        ChainMethodMode::StackToMelt => stack_to_melt(call, answer)?,
        ChainMethodMode::PolarsUpsample => {
            let time = answer.expression("time_column")?;
            let every = answer.expression("every")?;
            let arguments = format!("time_column={time}, every={every}");
            call_after(receiver()?, "upsample", &arguments)
        }
        ChainMethodMode::PolarsRollingBy => {
            let by = answer.expression("by")?;
            let window = answer.expression("window_size")?;
            let receiver = receiver()?.text();
            let method = called_method_name(call).context(NO_RECEIVER)?;
            let code = format!("{receiver}.{method}_by(by={by}, window_size={window})");
            replace(call.range(), code)
        }
        ChainMethodMode::GroupbyRolling => groupby_rolling(call, answer)?,
        ChainMethodMode::GroupedTimeLag => grouped_time_lag(call, answer)?,
        ChainMethodMode::CalendarFreqLag => {
            let frequency = answer.expression("freq")?;
            let receiver = receiver()?;
            let takes_frequency =
                calls_method(call, &["shift", "pct_change"]) && keyword_arg(call, "freq").is_none();
            (takes_frequency.then(|| CallEditor::new(call)).flatten())
                .and_then(|call| call.add_keyword_before_unpacked("freq", frequency))
                .unwrap_or_else(|| call_after(receiver, "asfreq", frequency))
        }
    };
    Ok([edit])
}

fn stack_to_melt(call: PyNode<'_>, answer: &PlanAnswer) -> Result<Edit> {
    let name = answer.expression("var_name")?;
    let value = answer.expression("value_name")?;
    let set_index = (call.dfs())
        .find(|call| calls_method(*call, &["set_index"]))
        .context("cannot find .set_index(...) in chain")?;
    let frame = call_receiver(set_index).context(NO_RECEIVER)?.text();
    let ids = (set_index.field(SynField::Arguments))
        .and_then(|arguments| code_children(arguments).next())
        .context("missing id_vars in .set_index")?
        .text();
    let code = format!("{frame}.melt(id_vars={ids}, var_name={name}, value_name={value})");
    Ok(replace(call.range(), code))
}

/// `frame[column]` as the code of the frame and `[column]`, and any other value as itself.
fn split_column(value: PyNode<'_>) -> Result<(&str, String)> {
    if value.kind() != SynKind::Subscript {
        return Ok((value.text(), String::new()));
    }
    let frame = (value.field(SynField::Value)).context("missing frame before subscript")?;
    let column = (value.field(SynField::Subscript)).context("missing column subscript")?;
    Ok((frame.text(), format!("[{}]", column.text())))
}

/// Runs `call`, a `.rolling(...)`, and the method after it on each group.
fn groupby_rolling(call: PyNode<'_>, answer: &PlanAnswer) -> Result<Edit> {
    let group = answer.expression("group_col")?;
    let (frame, column) = split_column(call_receiver(call).context(NO_RECEIVER)?)?;
    let window = (call.field(SynField::Arguments))
        .context("missing .rolling arguments")?
        .text();
    let outer = (call.parent())
        .filter(|parent| parent.kind() == SynKind::Attribute)
        .and_then(PyNode::parent)
        .filter(|outer| outer.kind() == SynKind::Call);
    let aggregate = outer.and_then(|outer| {
        let arguments = outer.field(SynField::Arguments)?.text();
        Some(format!(".{}{arguments}", called_method_name(outer)?))
    });
    let code = format!(
        "{frame}.groupby({group}){column}.transform(lambda values: values.rolling{window}{})",
        aggregate.unwrap_or_default()
    );
    Ok(replace(outer.unwrap_or(call).range(), code))
}

/// Sorts by time before `call`, a lag, or before the `fit` of the model that `call` makes.
fn grouped_time_lag(call: PyNode<'_>, answer: &PlanAnswer) -> Result<Edit> {
    let id = answer.expression("id_col")?;
    let time = answer.expression("time_col")?;
    let sorted = format!("sort_values([{id}, {time}])");
    if let Some(receiver) = call_receiver(call) {
        let (frame, column) = split_column(receiver)?;
        let code = format!("{frame}.{sorted}.groupby({id}){column}");
        return Ok(replace(receiver.range(), code));
    }
    let model = (call.parent())
        .filter(|parent| parent.kind() == SynKind::Assignment)
        .and_then(|assignment| assignment.field(SynField::Left))
        .context("MLForecast call is not assigned to a model variable")?
        .text();
    let fit = (call.root().dfs())
        .find(|fit| {
            calls_method(*fit, &["fit"])
                && call_receiver(*fit).is_some_and(|receiver| receiver.text() == model)
        })
        .context("cannot locate matching model.fit(...) call")?;
    let first = || {
        code_children(fit.field(SynField::Arguments)?)
            .find(|argument| argument.kind() != SynKind::KeywordArgument)
    };
    let frame = keyword_arg(fit, "df")
        .or_else(first)
        .context("missing dataframe argument in model.fit(...)")?;
    Ok(replace(frame.range(), format!("{}.{sorted}", frame.text())))
}
