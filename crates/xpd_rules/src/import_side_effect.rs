//! Which calls `python/import-side-effect` leaves alone.

use std::collections::HashSet;

use xpd_python::{
    PyNode, SynField, SynKind,
    query::{imports_of, own_nodes},
};

/// Whether the function whose plain-name call is `call` fills the module namespace, as a
/// loader that executes code into `globals()` or `sys.modules` does. Moving such a call into a
/// function would take the names it defines away from the module.
pub fn builds_module_namespace(call: PyNode<'_>) -> bool {
    let Some(function) = call
        .field(SynField::Function)
        .filter(|f| f.kind() == SynKind::Identifier)
    else {
        return false;
    };
    let name = function.text();
    let Some(module) = call
        .ancestors()
        .find(|above| above.kind() == SynKind::Module)
    else {
        return false;
    };
    let mut sys_modules: HashSet<&str> = HashSet::new();
    let mut defs = Vec::new();
    for statement in module.children() {
        match statement.kind() {
            SynKind::ImportStatement | SynKind::ImportFromStatement => {
                for (bound, target) in imports_of(statement) {
                    if target == "sys.modules" {
                        sys_modules.insert(bound);
                    }
                }
            }
            SynKind::FunctionDefinition => defs.push(statement),
            SynKind::DecoratedDefinition => {
                defs.extend(statement.field(SynField::Definition));
            }
            _ => {}
        }
    }
    let mut matching = defs
        .into_iter()
        .filter(|def| def.field(SynField::Name).is_some_and(|n| n.text() == name));
    let (Some(def), None) = (matching.next(), matching.next()) else {
        return false;
    };
    let Some(body) = def.field(SynField::Body) else {
        return false;
    };
    own_nodes(body)
        .into_iter()
        .any(|node| writes_namespace(node, &sys_modules))
}

fn writes_namespace(node: PyNode<'_>, sys_modules: &HashSet<&str>) -> bool {
    let namespace = |object: PyNode<'_>| {
        let text = object.text();
        text == "globals()"
            || text == "sys.modules"
            || (object.kind() == SynKind::Identifier && sys_modules.contains(text))
    };
    match node.kind() {
        SynKind::Assignment | SynKind::AugmentedAssignment => node
            .field(SynField::Left)
            .filter(|left| left.kind() == SynKind::Subscript)
            .and_then(|left| left.field(SynField::Value))
            .is_some_and(|object| namespace(object)),
        SynKind::Call => node.field(SynField::Function).is_some_and(|function| {
            function.kind() == SynKind::Attribute
                && function
                    .field(SynField::Attribute)
                    .is_some_and(|attr| matches!(attr.text(), "update" | "setdefault"))
                && function
                    .field(SynField::Object)
                    .is_some_and(|object| namespace(object))
        }),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use xpd_python::{SynKind, SyntaxView};

    use super::builds_module_namespace;

    #[test]
    fn a_loader_that_fills_the_module_builds_its_namespace() {
        for (source, expected) in [
            ("def load():\n    globals()['x'] = 1\nload()\n", true),
            ("def load():\n    globals().update(x=1)\nload()\n", true),
            (
                "import sys\ndef load():\n    sys.modules['x'] = 1\nload()\n",
                true,
            ),
            (
                "from sys import modules\ndef load():\n    modules.setdefault('x', 1)\nload()\n",
                true,
            ),
            (
                "modules = {}\ndef load():\n    modules['x'] = 1\nload()\n",
                false,
            ),
            (
                "def load():\n    def later():\n        globals()['x'] = 1\nload()\n",
                false,
            ),
            (
                "def load():\n    globals()['x'] = 1\ndef load():\n    pass\nload()\n",
                false,
            ),
            ("def load():\n    print('x')\nload()\n", false),
        ] {
            let view = SyntaxView::parse(source);
            let call = (view.root(source).dfs())
                .filter(|node| node.kind() == SynKind::Call)
                .last()
                .expect("the module ends with a call");
            assert_eq!(builds_module_namespace(call), expected, "{source}");
        }
    }
}
