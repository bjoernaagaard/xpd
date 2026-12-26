//! The names that code writes, reads and shares.

use std::collections::HashSet;

use xpd_facts::calls::CallEffects;
use xpd_models::sets::builtins::{IMPURE, PURE_METHODS};
use xpd_python::query::{
    called_method_name, code_children, imports_of, is_bound, is_label, root_name,
};
use xpd_python::{PyNode, SynField, SynKind};

/// The nodes below `node` that run in its own scope, without the bodies of the functions,
/// classes and lambdas inside it. Nested `def`/`class` nodes themselves are included because
/// executing them binds their names in the enclosing scope.
pub(super) fn scope<'t>(node: PyNode<'t>, nodes: &mut Vec<PyNode<'t>>) {
    for child in node.children() {
        match child.kind() {
            SynKind::FunctionDefinition
            | SynKind::ClassDefinition
            | SynKind::DecoratedDefinition => {
                nodes.push(child);
            }
            SynKind::Lambda => {}
            _ => {
                nodes.push(child);
                scope(child, nodes);
            }
        }
    }
}

/// The names that `target`, the left side of an assignment or a loop, binds or changes.
pub(super) fn targets<'t>(target: PyNode<'t>, names: &mut Vec<&'t str>) {
    match target.kind() {
        SynKind::Identifier | SynKind::Attribute | SynKind::Subscript => {
            names.extend(root_name(target));
        }
        _ => {
            for child in target.children() {
                targets(child, names);
            }
        }
    }
}

/// The names that `node` changes when it runs, apart from the ones it only reads.
pub(super) fn writes(node: PyNode<'_>) -> Vec<&str> {
    let mut names = Vec::new();
    match node.kind() {
        SynKind::Assignment
        | SynKind::AugmentedAssignment
        | SynKind::ForStatement
        | SynKind::ForInClause => {
            if let Some(left) = node.field(SynField::Left) {
                targets(left, &mut names);
            }
        }
        SynKind::NamedExpression => {
            names.extend(node.field(SynField::Name).and_then(|name| root_name(name)));
        }
        SynKind::AsPattern => {
            if let Some(alias) = node.field(SynField::Alias) {
                targets(alias, &mut names);
            }
        }
        SynKind::CasePattern => {
            let bound = node
                .dfs()
                .filter(|inner| inner.kind() == SynKind::Identifier && is_bound(*inner));
            names.extend(bound.map(PyNode::text));
        }
        SynKind::DeleteStatement | SynKind::GlobalStatement | SynKind::NonlocalStatement => {
            for child in node.children() {
                targets(child, &mut names);
            }
        }
        SynKind::FunctionDefinition | SynKind::ClassDefinition => {
            names.extend(node.field(SynField::Name).map(xpd_python::PyNode::text));
        }
        SynKind::DecoratedDefinition => {
            if let Some(def) = node.field(SynField::Definition) {
                names.extend(def.field(SynField::Name).map(xpd_python::PyNode::text));
            }
        }
        SynKind::ImportStatement | SynKind::ImportFromStatement => {
            for (bound, _) in imports_of(node) {
                names.push(bound);
            }
        }
        SynKind::ExpressionStatement => {
            let called = node.child(0).filter(|call| call.kind() == SynKind::Call);
            let object = called
                .and_then(|call| call.field(SynField::Function))
                .filter(|function| function.kind() == SynKind::Attribute);
            names.extend(object.and_then(|function| root_name(function)));
        }
        SynKind::Call => {
            let changes = called_method_name(node).is_some_and(|name| IMPURE.contains(&name));
            let object = (node.field(SynField::Function))
                .filter(|function| function.kind() == SynKind::Attribute);
            if changes {
                names.extend(object.and_then(|function| root_name(function)));
            }
        }
        _ => {}
    }
    names
}

/// The names that `node` reads.
pub(super) fn reads(node: PyNode<'_>) -> HashSet<&str> {
    node.dfs()
        .filter(|inner| inner.kind() == SynKind::Identifier && !is_label(*inner))
        .map(PyNode::text)
        .collect()
}

/// Records `(lhs, rhs)` alias pairs from a binding of `left` to `right`, recursing into aligned
/// tuple/list unpacking patterns such as `a, b = x, y` or `for a, b in ((x, 1), (y, 2)):`.
pub(super) fn record_binding_aliases<'t>(
    left: PyNode<'t>,
    right: PyNode<'t>,
    aliases: &mut Vec<(&'t str, &'t str)>,
) {
    match (left.kind(), right.kind()) {
        (SynKind::Identifier, SynKind::Identifier) => {
            aliases.push((left.text(), right.text()));
        }
        (
            SynKind::PatternList | SynKind::TuplePattern | SynKind::ListPattern,
            SynKind::ExpressionList | SynKind::Tuple | SynKind::List,
        ) => {
            for (l_item, r_item) in code_children(left).zip(code_children(right)) {
                record_binding_aliases(l_item, r_item, aliases);
            }
        }
        _ => {}
    }
}

/// Collects alias pairs `(a, b)` where `a = b`, `a, b = x, y`, or `for a in (b, ...):` binds
/// local names to existing referents so mutations through one name are visible to reads of the
/// other.
/// Local names mutated in place through subscript/attribute writes, augmented assignments,
/// deletions, or mutating calls.
pub(super) fn collect_mutated_bindings<'t>(
    nodes: &[PyNode<'t>],
    effects: &CallEffects<'t>,
) -> HashSet<&'t str> {
    let mut mutated = HashSet::new();
    for node in nodes {
        match node.kind() {
            SynKind::Assignment => {
                if let Some(left) = node.field(SynField::Left)
                    && matches!(left.kind(), SynKind::Subscript | SynKind::Attribute)
                {
                    mutated.extend(root_name(left));
                }
            }
            SynKind::AugmentedAssignment => {
                if let Some(left) = node.field(SynField::Left) {
                    mutated.extend(root_name(left));
                }
            }
            SynKind::DeleteStatement => {
                for child in node.children() {
                    if matches!(child.kind(), SynKind::Subscript | SynKind::Attribute) {
                        mutated.extend(root_name(child));
                    }
                }
            }
            SynKind::ExpressionStatement => {
                if let Some(call) = node.child(0).filter(|c| c.kind() == SynKind::Call)
                    && let Some(function) = call
                        .field(SynField::Function)
                        .filter(|f| f.kind() == SynKind::Attribute)
                    && !called_method_name(call).is_some_and(|name| PURE_METHODS.contains(&name))
                {
                    mutated.extend(root_name(function));
                }
            }
            SynKind::Call => {
                mutated.extend(effects.mutated_arg_names(*node));
                if called_method_name(*node).is_some_and(|name| IMPURE.contains(&name))
                    && let Some(function) = node
                        .field(SynField::Function)
                        .filter(|f| f.kind() == SynKind::Attribute)
                {
                    mutated.extend(root_name(function));
                }
            }
            _ => {}
        }
    }
    mutated
}

pub(super) fn collect_aliases<'t>(nodes: &[PyNode<'t>]) -> Vec<(&'t str, &'t str)> {
    let mut aliases = Vec::new();
    for node in nodes {
        match node.kind() {
            SynKind::Assignment => {
                if let Some(left) = node.field(SynField::Left)
                    && let Some(right) = node.field(SynField::Right)
                {
                    record_binding_aliases(left, right, &mut aliases);
                }
            }
            SynKind::ForStatement | SynKind::ForInClause => {
                if let Some(left) = node.field(SynField::Left)
                    && let Some(right) = node
                        .field(SynField::Right)
                        .filter(|r| matches!(r.kind(), SynKind::Tuple | SynKind::List))
                {
                    for item in code_children(right) {
                        record_binding_aliases(left, item, &mut aliases);
                    }
                }
            }
            _ => {}
        }
    }
    aliases
}

/// Closes `changed` symmetrically under `aliases` so mutating any alias marks its target written.
pub(super) fn expand_aliases<'t>(changed: &mut HashSet<&'t str>, aliases: &[(&'t str, &'t str)]) {
    loop {
        let mut grew = false;
        for (a, b) in aliases {
            let has_a = changed.contains(a);
            let has_b = changed.contains(b);
            if has_a && !has_b {
                changed.insert(*b);
                grew = true;
            } else if has_b && !has_a {
                changed.insert(*a);
                grew = true;
            }
        }
        if !grew {
            break;
        }
    }
}

/// Whether `inner` lies completely inside the byte range of `around`.
pub(super) fn within<'t>(inner: PyNode<'t>, around: PyNode<'t>) -> bool {
    let (inner, around) = (inner.range(), around.range());
    around.start <= inner.start && inner.end <= around.end
}

/// Whether the value returned by `call` is mutated inside `repeating`, either directly through a
/// chained non-pure method call (such as `clone(base).fit(...)`) or through a local variable it is
/// assigned to (such as `est = make_estimator(cfg); est.fit(...)` or `buf[0] = val`).
pub(super) fn result_mutated_in_loop<'t>(call: PyNode<'t>, repeating: PyNode<'t>) -> bool {
    let mut expr = call;
    while let Some(parent) = expr.parent() {
        if parent.kind() == SynKind::ParenthesizedExpression {
            expr = parent;
        } else {
            break;
        }
    }
    let Some(parent) = expr.parent() else {
        return false;
    };
    if parent.kind() == SynKind::Attribute
        && parent
            .field(SynField::Object)
            .is_some_and(|obj| obj.range() == expr.range())
        && let Some(outer_call) = parent.parent()
        && outer_call.kind() == SynKind::Call
        && outer_call
            .field(SynField::Function)
            .is_some_and(|func| func.range() == parent.range())
        && !parent
            .field(SynField::Attribute)
            .is_some_and(|attr| PURE_METHODS.contains(&attr.text()))
    {
        return true;
    }
    if parent.kind() == SynKind::Assignment
        && parent
            .field(SynField::Right)
            .is_some_and(|rhs| rhs.range() == expr.range())
        && let Some(left) = parent
            .field(SynField::Left)
            .filter(|l| l.kind() == SynKind::Identifier)
    {
        let var = left.text();
        let mut inside = Vec::new();
        scope(repeating, &mut inside);
        return inside.iter().any(|node| mutates_var(*node, var));
    }
    false
}

/// Whether `node` mutates `var` in place via attribute/subscript assignment, augmented assignment,
/// deletion, or a non-pure method call.
pub(super) fn mutates_var(node: PyNode<'_>, var: &str) -> bool {
    match node.kind() {
        SynKind::Assignment => node.field(SynField::Left).is_some_and(|left| {
            matches!(left.kind(), SynKind::Attribute | SynKind::Subscript)
                && root_name(left) == Some(var)
        }),
        SynKind::AugmentedAssignment => node
            .field(SynField::Left)
            .is_some_and(|left| root_name(left) == Some(var)),
        SynKind::DeleteStatement => code_children(node).any(|target| {
            matches!(target.kind(), SynKind::Attribute | SynKind::Subscript)
                && root_name(target) == Some(var)
        }),
        SynKind::Call => {
            let Some(function) = node
                .field(SynField::Function)
                .filter(|f| f.kind() == SynKind::Attribute)
            else {
                return false;
            };
            root_name(function) == Some(var)
                && !called_method_name(node).is_some_and(|name| PURE_METHODS.contains(&name))
        }
        _ => false,
    }
}

/// Local names bound only to a list, dict or set that the function builds itself. A method call
/// on one, such as `seen.append(row)`, changes only that object, which the name writes already
/// track, and no state outside the program.
pub(super) fn container_locals<'t>(nodes: &[PyNode<'t>]) -> HashSet<&'t str> {
    let mut containers = HashSet::new();
    let mut other = HashSet::new();
    for node in nodes {
        let built = node.kind() == SynKind::Assignment
            && node
                .field(SynField::Left)
                .is_some_and(|left| left.kind() == SynKind::Identifier)
            && node.field(SynField::Right).is_some_and(|right| {
                matches!(
                    right.kind(),
                    SynKind::List
                        | SynKind::Dictionary
                        | SynKind::Set
                        | SynKind::ListComprehension
                        | SynKind::DictionaryComprehension
                        | SynKind::SetComprehension
                )
            });
        for name in writes(*node) {
            if built {
                containers.insert(name);
            } else if !matches!(node.kind(), SynKind::Call | SynKind::ExpressionStatement) {
                other.insert(name);
            }
        }
    }
    containers.retain(|name| !other.contains(name));
    containers
}
