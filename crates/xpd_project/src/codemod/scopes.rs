//! Which scope an identifier belongs to, and what happens to it there when a name changes.

use xpd_python::query::is_bound;
use xpd_python::{PyNode, SynField, SynKind};

use super::names::{is_name, label};

fn is_comprehension(node: PyNode<'_>) -> bool {
    matches!(
        node.kind(),
        SynKind::ListComprehension
            | SynKind::SetComprehension
            | SynKind::DictionaryComprehension
            | SynKind::GeneratorExpression
    )
}

fn is_scope(node: PyNode<'_>) -> bool {
    is_comprehension(node)
        || matches!(
            node.kind(),
            SynKind::FunctionDefinition | SynKind::ClassDefinition | SynKind::Lambda
        )
}

fn is_walrus_target(identifier: PyNode<'_>) -> bool {
    identifier.is_field(SynField::Name)
        && identifier
            .parent()
            .is_some_and(|parent| parent.kind() == SynKind::NamedExpression)
}

/// Whether the identifier is a name of a `global` or `nonlocal` statement.
pub(super) fn is_scope_declaration(identifier: PyNode<'_>) -> bool {
    identifier.parent().is_some_and(|parent| {
        matches!(
            parent.kind(),
            SynKind::GlobalStatement | SynKind::NonlocalStatement
        )
    })
}

/// The function or lambda that the identifier is a parameter of, and whether a caller can pass
/// the parameter by its name.
pub(super) fn parameter_owner(identifier: PyNode<'_>) -> Option<(PyNode<'_>, bool)> {
    let mut current = identifier;
    let mut is_splat = false;
    loop {
        let parent = current.parent()?;
        let holds_name = match parent.kind() {
            SynKind::Parameters | SynKind::LambdaParameters => {
                let is_positional_only = current
                    .next_all()
                    .any(|sibling| sibling.kind() == SynKind::PositionalSeparator);
                return Some((parent.parent()?, !is_splat && !is_positional_only));
            }
            SynKind::TypedParameter => parent.child(0) == Some(current),
            SynKind::DefaultParameter | SynKind::TypedDefaultParameter => {
                current.is_field(SynField::Name)
            }
            SynKind::ListSplatPattern | SynKind::DictionarySplatPattern => {
                is_splat = true;
                true
            }
            _ => false,
        };
        if !holds_name {
            return None;
        }
        current = parent;
    }
}

/// Whether the identifier is looked up in `scope`, which is around it. The defaults, annotations
/// and decorators of a function, the bases of a class and the first iterable of a comprehension
/// belong to the scope outside.
fn is_in_scope(identifier: PyNode<'_>, scope: PyNode<'_>) -> bool {
    if is_comprehension(scope) {
        let first_iterable = scope
            .named_children()
            .find(|child| child.kind() == SynKind::ForInClause)
            .and_then(|clause| clause.field(SynField::Right));
        return !first_iterable.is_some_and(|iterable| iterable.holds(identifier));
    }
    scope
        .field(SynField::Body)
        .is_some_and(|body| body.holds(identifier))
        || parameter_owner(identifier).is_some_and(|(owner, _)| owner == scope)
}

/// The scopes that the identifier is looked up in below the module, from the inside out. They end
/// before `outer`. A walrus in a comprehension binds in the scope around the comprehension.
pub(super) fn enclosing_scopes<'t>(
    identifier: PyNode<'t>,
    outer: Option<PyNode<'t>>,
) -> Vec<PyNode<'t>> {
    let skips_comprehensions = is_walrus_target(identifier);
    identifier
        .ancestors()
        .take_while(|around| Some(*around) != outer)
        .filter(|around| is_scope(*around) && is_in_scope(identifier, *around))
        .skip_while(|scope| skips_comprehensions && is_comprehension(*scope))
        .collect()
}

/// Whether `scope` itself binds `name`, and no scope inside it.
fn directly_binds(scope: PyNode<'_>, name: &str) -> bool {
    scope
        .dfs()
        .filter(|node| is_name(*node, name) && !label(*node) && !is_scope_declaration(*node))
        .filter(|node| is_bound(*node) || parameter_owner(*node).is_some())
        .any(|node| enclosing_scopes(node, None).first() == Some(&scope))
}

/// Whether an identifier that stands for `name` in `scopes` reads a binding inside them. A class
/// body hides its names from the functions in it.
pub(super) fn is_bound_inside(identifier: PyNode<'_>, scopes: &[PyNode<'_>], name: &str) -> bool {
    scopes.iter().enumerate().any(|(depth, scope)| {
        let sees_scope =
            scope.kind() != SynKind::ClassDefinition || depth == 0 && is_bound(identifier);
        sees_scope && directly_binds(*scope, name)
    })
}

/// What a use of the old name stands for when the scopes around it are known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Use {
    /// The name that is renamed.
    Renamed,
    /// A binding of the same name in an inner scope.
    Shadowed,
    /// A class body binds the name, and can read the outer one before that.
    AmbiguousClass,
    /// The name that is renamed, but an inner scope binds the new name.
    Captured,
}

/// What an identifier `old` in `scopes` stands for when the `old` outside them becomes `new`.
pub(super) fn resolve_use(scopes: &[PyNode<'_>], old: &str, new: &str) -> Use {
    let mut found = Use::Renamed;
    for (depth, scope) in scopes.iter().enumerate() {
        let is_class = scope.kind() == SynKind::ClassDefinition;
        if is_class && depth > 0 {
            continue;
        }
        if directly_binds(*scope, old) {
            return if is_class {
                Use::AmbiguousClass
            } else {
                Use::Shadowed
            };
        }
        if directly_binds(*scope, new) {
            found = Use::Captured;
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use xpd_python::SyntaxView;

    use super::*;

    /// What each `old` of `source` that is no label stands for.
    fn uses(source: &str) -> Vec<Use> {
        let view = SyntaxView::parse(source);
        assert_eq!(view.error_count(), 0, "{source}");
        view.root(source)
            .dfs()
            .filter(|node| is_name(*node, "old") && !label(*node))
            .map(|node| resolve_use(&enclosing_scopes(node, None), "old", "new"))
            .collect()
    }

    #[test]
    fn a_use_belongs_to_the_nearest_scope_that_binds_it() {
        use Use::{AmbiguousClass, Captured, Renamed, Shadowed};
        for (source, found) in [
            ("def f(a=old):\n    return old\n", vec![Renamed; 2]),
            (
                "def f(old=old):\n    return old\n",
                vec![Shadowed, Renamed, Shadowed],
            ),
            ("lambda *old: old\n", vec![Shadowed; 2]),
            ("[old for old in old]\n", vec![Shadowed, Shadowed, Renamed]),
            (
                "def f():\n    def old(): ...\n    old()\n",
                vec![Shadowed; 2],
            ),
            ("def f():\n    def new(): ...\n    old()\n", vec![Captured]),
            ("[(old := a) for a in b]\n", vec![Renamed]),
            (
                "def f():\n    [(old := a) for a in b]\n    return old\n",
                vec![Shadowed; 2],
            ),
            ("class A:\n    old = old\n", vec![AmbiguousClass; 2]),
            (
                "class A:\n    old = 1\n    def f(self):\n        return old\n",
                vec![AmbiguousClass, Renamed],
            ),
            ("class A(old):\n    new = old\n", vec![Renamed, Captured]),
            (
                "def f(a):\n    match a:\n        case old(b): return old\n",
                vec![Renamed; 2],
            ),
            (
                "def f(a):\n    match a:\n        case old: return old\n",
                vec![Shadowed; 2],
            ),
        ] {
            assert_eq!(uses(source), found, "{source}");
        }
    }

    #[test]
    fn a_parameter_can_be_passed_by_name_unless_its_place_forbids_it() {
        for (source, by_name) in [
            ("def f(old): ...\n", true),
            ("def f(old: int = 1): ...\n", true),
            ("def f(*, old): ...\n", true),
            ("lambda old: 1\n", true),
            ("def f(old, /): ...\n", false),
            ("def f(old: int = 1, /, a=2): ...\n", false),
            ("def f(*old): ...\n", false),
            ("def f(**old: int): ...\n", false),
        ] {
            let view = SyntaxView::parse(source);
            let name = view
                .root(source)
                .dfs()
                .find(|node| is_name(*node, "old"))
                .unwrap();
            let owner = parameter_owner(name).map(|(_, by_name)| by_name);
            assert_eq!(owner, Some(by_name), "{source}");
        }
    }
}
