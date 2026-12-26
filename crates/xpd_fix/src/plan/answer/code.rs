//! Answers that add statements and types, or change one expression.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use anyhow::{Context, Result, ensure};
use ruff_diagnostics::Edit;
use xpd_python::query::{call_receiver, python_string_literal};
use xpd_python::{PyNode, SynField, SynKind};

use super::super::evidence::{is_typed_parameter, parameter_name, top_level_statement};
use super::{
    PlanAnswer, add_import, check_expression, check_identifier, entry_text, imports_member, quoted,
};
use crate::build::{Render, StmtEditor, call_around};
use crate::edit::{insert, replace};
use crate::plan::SchemaTargetMode;

const NOT_TOP_LEVEL: &str = "matched node is not inside a statement of the module";

/// The statement around `node` that a plan can put code before.
fn statement_around(node: PyNode<'_>) -> Result<StmtEditor<'_>> {
    node.ancestors()
        .chain([node])
        .filter(|around| {
            matches!(
                around.kind(),
                SynKind::ExpressionStatement
                    | SynKind::ReturnStatement
                    | SynKind::ForStatement
                    | SynKind::WithStatement
                    | SynKind::ImportStatement
                    | SynKind::ImportFromStatement
            )
        })
        .find_map(StmtEditor::new)
        .context("cannot locate enclosing statement")
}

pub(super) fn insert_before(
    node: PyNode<'_>,
    template: &str,
    answer: &PlanAnswer,
) -> Result<[Edit; 1]> {
    let expression = answer.expression("expr")?;
    let mut code = template.to_owned();
    if template.contains("{receiver}") {
        let receiver =
            (call_around(node).and_then(call_receiver)).context("matched call has no receiver")?;
        code = code.replace("{receiver}", receiver.text());
    }
    let code = code.replace("{expr}", expression);
    Ok([statement_around(node)?.insert_before(&code)])
}

/// Adds the import of `name` from `typing` unless the file has it.
fn import_typing(node: PyNode<'_>, name: &str) -> Option<Edit> {
    (!imports_member(node, "typing", name))
        .then(|| add_import(node, &format!("from typing import {name}")))
}

/// Declares a type with the fields of the dictionary that `node` is, or is the type of.
pub(super) fn extract_schema(
    node: PyNode<'_>,
    mode: SchemaTargetMode,
    answer: &PlanAnswer,
) -> Result<Vec<Edit>> {
    let name = answer.identifier("type_name")?;
    let kind = answer.choice("kind", &["TypedDict", "NamedTuple"])?;
    let mut fields = BTreeMap::new();
    let mut class = format!("class {name}({kind}):\n");
    for entry in answer.objects("fields")? {
        let field = entry_text(entry, "name")?;
        let kind = entry_text(entry, "type").unwrap_or("Any");
        check_identifier(field)?;
        check_expression(kind)?;
        let _ = writeln!(class, "    {field}: {kind}");
        fields.insert(field, kind);
    }
    class.push_str("\n\n");
    let top = top_level_statement(node).context(NOT_TOP_LEVEL)?;
    let used = match mode {
        SchemaTargetMode::WrapJsonReturn => format!("{name}(**{})", node.text()),
        SchemaTargetMode::Annotation => name.to_owned(),
    };
    let mut edits: Vec<Edit> = import_typing(node, kind).into_iter().collect();
    edits.push(insert(top.range().start, class));
    edits.push(replace(node.range(), used));
    if kind == "NamedTuple"
        && let Some(parameter) = node.ancestors().find(is_typed_parameter)
        && let Some(parameter) = parameter_name(parameter)
        && let Some(function) =
            (node.ancestors()).find(|around| around.kind() == SynKind::FunctionDefinition)
    {
        let read = |read: PyNode<'_>| {
            let is_written = read.is_field(SynField::Left)
                && (read.parent()).is_some_and(|parent| parent.kind() == SynKind::Assignment);
            let of_parameter = read.kind() == SynKind::Subscript
                && (read.field(SynField::Value)).is_some_and(|value| value.text() == parameter);
            let key = python_string_literal(read.field(SynField::Subscript)?)?;
            (of_parameter && !is_written && fields.contains_key(key.as_str()))
                .then(|| replace(read.range(), format!("{parameter}.{key}")))
        };
        edits.extend(function.dfs().filter_map(read));
    }
    Ok(edits)
}

/// Declares a type for each identifier that the function `node` takes.
pub(super) fn add_new_types(node: PyNode<'_>, answer: &PlanAnswer) -> Result<Vec<Edit>> {
    let mut types = BTreeMap::new();
    let mut declarations = String::new();
    for entry in answer.objects("types")? {
        let parameter = entry_text(entry, "param")?;
        let name = entry_text(entry, "type_name")?;
        let base = entry_text(entry, "base_type").unwrap_or("str");
        check_identifier(parameter)?;
        check_identifier(name)?;
        check_expression(base)?;
        let _ = writeln!(declarations, "{name} = NewType(\"{name}\", {base})");
        types.insert(parameter, name);
    }
    declarations.push('\n');
    let top = top_level_statement(node).context(NOT_TOP_LEVEL)?;
    let mut edits: Vec<Edit> = import_typing(node, "NewType").into_iter().collect();
    edits.push(insert(top.range().start, declarations));
    edits.extend(
        (node.field(SynField::Parameters).into_iter())
            .flat_map(PyNode::named_children)
            .filter(is_typed_parameter)
            .filter_map(|parameter| {
                let name = types.get(parameter_name(parameter)?)?;
                Some(replace(parameter.field(SynField::Type)?.range(), *name))
            }),
    );
    Ok(edits)
}

/// The nearest `kind` that is `node` or stands around it.
fn expression_around(node: PyNode<'_>, kind: SynKind) -> Result<PyNode<'_>> {
    (std::iter::once(node).chain(node.ancestors()))
        .find(|around| around.kind() == kind)
        .with_context(|| format!("matched node is not inside a {}", kind.name()))
}

pub(super) fn cast_operand(node: PyNode<'_>, answer: &PlanAnswer) -> Result<[Edit; 1]> {
    let side = match answer.choice("side", &["left", "right"])? {
        "left" => SynField::Left,
        _ => SynField::Right,
    };
    let dtype = answer.expression("dtype")?;
    let operand = expression_around(node, SynKind::BinaryOperator)?
        .field(side)
        .context("missing binary operand")?;
    let code = format!("({}).cast({dtype})", operand.text());
    Ok([replace(operand.range(), code)])
}

pub(super) fn scale_operand(node: PyNode<'_>, answer: &PlanAnswer) -> Result<[Edit; 1]> {
    let side = answer.choice("side", &["left", "right"])?;
    let factor = answer.expression("factor")?;
    let operands: Vec<PyNode<'_>> = expression_around(node, SynKind::ComparisonOperator)?
        .named_children()
        .collect();
    let [first, .., last] = operands.as_slice() else {
        anyhow::bail!("comparison needs two operands");
    };
    let operand = if side == "left" { first } else { last };
    let code = format!("({factor}) * ({})", operand.text());
    Ok([replace(operand.range(), code)])
}

/// The first string that is `node` or stands in it.
fn string_in(node: PyNode<'_>) -> Result<PyNode<'_>> {
    (node.dfs().find(|node| node.kind() == SynKind::String)).context("cannot find a string")
}

pub(super) fn prepend_text(node: PyNode<'_>, answer: &PlanAnswer) -> Result<[Edit; 1]> {
    let prefix = answer.text("prefix")?;
    ensure!(
        !prefix.is_empty() && !prefix.contains(['{', '}', '\n']),
        "prefix must be a non-empty single-line static string without braces"
    );
    let start = (string_in(node)?.children())
        .find(|child| child.kind() == SynKind::StringStart)
        .context("the string has no start")?;
    Ok([insert(start.range().end, prefix)])
}

/// Looks the text up in a table, by the values that the f-string has in it.
pub(super) fn extract_table(node: PyNode<'_>, answer: &PlanAnswer) -> Result<[Edit; 2]> {
    let name = answer.identifier("table_name")?;
    let mut table = format!("{name} = {{\n");
    for entry in answer.objects("entries")? {
        let key = quoted(entry_text(entry, "key")?);
        let value = quoted(entry_text(entry, "value")?);
        let _ = writeln!(table, "    {key}: {value},");
    }
    table.push_str("}\n\n");
    let top = top_level_statement(node).context(NOT_TOP_LEVEL)?;
    let text = string_in(node)?;
    let values: Vec<&str> = (text.dfs())
        .filter(|part| part.kind() == SynKind::Interpolation)
        .filter_map(|part| Some(part.field(SynField::Expression)?.text()))
        .collect();
    let key = match values.as_slice() {
        [] => "\"default\"".to_owned(),
        [only] => (*only).to_owned(),
        several => format!("({})", several.join(", ")),
    };
    Ok([
        insert(top.range().start, table),
        replace(text.range(), format!("{name}[{key}]")),
    ])
}

pub(super) fn route_sample_weight(node: PyNode<'_>, answer: &PlanAnswer) -> Result<Vec<Edit>> {
    let scope = answer.choice("routing_scope", &["context", "global"])?;
    let around = statement_around(node)?;
    let has_sklearn = node.root().dfs().any(|import| match import.kind() {
        SynKind::ImportStatement => import.text().contains("sklearn"),
        SynKind::ImportFromStatement => {
            (import.field(SynField::ModuleName)).is_some_and(|module| module.text() == "sklearn")
        }
        _ => false,
    });
    let edit = if scope == "global" {
        around.insert_before("sklearn.set_config(enable_metadata_routing=True)")
    } else {
        let indent = format!("{}    ", around.indent());
        let code = Render::new()
            .text("with sklearn.config_context(enable_metadata_routing=True):\n")
            .text(&indent)
            .copy_at_indent(around.statement(), &indent)
            .finish();
        replace(around.statement().range(), code)
    };
    let import = (!has_sklearn).then(|| add_import(node, "import sklearn"));
    Ok(import.into_iter().chain([edit]).collect())
}

/// Keeps a statement of the module from running when somebody imports the module.
pub(super) fn defer(node: PyNode<'_>, answer: &PlanAnswer) -> Result<[Edit; 1]> {
    let strategies = ["guard_main", "wrap_main", "wrap_helper"];
    let strategy = answer.choice("strategy", &strategies)?;
    let name = answer.identifier_or("func_name", "main")?;
    let statement = top_level_statement(node).context(NOT_TOP_LEVEL)?;
    let body = Render::new()
        .text("    ")
        .copy_at_indent(statement, "    ")
        .finish();
    let guard = "if __name__ == \"__main__\":\n";
    let code = match strategy {
        "guard_main" => format!("{guard}{body}"),
        "wrap_main" => format!("def {name}() -> None:\n{body}\n\n\n{guard}    {name}()"),
        _ => format!("def {name}() -> None:\n{body}"),
    };
    Ok([replace(statement.range(), code)])
}
