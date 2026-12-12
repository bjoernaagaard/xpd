//! Narrow detector for tests that only echo a local `unittest.mock` literal `return_value`.

use std::collections::HashSet;
use std::ops::Range;

use crate::codemod::python_workspace::{binds, identifiers, label};
use crate::syntax::{self, Node, Root};

/// Canonical scalar literal value used to prove equality between `return_value` and assertion.
#[derive(Debug, Clone, PartialEq, Eq)]
enum LiteralValue {
    Integer(String),
    Float(String),
    Bool(bool),
    None,
    Str(String),
}

/// Resolved module-level `unittest.mock` constructor imports.
#[derive(Default)]
struct MockImports {
    direct_ctors: HashSet<String>,
    module_aliases: HashSet<String>,
    full_module_imported: bool,
}

/// Returns `(1-based line, function byte range, message)` for every proven local mock-return echo.
pub(crate) fn mock_return_echo_findings(root: &Root) -> Vec<(usize, Range<usize>, String)> {
    let module = root.root();
    if module
        .dfs()
        .any(|node| node.is_error() || node.is_missing() || node.kind() == "wildcard_import")
    {
        return Vec::new();
    }
    let imports = collect_mock_imports(root);
    if imports.direct_ctors.is_empty()
        && imports.module_aliases.is_empty()
        && !imports.full_module_imported
    {
        return Vec::new();
    }

    let mut findings = Vec::new();
    for child in module.children() {
        match child.kind().as_ref() {
            "function_definition" => {
                if let Some(finding) = check_test_function(&child, &imports) {
                    findings.push(finding);
                }
            }
            "class_definition" => {
                if let Some(body) = child.field("body") {
                    for member in body.children() {
                        if member.kind() == "function_definition"
                            && let Some(finding) = check_test_function(&member, &imports)
                        {
                            findings.push(finding);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    findings
}

/// Mock constructors imported by a top-level statement and bound nowhere else in the module, so
/// no conditional, fallback or local assignment can replace them.
fn collect_mock_imports(root: &Root) -> MockImports {
    let mut direct_ctors = HashSet::new();
    let mut module_aliases = HashSet::new();
    let mut full_module_imported = false;
    for stmt in root.root().children() {
        match stmt.kind().as_ref() {
            "import_from_statement" => {
                let Some(mod_name) = stmt.field("module_name") else {
                    continue;
                };
                let mod_text = mod_name.text();
                for item in stmt.field_children("name") {
                    let (orig, Some(bound)) = imported_pair(&item) else {
                        continue;
                    };
                    if mod_text == "unittest.mock" && matches!(orig.as_str(), "Mock" | "MagicMock")
                    {
                        direct_ctors.insert(bound);
                    } else if mod_text == "unittest" && orig == "mock" {
                        module_aliases.insert(bound);
                    }
                }
            }
            "import_statement" => {
                for item in stmt.field_children("name") {
                    if item.kind() == "aliased_import" {
                        if item
                            .field("name")
                            .is_some_and(|n| n.text() == "unittest.mock")
                            && let Some(alias) = item.field("alias")
                        {
                            module_aliases.insert(alias.text().into_owned());
                        }
                    } else if item.text() == "unittest.mock" {
                        full_module_imported = true;
                    }
                }
            }
            _ => {}
        }
    }
    let bound_once = |name: &str| identifiers(root, name).filter(binds).count() == 1;
    direct_ctors.retain(|name| bound_once(name));
    module_aliases.retain(|name| bound_once(name));
    full_module_imported &= bound_once("unittest");
    MockImports {
        direct_ctors,
        module_aliases,
        full_module_imported,
    }
}

fn imported_pair(item: &Node<'_>) -> (String, Option<String>) {
    if item.kind() == "aliased_import" {
        let orig = item
            .field("name")
            .map_or_else(String::new, |n| n.text().into_owned());
        let bound = item.field("alias").map(|n| n.text().into_owned());
        (orig, bound)
    } else {
        let text = item.text().into_owned();
        (text.clone(), Some(text))
    }
}

fn is_mock_ctor(callee: &Node<'_>, imports: &MockImports) -> bool {
    match callee.kind().as_ref() {
        "identifier" => imports.direct_ctors.contains(callee.text().as_ref()),
        "attribute" => {
            let Some(attr) = callee.field("attribute") else {
                return false;
            };
            if !matches!(attr.text().as_ref(), "Mock" | "MagicMock") {
                return false;
            }
            let Some(obj) = callee.field("object") else {
                return false;
            };
            (obj.kind() == "identifier" && imports.module_aliases.contains(obj.text().as_ref()))
                || (imports.full_module_imported && obj.text() == "unittest.mock")
        }
        _ => false,
    }
}

fn literal_value(node: &Node<'_>) -> Option<LiteralValue> {
    match node.kind().as_ref() {
        "integer" => Some(LiteralValue::Integer(
            node.text().replace('_', "").trim().to_owned(),
        )),
        "float" => Some(LiteralValue::Float(
            node.text().replace('_', "").trim().to_owned(),
        )),
        "true" => Some(LiteralValue::Bool(true)),
        "false" => Some(LiteralValue::Bool(false)),
        "none" => Some(LiteralValue::None),
        "string" => syntax::python_string_literal(node).map(LiteralValue::Str),
        "unary_operator" => {
            let op = node.field("operator")?.text();
            let inner = node.field("argument")?;
            if !matches!(op.as_ref(), "-" | "+") {
                return None;
            }
            let prefix = if op == "-" { "-" } else { "" };
            match inner.kind().as_ref() {
                "integer" => Some(LiteralValue::Integer(format!(
                    "{prefix}{}",
                    inner.text().replace('_', "")
                ))),
                "float" => Some(LiteralValue::Float(format!(
                    "{prefix}{}",
                    inner.text().replace('_', "")
                ))),
                _ => None,
            }
        }
        _ => None,
    }
}

fn has_only_allowed_params(func: &Node<'_>) -> bool {
    let Some(params) = func.field("parameters") else {
        return false;
    };
    let items: Vec<Node<'_>> = params
        .named_children()
        .filter(|child| !child.kind().contains("comment"))
        .collect();
    if func.parent().is_some_and(|p| p.kind() == "block") {
        items.len() == 1 && items[0].kind() == "identifier" && items[0].text() == "self"
    } else {
        items.is_empty()
    }
}

fn parse_mock_binding(
    stmt: &Node<'_>,
    imports: &MockImports,
) -> Option<(String, Range<usize>, LiteralValue, String)> {
    if stmt.kind() != "expression_statement" {
        return None;
    }
    let assign = stmt
        .named_children()
        .next()
        .filter(|n| n.kind() == "assignment")?;
    let left = assign.field("left").filter(|n| n.kind() == "identifier")?;
    let right = assign.field("right").filter(|n| n.kind() == "call")?;
    let callee = right.field("function")?;
    if !is_mock_ctor(&callee, imports) {
        return None;
    }
    let args = right.field("arguments")?;
    if args.kind() != "argument_list" {
        return None;
    }
    let items: Vec<Node<'_>> = args
        .named_children()
        .filter(|child| !child.kind().contains("comment"))
        .collect();
    let [only] = items.as_slice() else {
        return None;
    };
    if only.kind() != "keyword_argument"
        || only
            .field("name")
            .is_none_or(|n| n.text() != "return_value")
    {
        return None;
    }
    let value_node = only.field("value")?;
    let value = literal_value(&value_node)?;
    Some((
        left.text().into_owned(),
        left.range(),
        value,
        value_node.text().into_owned(),
    ))
}

fn is_pure_literal_binding(stmt: &Node<'_>) -> Option<String> {
    if stmt.kind() != "expression_statement" {
        return None;
    }
    let assign = stmt
        .named_children()
        .next()
        .filter(|n| n.kind() == "assignment")?;
    let left = assign.field("left").filter(|n| n.kind() == "identifier")?;
    let right = assign.field("right")?;
    literal_value(&right)?;
    Some(left.text().into_owned())
}

fn check_test_function(
    func: &Node<'_>,
    imports: &MockImports,
) -> Option<(usize, Range<usize>, String)> {
    if func.children().any(|child| child.kind() == "async") {
        return None;
    }
    let fn_name = func.field("name")?.text();
    if !fn_name.starts_with("test_") || !has_only_allowed_params(func) {
        return None;
    }
    let body = func.field("body")?;
    if body.dfs().any(|n| {
        matches!(
            n.kind().as_ref(),
            "lambda"
                | "yield"
                | "await"
                | "with_statement"
                | "if_statement"
                | "for_statement"
                | "while_statement"
                | "try_statement"
                | "match_statement"
                | "function_definition"
                | "class_definition"
                | "return_statement"
                | "raise_statement"
        )
    }) {
        return None;
    }

    let mut mock_binding: Option<(String, Range<usize>, LiteralValue, String)> = None;
    let mut assert_stmt: Option<Node<'_>> = None;
    let mut literal_names: Vec<String> = Vec::new();
    let mut seen_code = false;
    for stmt in body.named_children() {
        if stmt.kind().contains("comment") {
            continue;
        }
        if !seen_code && crate::python_ast::is_docstring(&stmt) {
            seen_code = true;
            continue;
        }
        seen_code = true;
        if stmt.kind() == "assert_statement" {
            if assert_stmt.is_some() {
                return None;
            }
            assert_stmt = Some(stmt);
            continue;
        }
        if let Some(binding) = parse_mock_binding(&stmt, imports) {
            if mock_binding.is_some() || assert_stmt.is_some() {
                return None;
            }
            mock_binding = Some(binding);
            continue;
        }
        let bound = is_pure_literal_binding(&stmt)?;
        if imports.direct_ctors.contains(&bound)
            || imports.module_aliases.contains(&bound)
            || literal_names.contains(&bound)
        {
            return None;
        }
        if assert_stmt.is_none() {
            literal_names.push(bound);
        }
    }

    let (mock_name, mock_def_range, expected_lit, lit_text) = mock_binding?;
    let assert_node = assert_stmt?;
    prove_echo(
        &body,
        &assert_node,
        &mock_name,
        mock_def_range,
        &literal_names,
        &expected_lit,
    )?;
    let line = func.start_pos().line() + 1;
    let message = format!(
        "`{fn_name}` only asserts that local mock `{mock_name}` returns its own configured literal `{lit_text}`. Replace it with a real operation and an independent expected result."
    );
    Some((line, func.range(), message))
}

fn prove_echo(
    body: &Node<'_>,
    assert_node: &Node<'_>,
    mock_name: &str,
    mock_def_range: Range<usize>,
    literal_names: &[String],
    expected_lit: &LiteralValue,
) -> Option<()> {
    let mut non_def_uses = Vec::new();
    for ident in body.dfs() {
        if ident.kind() != "identifier"
            || ident.text() != mock_name
            || label(&ident)
            || ident.range() == mock_def_range
        {
            continue;
        }
        if binds(&ident) {
            return None;
        }
        non_def_uses.push(ident);
    }
    let [sole_use] = non_def_uses.as_slice() else {
        return None;
    };

    let comparison = assert_node
        .named_children()
        .next()
        .filter(|n| n.kind() == "comparison_operator")?;
    let non_comment: Vec<Node<'_>> = comparison
        .children()
        .filter(|c| !c.kind().contains("comment"))
        .collect();
    let [left, op, right] = non_comment.as_slice() else {
        return None;
    };
    if op.text() != "==" {
        return None;
    }

    let literal_argument = |arg: &Node<'_>| {
        let value = if arg.kind() == "keyword_argument" {
            arg.field("value")
        } else {
            Some(arg.clone())
        };
        value.is_some_and(|value| {
            literal_value(&value).is_some()
                || value.kind() == "identifier"
                    && literal_names.iter().any(|name| *name == value.text())
                    && body
                        .dfs()
                        .filter(|n| n.kind() == "identifier" && n.text() == value.text())
                        .filter(binds)
                        .count()
                        == 1
        })
    };
    let direct_call = |expr: &Node<'_>| {
        expr.kind() == "call"
            && expr
                .field("function")
                .is_some_and(|callee| callee.range() == sole_use.range())
            && expr.field("arguments").is_some_and(|args| {
                args.kind() == "argument_list"
                    && args
                        .named_children()
                        .filter(|arg| arg.kind() != "comment")
                        .all(|arg| literal_argument(&arg))
            })
    };
    let matches_echo = (direct_call(left) && literal_value(right).as_ref() == Some(expected_lit))
        || (direct_call(right) && literal_value(left).as_ref() == Some(expected_lit));
    if !matches_echo {
        return None;
    }

    Some(())
}
