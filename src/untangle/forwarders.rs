//! Same-module forwarders that give one behavior two public names: a method that only hands its
//! arguments and `self` attributes to a module function, or a function that only builds a module
//! class and calls one of its methods.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::repo_tree::FindingPlace;
use crate::syntax::Node;
use crate::zones::Zone;

use super::python_facts::{SurveyedModule, is_init_py, node_line};
use super::{Finding, UntangleKind};

/// Which side of the pair forwards to the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Direction {
    /// A method whose body only calls a top-level function of the module.
    MethodToFunction,
    /// A top-level function whose body only builds a module class and calls one method.
    FunctionToMethod,
}

/// One forwarding method or function, before the export check.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Forwarder {
    pub(super) direction: Direction,
    pub(super) class_name: String,
    pub(super) method: String,
    pub(super) function: String,
    /// The line of the forwarding `def`.
    pub(super) line: usize,
}

/// The forwarding methods and functions among the top-level definitions of `module`.
pub(super) fn forwarders(module: &Node<'_>) -> Vec<Forwarder> {
    let mut functions = HashSet::new();
    let mut classes = Vec::new();
    let mut plain_functions = Vec::new();
    for item in module.named_children() {
        let decorated = item.kind() == "decorated_definition";
        let Some(definition) = (if decorated {
            item.field("definition")
        } else {
            Some(item.clone())
        }) else {
            continue;
        };
        let Some(name) = definition
            .field("name")
            .map(|name| name.text().into_owned())
        else {
            continue;
        };
        match definition.kind().as_ref() {
            "function_definition" => {
                functions.insert(name.clone());
                if !decorated {
                    plain_functions.push((name, definition));
                }
            }
            "class_definition" => classes.push((name, definition)),
            _ => {}
        }
    }
    let class_names: HashSet<String> = classes.iter().map(|(name, _)| name.clone()).collect();
    let mut found = Vec::new();
    for (class_name, class) in &classes {
        let Some(body) = class.field("body") else {
            continue;
        };
        for method in body.named_children() {
            if method.kind() != "function_definition" {
                continue;
            }
            if let Some((name, function)) = method_forward(&method, &functions) {
                found.push(Forwarder {
                    direction: Direction::MethodToFunction,
                    class_name: class_name.clone(),
                    method: name,
                    function,
                    line: node_line(&method),
                });
            }
        }
    }
    for (name, function) in &plain_functions {
        if let Some((class_name, method)) = function_forward(function, &class_names) {
            found.push(Forwarder {
                direction: Direction::FunctionToMethod,
                class_name,
                method,
                function: name.clone(),
                line: node_line(function),
            });
        }
    }
    found
}

/// The method name and target function when `method` is a public method whose only statement
/// calls a top-level function of the module with parameters, `self` attributes, and literals.
fn method_forward(method: &Node<'_>, functions: &HashSet<String>) -> Option<(String, String)> {
    let name = method.field("name")?.text().into_owned();
    if name.starts_with('_') || is_async(method) {
        return None;
    }
    let params = parameter_names(method)?;
    let receiver = params.first()?.clone();
    let call = only_call(method)?;
    let callee = call.field("function")?;
    if callee.kind() != "identifier" {
        return None;
    }
    let target = callee.text().into_owned();
    if !functions.contains(&target) || params.contains(&target) {
        return None;
    }
    let passes_through = |arg: &Node<'_>| {
        arg.kind() == "attribute"
            && arg.field("object").is_some_and(|object| {
                object.kind() == "identifier" && object.text() == receiver.as_str()
            })
    };
    plain_arguments(&call, &params, &passes_through).then_some((name, target))
}

/// The class and method names when `function` only builds a module class and calls one public
/// method on it, either chained or through one local name.
fn function_forward(function: &Node<'_>, classes: &HashSet<String>) -> Option<(String, String)> {
    let name = function.field("name")?.text();
    if name.starts_with('_') || is_async(function) {
        return None;
    }
    let params = parameter_names(function)?;
    let statements = executable_statements(function)?;
    let (construct, invoke) = match statements.as_slice() {
        [only] => {
            let call = statement_call(only)?;
            let callee = call.field("function")?;
            if callee.kind() != "attribute" {
                return None;
            }
            (callee.field("object")?, call)
        }
        [first, second] => {
            let assignment = (first.kind() == "expression_statement")
                .then(|| first.named_children().next())
                .flatten()
                .filter(|node| node.kind() == "assignment" && node.field("type").is_none())?;
            let local = assignment.field("left")?;
            if local.kind() != "identifier" || params.contains(&local.text().into_owned()) {
                return None;
            }
            let call = statement_call(second)?;
            let callee = call.field("function")?;
            let receiver = callee.field("object")?;
            if callee.kind() != "attribute"
                || receiver.kind() != "identifier"
                || receiver.text() != local.text()
            {
                return None;
            }
            (assignment.field("right")?, call)
        }
        _ => return None,
    };
    if construct.kind() != "call" {
        return None;
    }
    let class = construct.field("function")?;
    let class_name = class.text().into_owned();
    if class.kind() != "identifier" || !classes.contains(&class_name) {
        return None;
    }
    let method = invoke
        .field("function")?
        .field("attribute")?
        .text()
        .into_owned();
    let no_extra = |_: &Node<'_>| false;
    let plain = !method.starts_with('_')
        && plain_arguments(&construct, &params, &no_extra)
        && plain_arguments(&invoke, &params, &no_extra);
    plain.then_some((class_name, method))
}

fn is_async(definition: &Node<'_>) -> bool {
    definition.children().any(|child| child.kind() == "async")
}

/// The names of the formal parameters of `definition`, including `*args` and `**kwargs`.
fn parameter_names(definition: &Node<'_>) -> Option<Vec<String>> {
    let mut names = Vec::new();
    for parameter in definition.field("parameters")?.named_children() {
        let name = match parameter.kind().as_ref() {
            "identifier" => parameter.clone(),
            "typed_parameter" | "list_splat_pattern" | "dictionary_splat_pattern" => parameter
                .named_children()
                .find(|child| child.kind() == "identifier")
                .or_else(|| parameter.child(0))?,
            "default_parameter" | "typed_default_parameter" => parameter.field("name")?,
            _ => continue,
        };
        if name.kind() == "identifier" {
            names.push(name.text().into_owned());
        }
    }
    Some(names)
}

/// The statements of the body of `definition` without comments and its docstring.
fn executable_statements<'t>(definition: &Node<'t>) -> Option<Vec<Node<'t>>> {
    let body = definition.field("body")?;
    Some(
        body.named_children()
            .filter(|child| {
                !child.kind().contains("comment") && !crate::python_ast::is_docstring(child)
            })
            .collect(),
    )
}

/// The call of the single `return` or expression statement of `definition`.
fn only_call<'t>(definition: &Node<'t>) -> Option<Node<'t>> {
    match executable_statements(definition)?.as_slice() {
        [only] => statement_call(only),
        _ => None,
    }
}

/// The call that a `return` or expression statement consists of.
fn statement_call<'t>(statement: &Node<'t>) -> Option<Node<'t>> {
    if !matches!(
        statement.kind().as_ref(),
        "return_statement" | "expression_statement"
    ) {
        return None;
    }
    statement
        .named_children()
        .next()
        .filter(|node| node.kind() == "call")
}

/// Whether every argument of `call` is a parameter, a literal, a splat of a parameter, or a node
/// `extra` accepts, each passed as is or by keyword.
fn plain_arguments(call: &Node<'_>, params: &[String], extra: &dyn Fn(&Node<'_>) -> bool) -> bool {
    let Some(arguments) = call.field("arguments") else {
        return false;
    };
    if arguments.kind() != "argument_list" {
        return false;
    }
    let plain_value = |value: &Node<'_>| {
        (value.kind() == "identifier" && params.iter().any(|param| *param == value.text()))
            || is_literal(value)
            || extra(value)
    };
    arguments
        .named_children()
        .all(|argument| match argument.kind().as_ref() {
            "comment" => true,
            "keyword_argument" => argument.field("value").is_some_and(|v| plain_value(&v)),
            "list_splat" | "dictionary_splat" => argument
                .named_children()
                .next()
                .is_some_and(|v| plain_value(&v)),
            _ => plain_value(&argument),
        })
}

/// Whether `node` is a number, bool, `None`, or a string without interpolation.
fn is_literal(node: &Node<'_>) -> bool {
    match node.kind().as_ref() {
        "integer" | "float" | "true" | "false" | "none" => true,
        "string" => crate::syntax::python_string_literal(node).is_some(),
        "unary_operator" => node
            .field("argument")
            .is_some_and(|arg| matches!(arg.kind().as_ref(), "integer" | "float")),
        _ => false,
    }
}

/// Production forwarders whose class and function the module both export.
pub(super) fn dual_surface_forwarders(modules: &[SurveyedModule]) -> Vec<Finding> {
    let mut findings = Vec::new();
    for module in modules {
        let facts = &module.facts;
        if facts.zone != Zone::Production || is_init_py(&module.file) {
            continue;
        }
        for forwarder in &facts.forwarders {
            let Forwarder {
                direction,
                class_name,
                method,
                function,
                line,
            } = forwarder;
            if !facts.exports(class_name) || !facts.exports(function) {
                continue;
            }
            let (symbol, evidence) = match direction {
                Direction::MethodToFunction => (
                    format!("{class_name}.{method}"),
                    format!(
                        "`{class_name}.{method}` only passes its arguments and `self` attributes to `{function}`, and this module exports both, so one behavior has two public entry points. Keep one: move the body of `{function}` into the method and drop `{function}` from the exports, or remove the method."
                    ),
                ),
                Direction::FunctionToMethod => (
                    function.clone(),
                    format!(
                        "`{function}` only builds `{class_name}` and calls its `{method}` method, and this module exports both, so one behavior has two public entry points. Keep one: drop `{function}` and let callers use `{class_name}`, or make the class private."
                    ),
                ),
            };
            findings.push(Finding {
                kind: UntangleKind::DualSurfaceForwarder,
                places: vec![FindingPlace::line(&module.shown, *line)],
                evidence,
                symbol: Some(symbol),
            });
        }
    }
    findings
}
