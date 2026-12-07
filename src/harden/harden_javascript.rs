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
                "call_expression" => bindings
                    .as_ref()
                    .filter(|_| check_tests)
                    .and_then(|bindings| test_control(&node, bindings, &test_imports, path))
                    .or_else(|| fixed_timer(&node))?,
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
    let title = argument.as_ref().and_then(javascript::js_string_literal);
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
        let key = javascript::js_string_literal(&key).unwrap_or_else(|| key.text().into_owned());
        let matches = match key.as_str() {
            "skip" | "todo" => {
                value.kind() == "true"
                    || javascript::js_string_literal(&value)
                        .is_some_and(|reason| !reason.is_empty())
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
