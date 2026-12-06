//! Minimal pure tree-sitter Python module and callable extractors for `index`, `nodes`, and `steps`.

use serde::Deserialize;

use crate::syntax::{self, Node, Root};

/// One parameter of a Python function. `*args` and `**kwargs` are left out.
#[derive(Debug)]
pub(crate) struct Parameter {
    pub(crate) name: String,
    pub(crate) hinted: bool,
    /// The parameter has a default.
    pub(crate) optional: bool,
}

/// One decorator of a Python definition.
pub(crate) struct Decorator<'r> {
    /// The dotted name, such as `config.when`.
    pub(crate) path: String,
    pub(crate) node: Node<'r>,
}

/// A function at the top of a Python module.
pub(crate) struct Function<'r> {
    pub(crate) name: String,
    /// The name has no leading underscore.
    pub(crate) exported: bool,
    /// The `def`, without its decorators.
    pub(crate) definition: Node<'r>,
    pub(crate) decorators: Vec<Decorator<'r>>,
    pub(crate) parameters: Vec<Parameter>,
}

/// The functions and the `name = value` statements at the top of a Python module, in the order
/// of the file.
#[derive(Default)]
pub(crate) struct Module<'r> {
    pub(crate) functions: Vec<Function<'r>>,
    /// Each assigned name with its value.
    pub(crate) assignments: Vec<(String, Node<'r>)>,
}

/// What the top of the Python module in `root` defines.
pub(crate) fn python_module(root: &Root) -> Module<'_> {
    let mut module = Module::default();
    for stmt in root.root().named_children() {
        match stmt.kind().as_ref() {
            "function_definition" => {
                if let Some(func) = extract_function(stmt, Vec::new()) {
                    module.functions.push(func);
                }
            }
            "decorated_definition" => {
                let Some(def) = stmt.field("definition") else {
                    continue;
                };
                if def.kind() == "function_definition" {
                    let decorators: Vec<Decorator<'_>> = stmt
                        .named_children()
                        .filter(|c| c.kind() == "decorator")
                        .filter_map(|dec| {
                            decorator_path(&dec).map(|path| Decorator { path, node: dec })
                        })
                        .collect();
                    if let Some(func) = extract_function(def, decorators) {
                        module.functions.push(func);
                    }
                }
            }
            "expression_statement" => {
                if let Some(assign) = stmt
                    .named_children()
                    .next()
                    .filter(|n| n.kind() == "assignment")
                    && let Some(left) = assign.field("left").filter(|l| l.kind() == "identifier")
                    && let Some(right) = assign.field("right")
                {
                    module.assignments.push((left.text().into_owned(), right));
                }
            }
            _ => {}
        }
    }
    module
}

fn extract_function<'r>(
    definition: Node<'r>,
    decorators: Vec<Decorator<'r>>,
) -> Option<Function<'r>> {
    let name = definition.field("name")?.text().into_owned();
    let exported = !name.starts_with('_');
    let mut parameters = Vec::new();
    if let Some(params) = definition.field("parameters") {
        for param in params.named_children() {
            if let Some(p) = extract_parameter(&param) {
                parameters.push(p);
            }
        }
    }
    Some(Function {
        name,
        exported,
        definition,
        decorators,
        parameters,
    })
}

fn extract_parameter(param: &Node<'_>) -> Option<Parameter> {
    let (name_node, hinted, optional) = match param.kind().as_ref() {
        "identifier" => (param.clone(), false, false),
        "typed_parameter" => (param.named_children().next()?, true, false),
        "default_parameter" => (param.field("name")?, false, true),
        "typed_default_parameter" => (param.field("name")?, true, true),
        _ => return None,
    };
    if name_node.kind() != "identifier" {
        return None;
    }
    let name = name_node.text().into_owned();
    (!name.starts_with('*')).then_some(Parameter {
        name,
        hinted,
        optional,
    })
}

fn decorator_path(decorator: &Node<'_>) -> Option<String> {
    let expr = decorator.named_children().next()?;
    let target = if expr.kind() == "call" {
        expr.field("function")?
    } else {
        expr
    };
    Some(target.text().into_owned())
}

/// One part of the parameter list of a Python function: a parameter, or a `*` or `/` that
/// stands alone between parameters.
#[derive(Debug, Clone, Deserialize)]
pub(crate) struct ParameterText {
    /// The name of a parameter, with `args` for `*args` and `kwargs` for `**kwargs`. `None` for
    /// a `*` or `/` that stands alone.
    pub(crate) name: Option<String>,
    /// The part as the source writes it, with its type annotation and its default, on one line.
    pub(crate) written: String,
}

/// A function or method of a Python file.
#[derive(Debug)]
pub(crate) struct Callable {
    pub(crate) name: String,
    /// The line of its first decorator, or of its `def`, counted from 1.
    pub(crate) line: usize,
    /// Its parameter list, in the order of the source.
    pub(crate) parameters: Vec<ParameterText>,
}

/// Every function and method of the Python source `src`.
pub(crate) fn python_callables(src: &str) -> Vec<Callable> {
    let root = syntax::parse(src);
    let mut out = Vec::new();
    for node in root.root().dfs() {
        if node.kind() != "function_definition" {
            continue;
        }
        let Some(name) = node.field("name") else {
            continue;
        };
        let line = match node.parent() {
            Some(parent) if parent.kind() == "decorated_definition" => {
                parent.start_pos().line() + 1
            }
            _ => node.start_pos().line() + 1,
        };
        let mut parameters = Vec::new();
        if let Some(params) = node.field("parameters") {
            for param in params.named_children() {
                if param.kind() == "comment" {
                    continue;
                }
                let stands_alone = matches!(
                    param.kind().as_ref(),
                    "keyword_separator" | "positional_separator"
                );
                let pname = if stands_alone {
                    None
                } else {
                    callable_param_name(&param)
                };
                parameters.push(ParameterText {
                    name: pname,
                    written: one_line(src, &param),
                });
            }
        }
        out.push(Callable {
            name: name.text().into_owned(),
            line,
            parameters,
        });
    }
    out
}

fn callable_param_name(param: &Node<'_>) -> Option<String> {
    match param.kind().as_ref() {
        "identifier" => Some(param.text().into_owned()),
        "default_parameter" | "typed_default_parameter" => {
            param.field("name").map(|n| n.text().into_owned())
        }
        "typed_parameter" => param
            .named_children()
            .next()
            .and_then(|n| callable_param_name(&n)),
        "list_splat_pattern" | "dictionary_splat_pattern" => param
            .named_children()
            .find(|n| n.kind() == "identifier")
            .map(|n| n.text().into_owned()),
        _ => None,
    }
}

/// The source of `node` on one line, without comments.
fn one_line(src: &str, node: &Node<'_>) -> String {
    let mut tokens = Vec::new();
    collect_tokens(node, &mut tokens);
    let mut text = String::new();
    let mut previous: Option<&Node<'_>> = None;
    for token in &tokens {
        if let Some(previous) = previous {
            let between = &src[previous.range().end..token.range().start];
            if !between.contains('\n') {
                text.push_str(between);
            } else if matches!(token.kind().as_ref(), ")" | "]" | "}") {
                if previous.kind() == "," && !makes_tuple(previous) {
                    text.pop();
                }
            } else if !matches!(previous.kind().as_ref(), "(" | "[" | "{") {
                text.push(' ');
            }
        }
        if token.kind() == "string" {
            push_string(src, token, &mut text);
        } else {
            text.push_str(&src[token.range()]);
        }
        previous = Some(token);
    }
    text
}

fn makes_tuple(comma: &Node<'_>) -> bool {
    comma.parent().is_some_and(|parent| {
        matches!(parent.kind().as_ref(), "tuple" | "subscript")
            && parent.children().filter(|c| c.kind() == ",").count() == 1
    })
}

fn push_string(src: &str, node: &Node<'_>, text: &mut String) {
    let mut push = |part: &str| text.push_str(&part.replace("\r\n", "\\n").replace('\n', "\\n"));
    let mut start = node.range().start;
    for escape in node.dfs().filter(|n| n.kind() == "escape_sequence") {
        if src[escape.range()].ends_with('\n') {
            push(&src[start..escape.range().start]);
            start = escape.range().end;
        }
    }
    push(&src[start..node.range().end]);
}

fn collect_tokens<'r>(node: &Node<'r>, tokens: &mut Vec<Node<'r>>) {
    match node.kind().as_ref() {
        "comment" | "line_continuation" => {}
        kind if kind != "string" && node.children().len() > 0 => {
            for child in node.children() {
                collect_tokens(&child, tokens);
            }
        }
        _ => tokens.push(node.clone()),
    }
}
