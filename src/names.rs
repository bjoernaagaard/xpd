//! Tree-sitter identifier, import, binding, and scope helpers for Python rewriters and checks.

use std::collections::HashMap;

use crate::syntax::{Node, Root};

/// A shape of code that a pack's manifest or rule metadata names, as an ast-grep rule.
pub(crate) type Shape = ast_grep_config::Rule;

/// Identifier occurrences and import statements in one parsed source snapshot.
#[derive(Default)]
pub(crate) struct FileIndex<'t> {
    identifiers: HashMap<&'t str, Vec<Node<'t>>>,
    pub(crate) import_nodes: Vec<Node<'t>>,
    pub(crate) wildcard: bool,
}

impl<'t> FileIndex<'t> {
    pub(crate) fn new(root: &'t Root) -> Self {
        let mut index = Self::default();
        for node in root.root().dfs() {
            match node.kind().as_ref() {
                "identifier" => index
                    .identifiers
                    .entry(&root.source()[node.range()])
                    .or_default()
                    .push(node),
                "wildcard_import" => index.wildcard = true,
                "import_statement" | "aliased_import" | "import_from_statement" => {
                    index.import_nodes.push(node);
                }
                _ => {}
            }
        }
        index
    }

    pub(crate) fn occurrences(&self, name: &str) -> &[Node<'t>] {
        self.identifiers.get(name).map_or(&[], Vec::as_slice)
    }
}

#[cfg(test)]
pub(crate) fn is_identifier_named(node: &Node<'_>, name: &str) -> bool {
    node.kind() == "identifier" && node.text() == name
}

/// Whether the identifier is the name of a parameter of a `def`, as `frame` is in
/// `def f(frame: pd.DataFrame, *rest, **options)`, and `rest` and `options` are.
pub(crate) fn is_parameter_name(identifier: &Node<'_>) -> bool {
    let Some(parent) = identifier.parent() else {
        return false;
    };
    let in_parameters = |node: &Node<'_>| {
        node.parent()
            .is_some_and(|around| around.kind() == "parameters")
    };
    match &*parent.kind() {
        "parameters" => true,
        "default_parameter" | "typed_default_parameter" => field_is(&parent, "name", identifier),
        "typed_parameter" => {
            (parent.child(0)).is_some_and(|first| first.node_id() == identifier.node_id())
        }
        "list_splat_pattern" | "dictionary_splat_pattern" => {
            in_parameters(&parent)
                || parent
                    .parent()
                    .is_some_and(|typed| typed.kind() == "typed_parameter" && in_parameters(&typed))
        }
        _ => false,
    }
}

/// The module or member an import binds to this identifier, including `from` imports.
pub(crate) fn import_binding(bound: &Node<'_>) -> Option<String> {
    let item = bound.parent()?;
    let (name, import, aliased) = match &*item.kind() {
        "aliased_import" if field_is(&item, "alias", bound) => {
            (item.field("name")?, item.parent()?, true)
        }
        "dotted_name" if item.child(0)?.node_id() == bound.node_id() => {
            (item.clone(), item.parent()?, false)
        }
        _ => return None,
    };
    match &*import.kind() {
        "import_statement" => Some(if aliased {
            name.text().into_owned()
        } else {
            bound.text().into_owned()
        }),
        "import_from_statement" if !field_is(&import, "module_name", &name) => Some(format!(
            "{}.{}",
            import.field("module_name")?.text(),
            name.text()
        )),
        _ => None,
    }
}

/// Whether an alias still comes from this import at a reference. Uncertain control flow ends
/// the proof. Function locals shadow outer names throughout their scope, even before a write.
#[cfg(test)]
pub(crate) fn imported_at(usage: &Node<'_>, alias: &Node<'_>) -> bool {
    let name = usage.text();
    let Some(mut statement) = statement_around(usage.clone()) else {
        return false;
    };
    loop {
        if scope_binds(&statement, &name) {
            return false;
        }
        if let Some(binder) = statement
            .prev_all()
            .find(|earlier| scope_binds(earlier, &name))
        {
            return matches!(
                &*binder.kind(),
                "import_statement" | "import_from_statement"
            ) && binder
                .dfs()
                .filter(|node| node.kind() == "identifier" && node.text() == name && is_bound(node))
                .last()
                .is_some_and(|bound| {
                    import_binding(&bound)
                        .zip(import_binding(alias))
                        .is_some_and(|(actual, expected)| actual == expected)
                });
        }
        let Some(owner) = statement.parent().and_then(|parent| parent.parent()) else {
            return false;
        };
        if owner.kind() == "function_definition"
            && (has_plain_parameter(&owner, &name)
                || owner.field("parameters").is_some_and(|parameters| {
                    parameters
                        .dfs()
                        .filter(|node| {
                            matches!(
                                &*node.kind(),
                                "list_splat_pattern" | "dictionary_splat_pattern"
                            )
                        })
                        .any(|node| {
                            node.named_children()
                                .any(|bound| bound.kind() == "identifier" && bound.text() == name)
                        })
                })
                || owner
                    .field("body")
                    .is_some_and(|body| scope_binds(&body, &name)))
        {
            return false;
        }
        let Some(outer) = statement_around(owner) else {
            return false;
        };
        if statement
            .ancestors()
            .any(|node| node.kind() == "function_definition")
            && outer.next_all().any(|later| scope_binds(&later, &name))
        {
            return false;
        }
        statement = outer;
    }
}

/// Bindings visible to the surrounding scope, excluding the bodies of nested definitions.
#[cfg(test)]
fn scope_binds(node: &Node<'_>, name: &str) -> bool {
    if matches!(&*node.kind(), "function_definition" | "class_definition") {
        return node.field("name").is_some_and(|bound| bound.text() == name)
            || node
                .named_children()
                .filter(|child| child.kind() != "block")
                .any(|child| scope_binds(&child, name));
    }
    (node.kind() == "identifier" && node.text() == name && is_bound(node))
        || node.named_children().any(|child| scope_binds(&child, name))
}

/// `node` itself or the node around it that is a statement of a block or of the module.
pub(crate) fn statement_around(mut node: Node<'_>) -> Option<Node<'_>> {
    loop {
        let parent = node.parent()?;
        if matches!(&*parent.kind(), "block" | "module") {
            return Some(node);
        }
        node = parent;
    }
}

/// Whether the identifier stands where Python binds a name: a target of an assignment, of a
/// loop or of `as`, a name an import, a `def` or a `class` makes, a parameter of a lambda, a
/// capture of a `case`, or a name of `global`, `nonlocal` or `del`. A parameter of a `def` is
/// not counted, because it belongs to the function and not to the code around it.
pub(crate) fn is_bound(identifier: &Node<'_>) -> bool {
    let mut target = identifier.clone();
    let parent = loop {
        let Some(parent) = target.parent() else {
            return false;
        };
        let holds_targets = matches!(
            &*parent.kind(),
            "pattern_list"
                | "tuple_pattern"
                | "list_pattern"
                | "list_splat_pattern"
                | "dictionary_splat_pattern"
        );
        if !holds_targets {
            break parent;
        }
        target = parent;
    };
    let directly = match &*parent.kind() {
        "assignment" | "augmented_assignment" | "for_statement" | "for_in_clause" => {
            field_is(&parent, "left", &target)
        }
        "named_expression" | "function_definition" | "class_definition" => {
            field_is(&parent, "name", &target)
        }
        "aliased_import" => field_is(&parent, "alias", &target),
        "global_statement" | "nonlocal_statement" | "delete_statement" | "lambda_parameters" => {
            true
        }
        "default_parameter" => {
            field_is(&parent, "name", &target)
                && parent
                    .parent()
                    .is_some_and(|p| p.kind() == "lambda_parameters")
        }
        "expression_list" => parent
            .parent()
            .is_some_and(|p| p.kind() == "delete_statement"),
        "dotted_name" => {
            parent
                .child(0)
                .is_some_and(|first| first.node_id() == target.node_id())
                && parent.parent().is_some_and(|import| {
                    matches!(
                        &*import.kind(),
                        "import_statement" | "import_from_statement"
                    ) && !field_is(&import, "module_name", &parent)
                })
        }
        _ => false,
    };
    directly
        || identifier
            .ancestors()
            .take_while(|around| !matches!(&*around.kind(), "block" | "module"))
            .any(|around| matches!(&*around.kind(), "as_pattern_target" | "case_pattern"))
}

fn field_is(parent: &Node<'_>, field: &str, child: &Node<'_>) -> bool {
    parent
        .field_children(field)
        .any(|held| held.node_id() == child.node_id())
}

/// Whether `function` declares a non-splat parameter named `name`.
#[cfg(test)]
fn has_plain_parameter(function: &Node<'_>, name: &str) -> bool {
    let Some(parameters) = function.field("parameters") else {
        return false;
    };
    parameters.children().any(|declared| {
        let identifier = match &*declared.kind() {
            "identifier" => Some(declared),
            "default_parameter" | "typed_default_parameter" => declared.field("name"),
            "typed_parameter" => declared.child(0),
            _ => None,
        };
        identifier.is_some_and(|id| is_identifier_named(&id, name))
    })
}

#[cfg(test)]
mod tests {
    use super::{FileIndex, has_plain_parameter, import_binding, imported_at};
    use crate::syntax;

    fn body_uses_import(source: &str, name: &str) -> bool {
        let root = syntax::parse(source);
        let index = FileIndex::new(&root);
        let occurrences = index.occurrences(name);
        let alias = occurrences
            .iter()
            .find(|node| import_binding(node).is_some())
            .expect("import alias");
        let usage = occurrences.last().expect("body usage");
        imported_at(usage, alias)
    }

    fn func_has_plain_param(source: &str, name: &str) -> bool {
        let root = syntax::parse(source);
        let func = root
            .root()
            .dfs()
            .find(|node| node.kind() == "function_definition")
            .expect("function_definition");
        has_plain_parameter(&func, name)
    }

    #[test]
    fn has_plain_parameter_matches_direct_non_splat_parameters_only() {
        assert!(func_has_plain_param("def f(np):\n    pass\n", "np"));
        assert!(func_has_plain_param("def f(np=1):\n    pass\n", "np"));
        assert!(func_has_plain_param("def f(np: int):\n    pass\n", "np"));
        assert!(func_has_plain_param(
            "def f(np: int = 1):\n    pass\n",
            "np"
        ));
        assert!(!func_has_plain_param("def f(*np):\n    pass\n", "np"));
        assert!(!func_has_plain_param("def f(**np):\n    pass\n", "np"));
        assert!(!func_has_plain_param(
            "def f(cb=lambda np=1: np):\n    pass\n",
            "np"
        ));
    }

    #[test]
    fn imported_at_detects_parameter_shadowing() {
        assert!(body_uses_import(
            "import numpy as np\ndef f(x):\n    return np.zeros(x)\n",
            "np",
        ));
        assert!(!body_uses_import(
            "import numpy as np\ndef f(np):\n    return np.zeros(1)\n",
            "np",
        ));
        assert!(!body_uses_import(
            "import numpy as np\ndef f(np=1):\n    return np.zeros(1)\n",
            "np",
        ));
        assert!(!body_uses_import(
            "import numpy as np\ndef f(np: int):\n    return np.zeros(1)\n",
            "np",
        ));
        assert!(!body_uses_import(
            "import numpy as np\ndef f(np: int = 1):\n    return np.zeros(1)\n",
            "np",
        ));
        assert!(!body_uses_import(
            "import numpy as np\ndef f(*np):\n    return np.zeros(1)\n",
            "np",
        ));
        assert!(!body_uses_import(
            "import numpy as np\ndef f(**np):\n    return np.zeros(1)\n",
            "np",
        ));
    }
}
