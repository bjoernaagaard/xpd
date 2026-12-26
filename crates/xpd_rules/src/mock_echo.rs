//! Narrow detector for tests that only echo a local `unittest.mock` literal `return_value`.

use std::collections::HashSet;
use std::ops::Range;

use xpd_python::query::{
    is_bound, is_docstring, is_label, is_parameter_name, python_string_literal,
};
use xpd_python::{PyNode, SynField, SynKind};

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
pub fn mock_return_echo_findings(root: PyNode<'_>) -> Vec<(usize, Range<usize>, String)> {
    let module = root;
    if module.error_count() > 0 || (module.dfs()).any(|node| node.kind() == SynKind::WildcardImport)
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
        match child.kind() {
            SynKind::FunctionDefinition => {
                if let Some(finding) = check_test_function(child, &imports) {
                    findings.push(finding);
                }
            }
            SynKind::ClassDefinition => {
                if let Some(body) = child.field(SynField::Body) {
                    for member in body.children() {
                        if member.kind() == SynKind::FunctionDefinition
                            && let Some(finding) = check_test_function(member, &imports)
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
fn collect_mock_imports(root: PyNode<'_>) -> MockImports {
    let mut direct_ctors = HashSet::new();
    let mut module_aliases = HashSet::new();
    let mut full_module_imported = false;
    for stmt in root.children() {
        match stmt.kind() {
            SynKind::ImportFromStatement => {
                let Some(mod_name) = stmt.field(SynField::ModuleName) else {
                    continue;
                };
                let mod_text = mod_name.text();
                for item in stmt.field_children(SynField::Name) {
                    let (orig, Some(bound)) = imported_pair(item) else {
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
            SynKind::ImportStatement => {
                for item in stmt.field_children(SynField::Name) {
                    if item.kind() == SynKind::AliasedImport {
                        if item
                            .field(SynField::Name)
                            .is_some_and(|n| n.text() == "unittest.mock")
                            && let Some(alias) = item.field(SynField::Alias)
                        {
                            module_aliases.insert(alias.text().to_owned());
                        }
                    } else if item.text() == "unittest.mock" {
                        full_module_imported = true;
                    }
                }
            }
            _ => {}
        }
    }
    let bound_once = |name: &str| bindings(root, name) == 1;
    direct_ctors.retain(|name| bound_once(name));
    module_aliases.retain(|name| bound_once(name));
    full_module_imported &= bound_once("unittest");
    MockImports {
        direct_ctors,
        module_aliases,
        full_module_imported,
    }
}

fn binds(identifier: PyNode<'_>) -> bool {
    is_bound(identifier) || is_parameter_name(identifier)
}

/// How often the code below `node` binds `name`.
fn bindings(node: PyNode<'_>, name: &str) -> usize {
    (node.dfs())
        .filter(|inner| inner.kind() == SynKind::Identifier && inner.text() == name)
        .filter(|inner| binds(*inner))
        .count()
}

fn imported_pair(item: PyNode<'_>) -> (String, Option<String>) {
    if item.kind() == SynKind::AliasedImport {
        let orig = item
            .field(SynField::Name)
            .map_or_else(String::new, |n| n.text().to_owned());
        let bound = item.field(SynField::Alias).map(|n| n.text().to_owned());
        (orig, bound)
    } else {
        let text = item.text().to_owned();
        (text.clone(), Some(text))
    }
}

fn is_mock_ctor(callee: PyNode<'_>, imports: &MockImports) -> bool {
    match callee.kind() {
        SynKind::Identifier => imports.direct_ctors.contains(callee.text()),
        SynKind::Attribute => {
            let Some(attr) = callee.field(SynField::Attribute) else {
                return false;
            };
            if !matches!(attr.text(), "Mock" | "MagicMock") {
                return false;
            }
            let Some(obj) = callee.field(SynField::Object) else {
                return false;
            };
            (obj.kind() == SynKind::Identifier && imports.module_aliases.contains(obj.text()))
                || (imports.full_module_imported && obj.text() == "unittest.mock")
        }
        _ => false,
    }
}

fn literal_value(node: PyNode<'_>) -> Option<LiteralValue> {
    match node.kind() {
        SynKind::Integer => Some(LiteralValue::Integer(
            node.text().replace('_', "").trim().to_owned(),
        )),
        SynKind::Float => Some(LiteralValue::Float(
            node.text().replace('_', "").trim().to_owned(),
        )),
        SynKind::True => Some(LiteralValue::Bool(true)),
        SynKind::False => Some(LiteralValue::Bool(false)),
        SynKind::NoneLiteral => Some(LiteralValue::None),
        SynKind::String => python_string_literal(node).map(LiteralValue::Str),
        SynKind::UnaryOperator => {
            let op = node.field(SynField::Operator)?.text();
            let inner = node.field(SynField::Argument)?;
            if !matches!(op, "-" | "+") {
                return None;
            }
            let prefix = if op == "-" { "-" } else { "" };
            match inner.kind() {
                SynKind::Integer => Some(LiteralValue::Integer(format!(
                    "{prefix}{}",
                    inner.text().replace('_', "")
                ))),
                SynKind::Float => Some(LiteralValue::Float(format!(
                    "{prefix}{}",
                    inner.text().replace('_', "")
                ))),
                _ => None,
            }
        }
        _ => None,
    }
}

fn has_only_allowed_params(func: PyNode<'_>) -> bool {
    let Some(params) = func.field(SynField::Parameters) else {
        return false;
    };
    let items: Vec<PyNode<'_>> = params
        .named_children()
        .filter(|child| child.kind() != SynKind::Comment)
        .collect();
    if func.parent().is_some_and(|p| p.kind() == SynKind::Block) {
        items.len() == 1 && items[0].kind() == SynKind::Identifier && items[0].text() == "self"
    } else {
        items.is_empty()
    }
}

fn parse_mock_binding(
    stmt: PyNode<'_>,
    imports: &MockImports,
) -> Option<(String, Range<usize>, LiteralValue, String)> {
    if stmt.kind() != SynKind::ExpressionStatement {
        return None;
    }
    let assign = stmt
        .named_children()
        .next()
        .filter(|n| n.kind() == SynKind::Assignment)?;
    let left = assign
        .field(SynField::Left)
        .filter(|n| n.kind() == SynKind::Identifier)?;
    let right = assign
        .field(SynField::Right)
        .filter(|n| n.kind() == SynKind::Call)?;
    let callee = right.field(SynField::Function)?;
    if !is_mock_ctor(callee, imports) {
        return None;
    }
    let args = right.field(SynField::Arguments)?;
    if args.kind() != SynKind::ArgumentList {
        return None;
    }
    let items: Vec<PyNode<'_>> = args
        .named_children()
        .filter(|child| child.kind() != SynKind::Comment)
        .collect();
    let [only] = items.as_slice() else {
        return None;
    };
    if only.kind() != SynKind::KeywordArgument
        || only
            .field(SynField::Name)
            .is_none_or(|n| n.text() != "return_value")
    {
        return None;
    }
    let value_node = only.field(SynField::Value)?;
    let value = literal_value(value_node)?;
    Some((
        left.text().to_owned(),
        left.range(),
        value,
        value_node.text().to_owned(),
    ))
}

fn is_pure_literal_binding(stmt: PyNode<'_>) -> Option<String> {
    if stmt.kind() != SynKind::ExpressionStatement {
        return None;
    }
    let assign = stmt
        .named_children()
        .next()
        .filter(|n| n.kind() == SynKind::Assignment)?;
    let left = assign
        .field(SynField::Left)
        .filter(|n| n.kind() == SynKind::Identifier)?;
    let right = assign.field(SynField::Right)?;
    literal_value(right)?;
    Some(left.text().to_owned())
}

fn check_test_function(
    func: PyNode<'_>,
    imports: &MockImports,
) -> Option<(usize, Range<usize>, String)> {
    if func
        .children()
        .any(|child| child.kind() == SynKind::TokenAsync)
    {
        return None;
    }
    let fn_name = func.field(SynField::Name)?.text();
    if !fn_name.starts_with("test_") || !has_only_allowed_params(func) {
        return None;
    }
    let body = func.field(SynField::Body)?;
    if body.dfs().any(|n| {
        matches!(
            n.kind(),
            SynKind::Lambda
                | SynKind::Yield
                | SynKind::Await
                | SynKind::WithStatement
                | SynKind::IfStatement
                | SynKind::ForStatement
                | SynKind::WhileStatement
                | SynKind::TryStatement
                | SynKind::MatchStatement
                | SynKind::FunctionDefinition
                | SynKind::ClassDefinition
                | SynKind::ReturnStatement
                | SynKind::RaiseStatement
        )
    }) {
        return None;
    }

    let mut mock_binding: Option<(String, Range<usize>, LiteralValue, String)> = None;
    let mut assert_stmt: Option<PyNode<'_>> = None;
    let mut literal_names: Vec<String> = Vec::new();
    let mut seen_code = false;
    for stmt in body.named_children() {
        if stmt.kind() == SynKind::Comment {
            continue;
        }
        if !seen_code && is_docstring(stmt) {
            seen_code = true;
            continue;
        }
        seen_code = true;
        if stmt.kind() == SynKind::AssertStatement {
            if assert_stmt.is_some() {
                return None;
            }
            assert_stmt = Some(stmt);
            continue;
        }
        if let Some(binding) = parse_mock_binding(stmt, imports) {
            if mock_binding.is_some() || assert_stmt.is_some() {
                return None;
            }
            mock_binding = Some(binding);
            continue;
        }
        let bound = is_pure_literal_binding(stmt)?;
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
        body,
        assert_node,
        &mock_name,
        mock_def_range,
        &literal_names,
        &expected_lit,
    )?;
    let line = func.line();
    let message = format!(
        "`{fn_name}` only asserts that local mock `{mock_name}` returns its own configured literal `{lit_text}`. Replace it with a real operation and an independent expected result."
    );
    Some((line, func.range(), message))
}

fn prove_echo(
    body: PyNode<'_>,
    assert_node: PyNode<'_>,
    mock_name: &str,
    mock_def_range: Range<usize>,
    literal_names: &[String],
    expected_lit: &LiteralValue,
) -> Option<()> {
    let mut non_def_uses = Vec::new();
    for ident in body.dfs() {
        if ident.kind() != SynKind::Identifier
            || ident.text() != mock_name
            || is_label(ident)
            || ident.range() == mock_def_range
        {
            continue;
        }
        if binds(ident) {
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
        .filter(|n| n.kind() == SynKind::ComparisonOperator)?;
    let non_comment: Vec<PyNode<'_>> = comparison
        .children()
        .filter(|c| c.kind() != SynKind::Comment)
        .collect();
    let [left, op, right] = non_comment.as_slice() else {
        return None;
    };
    if op.text() != "==" {
        return None;
    }

    let literal_argument = |arg: PyNode<'_>| {
        let value = if arg.kind() == SynKind::KeywordArgument {
            arg.field(SynField::Value)
        } else {
            Some(arg)
        };
        value.is_some_and(|value| {
            literal_value(value).is_some()
                || value.kind() == SynKind::Identifier
                    && literal_names.iter().any(|name| *name == value.text())
                    && bindings(body, value.text()) == 1
        })
    };
    let direct_call = |expr: PyNode<'_>| {
        expr.kind() == SynKind::Call
            && expr
                .field(SynField::Function)
                .is_some_and(|callee| callee.range() == sole_use.range())
            && expr.field(SynField::Arguments).is_some_and(|args| {
                args.kind() == SynKind::ArgumentList
                    && args
                        .named_children()
                        .filter(|arg| arg.kind() != SynKind::Comment)
                        .all(&literal_argument)
            })
    };
    let matches_echo = (direct_call(*left) && literal_value(*right).as_ref() == Some(expected_lit))
        || (direct_call(*right) && literal_value(*left).as_ref() == Some(expected_lit));
    if !matches_echo {
        return None;
    }

    Some(())
}
