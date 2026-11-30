//! Source-level evidence about JavaScript and TypeScript work done before selecting a result.

use crate::javascript::{JsBindings, is_function};
use crate::syntax::{Node, Root};

use super::Kind;

pub(super) struct Finding {
    pub(super) kind: Kind,
    pub(super) line: usize,
    pub(super) function: Option<String>,
    pub(super) expression: String,
    pub(super) evidence: &'static str,
}

pub(super) fn findings(root: &Root) -> Vec<Finding> {
    let module = root.root();
    let bindings = JsBindings::read(&module);
    module
        .dfs()
        .filter_map(|node| {
            let (kind, evidence) = match node.kind().as_ref() {
                "subscript_expression" if selects_from_sorted_array(&node, &bindings) => (
                    Kind::MaterializedForOne,
                    "The sort runs before selecting one element from its result.",
                ),
                "call_expression" if scans_array_in_loop(&node, &bindings) => (
                    Kind::LinearScanInLoop,
                    "Each loop iteration reaching this call scans an array for membership.",
                ),
                _ => return None,
            };
            Some(Finding {
                kind,
                line: node.start_pos().line() + 1,
                function: node
                    .ancestors()
                    .find(is_function)
                    .and_then(|scope| function_name(&scope)),
                expression: node.text().split_whitespace().collect::<Vec<_>>().join(" "),
                evidence,
            })
        })
        .collect()
}

fn selects_from_sorted_array<'t>(node: &Node<'t>, bindings: &JsBindings<'t>) -> bool {
    if node
        .field("index")
        .is_none_or(|index| index.kind() != "number")
    {
        return false;
    }
    node.field("object").is_some_and(|object| {
        object.kind() == "call_expression"
            && method_named(&object, &["sort", "toSorted"])
                .and_then(|method| method.field("object"))
                .is_some_and(|receiver| is_array(&receiver, bindings))
    })
}

fn scans_array_in_loop<'t>(node: &Node<'t>, bindings: &JsBindings<'t>) -> bool {
    let Some(method) = method_named(node, &["includes", "indexOf", "lastIndexOf"]) else {
        return false;
    };
    method
        .field("object")
        .is_some_and(|receiver| is_array(&receiver, bindings))
        && node
            .ancestors()
            .take_while(|scope| !is_function(scope))
            .any(|scope| {
                matches!(
                    scope.kind().as_ref(),
                    "for_statement" | "for_in_statement" | "while_statement" | "do_statement"
                ) && scope.field("body").is_some_and(|body| {
                    body.range().start <= node.range().start && node.range().end <= body.range().end
                })
            })
}

fn is_array<'t>(node: &Node<'t>, bindings: &JsBindings<'t>) -> bool {
    node.kind() == "array"
        || node.kind() == "identifier"
            && bindings.lookup(node).is_some_and(|binding| {
                binding
                    .direct_declaration()
                    .and_then(|node| node.field("type"))
                    .is_some_and(|ty| is_array_type(&ty))
                    || binding
                        .const_initializer()
                        .is_some_and(|value| value.kind() == "array")
            })
}

fn is_array_type(node: &Node<'_>) -> bool {
    match node.kind().as_ref() {
        "array_type" | "tuple_type" => true,
        "generic_type" => node
            .field("name")
            .is_some_and(|name| matches!(name.text().as_ref(), "Array" | "ReadonlyArray")),
        "type_annotation" | "readonly_type" => {
            node.named_children().any(|child| is_array_type(&child))
        }
        _ => false,
    }
}

fn method_named<'t>(node: &Node<'t>, names: &[&str]) -> Option<Node<'t>> {
    let method = node.field("function")?;
    let property = method.field("property")?;
    (method.kind() == "member_expression" && names.contains(&property.text().as_ref()))
        .then_some(method)
}

fn function_name(node: &Node<'_>) -> Option<String> {
    node.field("name")
        .or_else(|| {
            let parent = node.parent()?;
            match parent.kind().as_ref() {
                "variable_declarator" => parent.field("name"),
                "pair" => parent.field("key"),
                _ => None,
            }
        })
        .map(|name| name.text().into_owned())
}
