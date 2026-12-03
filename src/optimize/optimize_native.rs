//! Source-level evidence of repeated scans and unused materialization in Go and Rust.

use std::borrow::Cow;

use ast_grep_language::SupportLang;

use crate::native_code::{self, go_function, rust_call_method, rust_function};
use crate::syntax::{Node, Root};

use super::{Kind, SourceFinding};

pub(super) fn findings(root: &Root, language: SupportLang) -> Vec<SourceFinding> {
    let module = root.root();
    let slices = native_code::go_import_alias(&module, "slices");
    let function: fn(&Node<'_>) -> bool = match language {
        SupportLang::Go => go_function,
        SupportLang::Rust => rust_function,
        _ => return Vec::new(),
    };
    module
        .dfs()
        .filter_map(|node| {
            let (kind, evidence) = if language == SupportLang::Go {
                go_finding(&node, slices.as_deref())
            } else {
                rust_finding(&node)
            }?;
            Some(SourceFinding {
                kind,
                line: node.start_pos().line() + 1,
                function: node
                    .ancestors()
                    .find(function)
                    .and_then(|scope| scope.field("name"))
                    .map(|name| name.text().into_owned()),
                expression: node.text().split_whitespace().collect::<Vec<_>>().join(" "),
                evidence: Cow::Borrowed(evidence),
            })
        })
        .collect()
}

fn go_finding(node: &Node<'_>, slices: Option<&str>) -> Option<(Kind, &'static str)> {
    let slices = slices?;
    if node.kind() == "index_expression" {
        let operand = node.field("operand")?;
        let index = node.field("index")?;
        if index.kind() == "int_literal"
            && go_slice_call(
                &operand,
                slices,
                &["Collect", "Sorted", "SortedFunc", "SortedStableFunc"],
            )
        {
            return Some((
                Kind::MaterializedForOne,
                "The slices call builds a whole slice before reading one element.",
            ));
        }
    }
    if go_slice_call(
        node,
        slices,
        &["Contains", "ContainsFunc", "Index", "IndexFunc"],
    ) && within_loop_body(node, go_function, &["for_statement"])
    {
        return Some((
            Kind::LinearScanInLoop,
            "Each loop iteration reaching this slices call scans the slice.",
        ));
    }
    None
}

fn go_slice_call(node: &Node<'_>, slices: &str, names: &[&str]) -> bool {
    if node.kind() != "call_expression" {
        return false;
    }
    node.field("function").is_some_and(|function| {
        function
            .field("operand")
            .is_some_and(|operand| operand.text() == slices)
            && function
                .field("field")
                .is_some_and(|name| names.contains(&name.text().as_ref()))
    })
}

fn rust_finding(node: &Node<'_>) -> Option<(Kind, &'static str)> {
    if node.kind() == "index_expression" {
        let mut children = node
            .named_children()
            .filter(|node| !matches!(node.kind().as_ref(), "line_comment" | "block_comment"));
        let receiver = children.next()?;
        let index = children.next()?;
        if index.kind() == "integer_literal" && rust_collects_vec(&receiver) {
            return Some((
                Kind::MaterializedForOne,
                "The iterator collects a whole Vec before reading one element.",
            ));
        }
    }
    let method = rust_call_method(node)?;
    if matches!(
        method.field("field")?.text().as_ref(),
        "any" | "position" | "find"
    ) && rust_call_method(&method.field("value")?).is_some_and(|iterator| {
        iterator
            .field("field")
            .is_some_and(|name| matches!(name.text().as_ref(), "iter" | "iter_mut" | "into_iter"))
    }) && within_loop_body(
        node,
        rust_function,
        &["for_expression", "while_expression", "loop_expression"],
    ) {
        return Some((
            Kind::LinearScanInLoop,
            "Each loop iteration reaching this call scans an iterator for a match.",
        ));
    }
    None
}

fn rust_collects_vec(call: &Node<'_>) -> bool {
    let Some(method) = rust_call_method(call) else {
        return false;
    };
    method
        .field("field")
        .is_some_and(|name| name.text() == "collect")
        && call
            .field("function")
            .and_then(|function| function.field("type_arguments"))
            .and_then(|arguments| arguments.named_children().next())
            .and_then(|ty| ty.field("type"))
            .is_some_and(|ty| {
                matches!(
                    ty.text().as_ref(),
                    "Vec" | "std::vec::Vec" | "alloc::vec::Vec"
                )
            })
}

fn within_loop_body(node: &Node<'_>, function: fn(&Node<'_>) -> bool, kinds: &[&str]) -> bool {
    node.ancestors()
        .take_while(|scope| !function(scope))
        .any(|scope| {
            kinds.contains(&scope.kind().as_ref())
                && scope.field("body").is_some_and(|body| {
                    body.range().start <= node.range().start && node.range().end <= body.range().end
                })
        })
}
