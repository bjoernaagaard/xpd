//! Questions that one syntax tree answers, without types or other files.

use crate::syntax_view::{PyNode, SynField, SynKind};

/// The name at the left end of `node`, as `frame` in `frame.loc[rows].sum`.
pub fn root_name(node: PyNode<'_>) -> Option<&str> {
    match node.kind() {
        SynKind::Identifier => Some(node.text()),
        SynKind::Attribute => root_name(node.field(SynField::Object)?),
        SynKind::Subscript => root_name(node.field(SynField::Value)?),
        SynKind::Call => root_name(node.field(SynField::Function)?),
        SynKind::ParenthesizedExpression => root_name(code_children(node).next()?),
        _ => None,
    }
}

/// The named children of `node` without its comments and line continuations.
pub fn code_children(node: PyNode<'_>) -> impl Iterator<Item = PyNode<'_>> {
    node.named_children()
        .filter(|child| !matches!(child.kind(), SynKind::Comment | SynKind::LineContinuation))
}

/// The last name of what `call` calls, as `groupby` in `frame.groupby(keys)`.
pub fn called_method_name(call: PyNode<'_>) -> Option<&str> {
    let function = call.field(SynField::Function)?;
    match function.kind() {
        SynKind::Identifier => Some(function.text()),
        SynKind::Attribute => Some(function.field(SynField::Attribute)?.text()),
        _ => None,
    }
}

/// The names that the import statement `import` binds, each with the module or the name of a
/// module that it stands for. A relative import is left out.
pub fn imports_of(import: PyNode<'_>) -> Vec<(&str, String)> {
    let from = match import.kind() {
        SynKind::ImportStatement => None,
        SynKind::ImportFromStatement => {
            let module = (import.field(SynField::ModuleName))
                .filter(|module| module.kind() == SynKind::DottedName);
            let Some(module) = module else {
                return Vec::new();
            };
            Some(module.text())
        }
        _ => return Vec::new(),
    };
    (import.field_children(SynField::Name))
        .filter_map(|name| {
            let (name, alias) = match name.kind() {
                SynKind::DottedName => (name.text(), None),
                SynKind::AliasedImport => (
                    name.field(SynField::Name)?.text(),
                    Some(name.field(SynField::Alias)?.text()),
                ),
                _ => return None,
            };
            Some(match (from, alias) {
                (Some(module), alias) => (alias.unwrap_or(name), format!("{module}.{name}")),
                (None, Some(alias)) => (alias, name.to_owned()),
                (None, None) => {
                    let package = name.split('.').next().unwrap_or(name);
                    (package, package.to_owned())
                }
            })
        })
        .collect()
}

/// Whether `node` introduces a Python lexical scope (module, function, class, or lambda).
fn is_python_scope(node: PyNode<'_>) -> bool {
    matches!(
        node.kind(),
        SynKind::Module | SynKind::FunctionDefinition | SynKind::ClassDefinition | SynKind::Lambda
    )
}

/// Nearest enclosing Python lexical scope ancestor of `node`.
pub fn enclosing_lexical_scope(node: PyNode<'_>) -> Option<PyNode<'_>> {
    node.ancestors().find(|above| is_python_scope(*above))
}

struct LocalNodes<'t> {
    stack: Vec<PyNode<'t>>,
}

impl<'t> Iterator for LocalNodes<'t> {
    type Item = PyNode<'t>;

    fn next(&mut self) -> Option<Self::Item> {
        let node = self.stack.pop()?;
        if !is_python_scope(node) {
            let start = self.stack.len();
            self.stack.extend(node.children());
            self.stack[start..].reverse();
        }
        Some(node)
    }
}

/// Iterates over syntax nodes belonging directly to the lexical scope `root`.
pub fn local_nodes(root: PyNode<'_>) -> impl Iterator<Item = PyNode<'_>> {
    let mut stack = Vec::new();
    if is_python_scope(root) {
        stack.extend(root.children());
        stack.reverse();
    }
    LocalNodes { stack }
}

/// The nodes that run in `body`'s own scope: the decorators but not the bodies of the functions
/// and classes inside it, and no lambdas.
pub fn own_nodes(body: PyNode<'_>) -> Vec<PyNode<'_>> {
    let mut nodes = Vec::new();
    let mut stack = vec![body];
    while let Some(node) = stack.pop() {
        for child in node.children() {
            match child.kind() {
                SynKind::FunctionDefinition | SynKind::ClassDefinition | SynKind::Lambda => {}
                SynKind::DecoratedDefinition => stack.push(child),
                _ => {
                    nodes.push(child);
                    stack.push(child);
                }
            }
        }
    }
    nodes
}

/// Returns the positional (non-keyword, non-comment) arguments of a Python `call`.
pub fn positional_call_args(call: PyNode<'_>) -> Vec<PyNode<'_>> {
    (call.field(SynField::Arguments).into_iter())
        .flat_map(code_children)
        .filter(|arg| arg.kind() != SynKind::KeywordArgument)
        .collect()
}

/// Returns the receiver object of an attribute method `call`, as `model` in `model.fit(X)`.
pub fn call_receiver(call: PyNode<'_>) -> Option<PyNode<'_>> {
    call.field(SynField::Function)?.field(SynField::Object)
}

/// Whether `node` is a docstring: the first named statement of a module, class or function body
/// holding only a string literal.
pub fn is_docstring(node: PyNode<'_>) -> bool {
    if node.kind() != SynKind::ExpressionStatement || !is_docstring_expression(node) {
        return false;
    }
    let Some(parent) = node.parent() else {
        return false;
    };
    let is_doc_container = match parent.kind() {
        SynKind::Module => true,
        SynKind::Block => parent.parent().is_some_and(|owner| {
            matches!(
                owner.kind(),
                SynKind::ClassDefinition | SynKind::FunctionDefinition
            )
        }),
        _ => false,
    };
    if !is_doc_container {
        return false;
    }
    code_children(parent)
        .next()
        .is_some_and(|first| first.range() == node.range())
}

fn is_docstring_expression(statement: PyNode<'_>) -> bool {
    let mut named = code_children(statement);
    let Some(mut value) = named.next() else {
        return false;
    };
    if named.next().is_some() {
        return false;
    }
    while value.kind() == SynKind::ParenthesizedExpression {
        let inner = {
            let mut inside = code_children(value);
            let Some(inner) = inside.next() else {
                return false;
            };
            if inside.next().is_some() {
                return false;
            }
            inner
        };
        value = inner;
    }
    matches!(value.kind(), SynKind::String | SynKind::ConcatenatedString)
}

/// The value that a Python `call` node passes for the keyword `name`.
pub fn keyword_arg<'t>(call: PyNode<'t>, name: &str) -> Option<PyNode<'t>> {
    call.field(SynField::Arguments)?
        .named_children()
        .filter(|argument| argument.kind() == SynKind::KeywordArgument)
        .find(|argument| {
            argument
                .field(SynField::Name)
                .is_some_and(|key| key.text() == name)
        })?
        .field(SynField::Value)
}

/// The text of a string literal with no interpolation, without its quotes.
pub fn python_string_literal(node: PyNode<'_>) -> Option<String> {
    if node.kind() != SynKind::String {
        return None;
    }
    let mut text = String::new();
    for part in node.children() {
        match part.kind() {
            SynKind::StringContent => text.push_str(part.text()),
            SynKind::StringStart | SynKind::StringEnd => {}
            _ => return None,
        }
    }
    Some(text)
}

/// Whether the identifier stands where Python binds a name: a target of an assignment, of a
/// loop or of `as`, a name an import, a `def` or a `class` makes, a parameter of a lambda, a
/// capture of a `case`, or a name of `global`, `nonlocal` or `del`. A parameter of a `def` is
/// not counted, because it belongs to the function and not to the code around it.
pub fn is_bound(identifier: PyNode<'_>) -> bool {
    let mut target = identifier;
    let parent = loop {
        let Some(parent) = target.parent() else {
            return false;
        };
        let holds_targets = matches!(
            parent.kind(),
            SynKind::PatternList
                | SynKind::TuplePattern
                | SynKind::ListPattern
                | SynKind::ListSplatPattern
                | SynKind::DictionarySplatPattern
        );
        if !holds_targets {
            break parent;
        }
        target = parent;
    };
    let directly = match parent.kind() {
        SynKind::Assignment
        | SynKind::AugmentedAssignment
        | SynKind::ForStatement
        | SynKind::ForInClause => target.is_field(SynField::Left),
        SynKind::NamedExpression | SynKind::FunctionDefinition | SynKind::ClassDefinition => {
            target.is_field(SynField::Name)
        }
        SynKind::AliasedImport => target.is_field(SynField::Alias),
        SynKind::GlobalStatement
        | SynKind::NonlocalStatement
        | SynKind::DeleteStatement
        | SynKind::LambdaParameters => true,
        SynKind::DefaultParameter => {
            target.is_field(SynField::Name)
                && parent
                    .parent()
                    .is_some_and(|p| p.kind() == SynKind::LambdaParameters)
        }
        SynKind::ExpressionList => parent
            .parent()
            .is_some_and(|p| p.kind() == SynKind::DeleteStatement),
        SynKind::SplatPattern => true,
        SynKind::AsPattern => parent
            .child(0)
            .is_some_and(|pattern| pattern.kind() == SynKind::CasePattern),
        SynKind::DottedName if in_case_pattern(parent) => {
            parent.named_children().count() == 1
                && parent
                    .parent()
                    .is_some_and(|around| around.kind() != SynKind::ClassPattern)
        }
        SynKind::DottedName => {
            parent.child(0) == Some(target)
                && parent.parent().is_some_and(|import| {
                    matches!(
                        import.kind(),
                        SynKind::ImportStatement | SynKind::ImportFromStatement
                    ) && !parent.is_field(SynField::ModuleName)
                })
        }
        _ => false,
    };
    directly
        || identifier
            .ancestors()
            .take_while(|around| !matches!(around.kind(), SynKind::Block | SynKind::Module))
            .any(|around| around.kind() == SynKind::AsPatternTarget)
}

fn in_case_pattern(node: PyNode<'_>) -> bool {
    node.ancestors()
        .take_while(|around| !matches!(around.kind(), SynKind::Block | SynKind::Module))
        .any(|around| around.kind() == SynKind::CasePattern)
}

/// Whether the identifier is the name of a parameter of a `def`, as `frame` is in
/// `def f(frame: pd.DataFrame, *rest, **options)`, and `rest` and `options` are.
pub fn is_parameter_name(identifier: PyNode<'_>) -> bool {
    let Some(parent) = identifier.parent() else {
        return false;
    };
    let in_parameters = |node: PyNode<'_>| {
        node.parent()
            .is_some_and(|around| around.kind() == SynKind::Parameters)
    };
    match parent.kind() {
        SynKind::Parameters => true,
        SynKind::DefaultParameter | SynKind::TypedDefaultParameter => {
            identifier.is_field(SynField::Name)
        }
        SynKind::TypedParameter => {
            (parent.child(0)).is_some_and(|first| first.index() == identifier.index())
        }
        SynKind::ListSplatPattern | SynKind::DictionarySplatPattern => {
            in_parameters(parent)
                || parent.parent().is_some_and(|typed| {
                    typed.kind() == SynKind::TypedParameter && in_parameters(typed)
                })
        }
        _ => false,
    }
}

/// Whether the identifier names an attribute or a keyword instead of reading a value.
pub fn is_label(identifier: PyNode<'_>) -> bool {
    identifier
        .parent()
        .is_some_and(|parent| match parent.kind() {
            SynKind::Attribute => identifier.is_field(SynField::Attribute),
            SynKind::KeywordArgument => identifier.is_field(SynField::Name),
            _ => false,
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SyntaxView;

    fn names(source: &str, test: impl Fn(PyNode<'_>) -> bool) -> Vec<&str> {
        let view = SyntaxView::parse(source);
        (view.root(source).dfs())
            .filter(|node| node.kind() == SynKind::Identifier && test(*node))
            .map(|node| &source[node.range()])
            .collect()
    }

    fn first<T>(source: &str, kind: SynKind, ask: impl Fn(PyNode<'_>) -> T) -> T {
        let view = SyntaxView::parse(source);
        ask((view.root(source).dfs())
            .find(|node| node.kind() == kind)
            .unwrap())
    }

    #[test]
    fn a_bound_name_is_no_read() {
        for (source, bound) in [
            ("a = b\n", vec!["a"]),
            ("a, (b, *c) = d\n", vec!["a", "b", "c"]),
            ("for a in b: c\n", vec!["a"]),
            ("import a.b as c, d.e\n", vec!["c", "d"]),
            ("from a import b as c, d\n", vec!["c", "d"]),
            ("with a as b: ...\n", vec!["b"]),
            ("(a := b)\n", vec!["a"]),
            ("del a, b\n", vec!["a", "b"]),
            ("lambda a, b=c: d\n", vec!["a", "b"]),
            ("def a(b, c=d): ...\n", vec!["a"]),
            ("a.b = c\na[b] = c\n", vec![]),
            (
                "match a:\n    case [b, *c] | {'k': b, **c} as d: ...\n",
                vec!["b", "c", "b", "c", "d"],
            ),
            (
                "match a:\n    case A(b, c=d) | B.C | {D.E: f} if g: ...\n",
                vec!["b", "d", "f"],
            ),
        ] {
            assert_eq!(names(source, is_bound), bound, "{source}");
        }
    }

    #[test]
    fn a_parameter_of_a_def_is_found_in_every_form() {
        let source = "def f(a, b: T, c=x, d: T = y, *e, **g): ...\nlambda h: h\n";
        assert_eq!(
            names(source, is_parameter_name),
            ["a", "b", "c", "d", "e", "g"]
        );
    }

    #[test]
    fn a_label_is_no_read() {
        assert_eq!(names("a.b(c=d).e\n", is_label), ["b", "c", "e"]);
    }

    #[test]
    fn an_import_gives_each_name_its_target() {
        for (source, found) in [
            ("import a.b, c.d as e\n", vec![("a", "a"), ("e", "c.d")]),
            (
                "from a.b import c, d as e\n",
                vec![("c", "a.b.c"), ("e", "a.b.d")],
            ),
            ("from . import c\n", vec![]),
            ("from a import *\n", vec![]),
        ] {
            let view = SyntaxView::parse(source);
            let import = view.root(source).child(0).unwrap();
            let targets = imports_of(import);
            let shown: Vec<_> = (targets.iter())
                .map(|(name, target)| (*name, target.as_str()))
                .collect();
            assert_eq!(shown, found, "{source}");
        }
    }

    #[test]
    fn a_call_shows_its_parts() {
        let source = "a.b[0].c(1, x=2, # note\n \\\n y)\n";
        first(source, SynKind::Call, |call| {
            assert_eq!(root_name(call), Some("a"));
            assert_eq!(called_method_name(call), Some("c"));
            assert_eq!(call_receiver(call).map(PyNode::text), Some("a.b[0]"));
            assert_eq!(keyword_arg(call, "x").map(PyNode::text), Some("2"));
            assert_eq!(keyword_arg(call, "z"), None);
            let given: Vec<_> = (positional_call_args(call).into_iter())
                .map(PyNode::text)
                .collect();
            assert_eq!(given, ["1", "y"]);
        });
    }

    #[test]
    fn only_the_first_string_of_a_body_is_a_docstring() {
        for (source, found) in [
            ("'a'\n", true),
            ("# note\n('a')\n", true),
            ("('a' \\\n)\n", true),
            ("'a'.b\n", false),
        ] {
            assert_eq!(
                first(source, SynKind::ExpressionStatement, is_docstring),
                found,
                "{source}"
            );
        }
        let source = "if x:\n    'a'\n";
        assert!(!first(source, SynKind::ExpressionStatement, is_docstring));
    }

    #[test]
    fn a_decorator_runs_in_the_scope_around_its_function() {
        let source = "def f():\n    @a(b)\n    def g(c):\n        d\n    e\n";
        first(source, SynKind::Block, |body| {
            let mut found: Vec<_> = (own_nodes(body).into_iter())
                .filter(|node| node.kind() == SynKind::Identifier)
                .map(PyNode::text)
                .collect();
            found.sort_unstable();
            assert_eq!(found, ["a", "b", "e"]);
        });
    }

    #[test]
    fn a_string_with_a_hole_has_no_literal_text() {
        let text = |source| first(source, SynKind::String, python_string_literal);
        assert_eq!(text("'a'\n").as_deref(), Some("a"));
        assert_eq!(text("f'a{b}'\n"), None);
    }

    #[test]
    fn the_nodes_of_a_scope_leave_nested_scopes_out() {
        let source = "a\ndef f():\n    b\nlambda: c\nif d:\n    e\n";
        let view = SyntaxView::parse(source);
        let found: Vec<_> = local_nodes(view.root(source))
            .filter(|node| node.kind() == SynKind::Identifier)
            .map(PyNode::text)
            .collect();
        assert_eq!(found, ["a", "d", "e"]);
        first(source, SynKind::Block, |block| {
            assert_eq!(
                enclosing_lexical_scope(block).map(PyNode::kind),
                Some(SynKind::FunctionDefinition)
            );
        });
    }
}
