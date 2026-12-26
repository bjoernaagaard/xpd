//! What a plan reads from the code around a finding.

use std::cmp::Reverse;
use std::collections::BTreeSet;

use xpd_python::query::{is_bound, is_parameter_name};
use xpd_python::{PyNode, SynField, SynKind};

use super::{EvidenceKind, ReplaceTarget};
use crate::build::call_around;
use crate::scope::enclosing_scope;

/// `node` and the nodes around it, from the inside out.
fn self_and_ancestors(node: PyNode<'_>) -> impl Iterator<Item = PyNode<'_>> {
    std::iter::once(node).chain(node.ancestors())
}

/// The nodes around `node`, from the inside out, and then `node`.
fn ancestors_and_self(node: PyNode<'_>) -> impl Iterator<Item = PyNode<'_>> {
    node.ancestors().chain(std::iter::once(node))
}

/// The statement of the module that holds `node`.
pub(super) fn top_level_statement(node: PyNode<'_>) -> Option<PyNode<'_>> {
    ancestors_and_self(node)
        .find(|around| (around.parent()).is_some_and(|parent| parent.kind() == SynKind::Module))
}

/// The statement that a `refactor-brief` plan replaces.
pub(super) fn refactor_target(node: PyNode<'_>) -> Option<PyNode<'_>> {
    ancestors_and_self(node).find(|around| {
        matches!(
            around.kind(),
            SynKind::ForStatement
                | SynKind::WhileStatement
                | SynKind::WithStatement
                | SynKind::ExpressionStatement
                | SynKind::ReturnStatement
        )
    })
}

/// The node that a `replace-node` plan replaces.
pub fn replace_target(node: PyNode<'_>, target: ReplaceTarget) -> Option<PyNode<'_>> {
    match target {
        ReplaceTarget::Node => Some(node),
        ReplaceTarget::Call => call_around(node),
        ReplaceTarget::Callee => call_around(node)?.field(SynField::Function),
        ReplaceTarget::KwargValue => self_and_ancestors(node)
            .find(|around| around.kind() == SynKind::KeywordArgument)?
            .field(SynField::Value),
        ReplaceTarget::Import => self_and_ancestors(node).find(|around| is_import(*around)),
        ReplaceTarget::Statement => self_and_ancestors(node).find(|around| {
            is_import(*around)
                || matches!(
                    around.kind(),
                    SynKind::ExpressionStatement
                        | SynKind::ReturnStatement
                        | SynKind::ForStatement
                        | SynKind::WhileStatement
                        | SynKind::WithStatement
                        | SynKind::IfStatement
                        | SynKind::ClassDefinition
                        | SynKind::FunctionDefinition
                        | SynKind::DecoratedDefinition
                )
        }),
    }
}

pub(super) fn is_import(node: PyNode<'_>) -> bool {
    matches!(
        node.kind(),
        SynKind::ImportStatement | SynKind::ImportFromStatement
    )
}

pub(super) fn is_typed_parameter(node: &PyNode<'_>) -> bool {
    matches!(
        node.kind(),
        SynKind::TypedParameter | SynKind::TypedDefaultParameter
    )
}

/// The name of a parameter that has a type.
pub(super) fn parameter_name(parameter: PyNode<'_>) -> Option<&str> {
    let name = parameter.field(SynField::Name).or_else(|| {
        (parameter.named_children()).find(|child| child.kind() == SynKind::Identifier)
    })?;
    Some(name.text())
}

/// Whether `call` calls a method with one of `names`.
pub(super) fn calls_method(call: PyNode<'_>, names: &[&str]) -> bool {
    let method = (call.kind() == SynKind::Call)
        .then(|| call.field(SynField::Function))
        .flatten()
        .filter(|callee| callee.kind() == SynKind::Attribute)
        .and_then(|callee| callee.field(SynField::Attribute));
    method.is_some_and(|method| names.contains(&method.text()))
}

/// The names in the scope of `node` that an answer can use, the most likely first.
pub(super) fn likely_names(node: PyNode<'_>, kind: EvidenceKind) -> Vec<&str> {
    let is_name = |node: &PyNode<'_>| match node.kind() {
        SynKind::Identifier => is_bound(*node) || is_parameter_name(*node),
        SynKind::Subscript => kind == EvidenceKind::GroupCandidates && names_group(node.text()),
        _ => false,
    };
    let names: BTreeSet<&str> = (enclosing_scope(node).dfs())
        .filter(is_name)
        .map(PyNode::text)
        .collect();
    let mut names: Vec<(usize, &str)> = (names.into_iter())
        .map(|name| (score(name, kind), name))
        .filter(|(score, _)| *score > 0)
        .collect();
    names.sort_by_key(|(score, _)| Reverse(*score));
    names.into_iter().take(8).map(|(_, name)| name).collect()
}

/// Whether the subscript `text`, such as `frame["user_id"]`, reads a column of groups.
fn names_group(text: &str) -> bool {
    let words = ["group", "_id", "subject", "patient", "cluster", "user"];
    let is_short = text.len() <= 48 && !text.contains('\n');
    let text = text.to_ascii_lowercase();
    is_short && words.iter().any(|word| text.contains(word))
}

fn score(name: &str, kind: EvidenceKind) -> usize {
    let low = name.to_ascii_lowercase();
    match kind {
        EvidenceKind::GroupCandidates => {
            if low == "groups" || low == "group" {
                100
            } else if low.contains("group") {
                80
            } else if low.contains("patient")
                || low.contains("subject")
                || low.contains("cluster")
                || low.contains("entity")
                || low.ends_with("_id")
                || low.ends_with("_ids")
            {
                60
            } else {
                0
            }
        }
        EvidenceKind::ColumnCandidates => {
            if low.contains("col") || low.contains("feature") || low.contains("key") {
                80
            } else {
                10
            }
        }
        EvidenceKind::ScopeVariables => 10,
    }
}
