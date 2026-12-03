//! JavaScript and TypeScript evidence for the harden ledger.

use std::collections::HashMap;
use std::path::Path;

use crate::javascript::{self, JsBindings};
use crate::syntax::{Node, Root};

use super::Kind;

pub(super) fn findings(root: &Root, path: &Path) -> Vec<(Kind, usize, String)> {
    let module = root.root();
    let in_test = javascript::is_test_file(path);
    let source = module.text();
    let may_have_test_import = [
        "node:test",
        "@playwright/test",
        "vitest",
        "jest",
        "mocha",
        "bun:test",
    ]
    .iter()
    .any(|framework| source.contains(framework));
    let mut test_imports = HashMap::new();
    let bindings = if in_test || may_have_test_import {
        let bindings = JsBindings::read(&module);
        if may_have_test_import {
            javascript::import_bindings(&module, |source, local, name, call| {
                let framework = match source {
                    "node:test" => TestFramework::Node,
                    "@playwright/test" => TestFramework::Playwright,
                    "vitest" | "jest" | "@jest/globals" | "mocha" | "bun:test" => {
                        TestFramework::Other
                    }
                    _ => return,
                };
                if !call.is_some_and(|call| bindings.is_local_require(call)) {
                    let import = match name {
                        "describe" | "it" | "test" => TestImport::Function(framework),
                        "default" if source == "node:test" => TestImport::Function(framework),
                        "*" => TestImport::Namespace {
                            framework,
                            callable: source == "node:test" && call.is_some(),
                        },
                        _ => return,
                    };
                    test_imports.insert(local.range().start, import);
                }
            });
        }
        Some(bindings)
    } else {
        None
    };
    let check_tests = in_test || !test_imports.is_empty();
    module
        .dfs()
        .filter_map(|node| {
            let (kind, evidence) = match node.kind().as_ref() {
                "catch_clause"
                    if node.field("body").is_some_and(|body| {
                        body.named_children().all(|child| child.kind() == "comment")
                    }) =>
                {
                    (
                        Kind::SwallowedException,
                        "An empty catch block discards the exception.".to_owned(),
                    )
                }
                "call_expression" => bindings
                    .as_ref()
                    .filter(|_| check_tests)
                    .and_then(|bindings| test_control(&node, bindings, &test_imports, path))
                    .or_else(|| fixed_timer(&node))
                    .or_else(|| in_test.then(|| private_test_assertion(&node)).flatten())?,
                "assignment_expression" if in_test => private_test_mutation(&node)?,
                _ => return None,
            };
            Some((kind, node.start_pos().line() + 1, evidence))
        })
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum TestFramework {
    Node,
    Playwright,
    Other,
}

enum TestImport {
    Function(TestFramework),
    Namespace {
        framework: TestFramework,
        callable: bool,
    },
}

fn test_framework<'t>(
    receiver: &Node<'t>,
    bindings: &JsBindings<'t>,
    imports: &HashMap<usize, TestImport>,
    path: &Path,
) -> Option<TestFramework> {
    if let (Some(owner), Some(member)) = (receiver.field("object"), receiver.field("property")) {
        if !matches!(member.text().as_ref(), "describe" | "it" | "test") {
            return None;
        }
        let namespace = bindings.lookup(&owner)?;
        return match imports.get(&namespace.name.range().start)? {
            TestImport::Namespace { framework, .. } => Some(*framework),
            TestImport::Function(_) => None,
        };
    }
    if let Some(binding) = bindings.lookup(receiver) {
        return match imports.get(&binding.name.range().start)? {
            TestImport::Function(framework)
            | TestImport::Namespace {
                framework,
                callable: true,
            } => Some(*framework),
            TestImport::Namespace { .. } => None,
        };
    }
    (javascript::is_test_file(path)
        && matches!(receiver.text().as_ref(), "describe" | "it" | "test"))
    .then_some(TestFramework::Other)
}

fn test_control<'t>(
    node: &Node<'t>,
    bindings: &JsBindings<'t>,
    test_imports: &HashMap<usize, TestImport>,
    path: &Path,
) -> Option<(Kind, String)> {
    let func = node.field("function")?;
    let argument = javascript::call_arguments(node).next();
    let member = func.field("property");
    let method = member.as_ref().map(Node::text);
    let control = match method.as_deref() {
        Some(control @ ("skip" | "todo" | "only")) => {
            let receiver = func.field("object")?;
            let framework = test_framework(&receiver, bindings, test_imports, path)?;
            if framework == TestFramework::Playwright
                && control == "skip"
                && argument.as_ref().is_some_and(|arg| arg.kind() == "false")
            {
                return None;
            }
            control.to_owned()
        }
        _ if test_framework(&func, bindings, test_imports, path) == Some(TestFramework::Node) => {
            node_test_option(node)?
        }
        _ => return None,
    };
    let title = argument.as_ref().and_then(javascript::string_literal);
    let evidence = match (control.as_str(), title) {
        ("only", Some(title)) => {
            format!("The exclusive test or suite `{title}` disables other tests.")
        }
        (_, Some(title)) => format!("The test or suite `{title}` is marked `{control}`."),
        ("only", None) => format!("The exclusive call `{}` disables other tests.", func.text()),
        _ => format!("The test or suite calls `{}`.", func.text()),
    };
    Some((Kind::DisabledTest, evidence))
}

fn node_test_option(call: &Node<'_>) -> Option<String> {
    let options = javascript::call_arguments(call)
        .take(2)
        .find(|arg| arg.kind() == "object")?;
    options.named_children().find_map(|pair| {
        let key = pair.field("key")?;
        let value = pair.field("value")?;
        let key = javascript::string_literal(&key).unwrap_or_else(|| key.text().into_owned());
        let matches = match key.as_str() {
            "skip" | "todo" => {
                value.kind() == "true"
                    || javascript::string_literal(&value).is_some_and(|reason| !reason.is_empty())
            }
            "only" => value.kind() == "true",
            _ => false,
        };
        matches.then_some(key)
    })
}

fn fixed_timer(node: &Node<'_>) -> Option<(Kind, String)> {
    let func = node.field("function")?;
    let parent = node.parent()?;
    if parent.kind() != "await_expression"
        || !matches!(func.text().as_ref(), "page.waitForTimeout" | "cy.wait")
    {
        return None;
    }
    let delay = javascript::call_arguments(node).next()?;
    if delay.kind() != "number" {
        return None;
    }
    Some((
        Kind::SleepOrRetry,
        format!(
            "An awaited `{}` waits a fixed {} ms.",
            func.text(),
            delay.text()
        ),
    ))
}

fn is_private_member_name(name: &str) -> bool {
    name.starts_with('_') && name != "_" && !(name.starts_with("__") && name.ends_with("__"))
}

fn private_member_probe(node: &Node<'_>) -> Option<String> {
    match node.kind().as_ref() {
        "member_expression" => {
            let object = node.field("object")?;
            let property = node.field("property")?;
            let obj_text = object.text();
            let prop_text = property.text();
            if obj_text == "this" {
                return None;
            }
            if is_private_member_name(&prop_text) || has_any_cast(&object) {
                return Some(node.text().into_owned());
            }
            None
        }
        "subscript_expression" => {
            let object = node.field("object")?;
            let index = node.field("index")?;
            if object.text() == "this" {
                return None;
            }
            let private_key =
                javascript::string_literal(&index).is_some_and(|key| is_private_member_name(&key));
            if private_key || has_any_cast(&object) {
                return Some(node.text().into_owned());
            }
            None
        }
        _ => None,
    }
}

fn has_any_cast(node: &Node<'_>) -> bool {
    let inner = if node.kind() == "parenthesized_expression" {
        node.named_children().next()
    } else {
        Some(node.clone())
    };
    inner.is_some_and(|expr| {
        expr.kind() == "as_expression"
            && expr
                .named_children()
                .last()
                .is_some_and(|ty| ty.text() == "any")
    })
}

fn is_js_assertion_call(func: &Node<'_>) -> bool {
    let text = func.text();
    if text == "expect" || text == "assert" {
        return true;
    }
    func.field("object")
        .is_some_and(|obj| obj.text() == "assert")
}

fn private_test_assertion(call: &Node<'_>) -> Option<(Kind, String)> {
    let func = call.field("function")?;
    if !is_js_assertion_call(&func) {
        return None;
    }
    let expr = javascript::call_arguments(call)
        .find_map(|arg| arg.dfs().find_map(|child| private_member_probe(&child)))?;
    Some((
        Kind::PrivateTestAssertion,
        format!("This test asserts on private state `{expr}` instead of observable behavior."),
    ))
}

fn private_test_mutation(assignment: &Node<'_>) -> Option<(Kind, String)> {
    let left = assignment.field("left")?;
    let expr = private_member_probe(&left)?;
    Some((
        Kind::PrivateTestAssertion,
        format!(
            "This test mutates private state `{expr}` directly instead of driving public state."
        ),
    ))
}
