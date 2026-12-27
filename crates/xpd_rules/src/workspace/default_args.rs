//! The facts and the fix of `untangle/default-argument`: calls that pass a keyword the value that
//! it has anyway.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use xpd_fix::build::CallEditor;
use xpd_python::query::{
    called_method_name, enclosing_lexical_scope, imports_of, is_bound, is_parameter_name,
    local_nodes, python_string_literal, root_name,
};
use xpd_python::{PyNode, SynField, SynKind};

use super::{INIT, TextEdit, literal_exports, nodes_on_line, text_edit};
use crate::fixers::common::import_binding;

/// `(callee_leaf, keyword)` pairs where another xpd rule asks callers to spell the default out.
pub const EXPLICIT_BY_RULE: &[(&str, &str)] = &[
    ("KFold", "shuffle"),
    ("StratifiedKFold", "shuffle"),
    ("concat", "join"),
    ("contains", "regex"),
    ("cv", "shuffle"),
    ("first", "skipna"),
    ("groupby", "observed"),
    ("join", "how"),
    ("last", "skipna"),
    ("make_scorer", "greater_is_better"),
    ("merge", "how"),
    ("pivot_table", "aggfunc"),
    ("replace", "regex"),
    ("to_csv", "header"),
    ("to_csv", "index"),
];

/// Whether `(callee_leaf, kw_name)` is exempt from `untangle/default-argument`.
pub fn is_explicit_default_kwarg(callee_leaf: &str, kw_name: &str) -> bool {
    EXPLICIT_BY_RULE.contains(&(callee_leaf, kw_name))
}

/// What a call names as the thing it calls.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Callee {
    /// A name of a library with its module, as `numpy.linspace`.
    Symbol(String),
    /// A method of a value whose class the file does not say, as `groupby`.
    Method(String),
}

/// A keyword argument with a literal value, which may repeat the default of the callee.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Keyword {
    pub line: usize,
    pub callee: Callee,
    pub name: String,
    pub value: String,
}

/// What one Python file gives the ledger.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DefaultArgFacts {
    pub keywords: Vec<Keyword>,
    /// The packages the file imports, by the first part of the module name.
    pub packages: BTreeSet<String>,
    /// The names of the functions the file defines.
    pub functions: Vec<String>,
    /// The parameters of each function and class at the top of the module, by its dotted name.
    pub signatures: Vec<(String, Vec<String>)>,
    /// The dotted name of each object that the module exports again, and the name it gets.
    pub reexports: Vec<(String, String)>,
}

/// Whether `node` is a literal without an interpolation, or a number with a sign.
pub(super) fn is_plain_literal(node: PyNode<'_>) -> bool {
    match node.kind() {
        SynKind::Integer
        | SynKind::Float
        | SynKind::True
        | SynKind::False
        | SynKind::NoneLiteral => true,
        SynKind::String => python_string_literal(node).is_some(),
        SynKind::UnaryOperator => (node.field(SynField::Argument))
            .is_some_and(|inner| matches!(inner.kind(), SynKind::Integer | SynKind::Float)),
        _ => false,
    }
}

/// The dotted path that `node` spells, such as `pd.DataFrame`.
fn dotted(node: PyNode<'_>) -> Option<String> {
    match node.kind() {
        SynKind::Identifier => Some(node.text().to_owned()),
        SynKind::Attribute => Some(format!(
            "{}.{}",
            dotted(node.field(SynField::Object)?)?,
            node.field(SynField::Attribute)?.text()
        )),
        _ => None,
    }
}

/// What the import that `name` comes from at `node` stands for. `None` when another binding in a
/// scope around `node` could win.
fn enclosing_import(node: PyNode<'_>, name: &str) -> Option<String> {
    let scopes = std::iter::successors(enclosing_lexical_scope(node), |scope| {
        enclosing_lexical_scope(*scope)
    });
    for scope in scopes {
        let mut imported: Option<(PyNode<'_>, String)> = None;
        let mut bound_import: Option<String> = None;
        for item in local_nodes(scope) {
            match item.kind() {
                SynKind::ImportStatement | SynKind::ImportFromStatement => {
                    for (bound, full) in imports_of(item) {
                        if bound != name {
                            continue;
                        }
                        match &imported {
                            Some((_, previous)) if *previous != full => return None,
                            Some(_) => {}
                            None => imported = Some((item, full)),
                        }
                    }
                }
                SynKind::FunctionDefinition | SynKind::ClassDefinition => {
                    if (item.field(SynField::Name)).is_some_and(|defined| defined.text() == name) {
                        return None;
                    }
                }
                SynKind::Identifier
                    if item.text() == name && (is_bound(item) || is_parameter_name(item)) =>
                {
                    let full = import_binding(item)?;
                    match &bound_import {
                        Some(previous) if *previous != full => return None,
                        Some(_) => {}
                        None => bound_import = Some(full),
                    }
                }
                _ => {}
            }
        }
        if let Some(bound) = bound_import
            && imported.as_ref().is_none_or(|(_, full)| *full != bound)
        {
            return None;
        }
        if let Some((statement, full)) = imported {
            return (statement.range().start < node.range().start).then_some(full);
        }
    }
    None
}

/// The dotted name of the import that `function` reads.
fn resolved_name(function: PyNode<'_>) -> Option<String> {
    let written = dotted(function)?;
    let (head, tail) = written.split_once('.').unwrap_or((&written, ""));
    let mut imported = enclosing_import(function, head)?;
    if !tail.is_empty() {
        imported.push('.');
        imported.push_str(tail);
    }
    Some(imported)
}

/// What `call` calls, by the imports of the file. `None` for a call of the object itself.
fn callee(
    call: PyNode<'_>,
    imports: &HashMap<&str, String>,
    shadowed: &HashSet<&str>,
) -> Option<Callee> {
    let function = call.field(SynField::Function)?;
    let dotted = function.text();
    let plain = (dotted.split('.'))
        .all(|part| !part.is_empty() && part.chars().all(|c| c.is_alphanumeric() || c == '_'));
    let root = root_name(function)?;
    if let (true, Some(module)) = (plain, imports.get(root)) {
        if shadowed.contains(root) {
            return resolved_name(function).map(Callee::Symbol);
        }
        let rest = dotted.strip_prefix(root).unwrap_or("");
        return Some(Callee::Symbol(format!("{module}{rest}")));
    }
    let method = function.kind() == SynKind::Attribute && !matches!(root, "self" | "cls");
    method
        .then(|| called_method_name(call).map(|name| Callee::Method(name.to_owned())))
        .flatten()
}

/// The name and the default of a parameter as the source of a library writes it, as
/// `observed: bool = True`. `None` for a parameter with no default, or with one that a stub
/// file leaves out.
pub fn default_of(written: &str) -> Option<(&str, &str)> {
    let (parameter, default) = written.split_once('=')?;
    let name = parameter
        .split_once(':')
        .map_or(parameter, |(name, _)| name);
    let (name, default) = (name.trim(), default.trim());
    (!name.starts_with('*') && default != "...").then_some((name, default))
}

/// Whether the literal `passed` is the value `default`, whichever quotes a string has.
pub fn same_value(passed: &str, default: &str) -> bool {
    let unquoted = |text: &str| {
        let quote = text.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        text.strip_prefix(quote)?
            .strip_suffix(quote)
            .map(str::to_owned)
    };
    match (unquoted(passed), unquoted(default)) {
        (Some(passed), Some(default)) => passed == default,
        (None, None) => passed == default,
        _ => false,
    }
}

/// The names of the functions that the file defines, methods and nested functions included.
pub fn function_names(root: PyNode<'_>) -> Vec<String> {
    root.dfs()
        .filter(|node| node.kind() == SynKind::FunctionDefinition)
        .filter_map(|node| node.field(SynField::Name))
        .map(|name| name.text().to_owned())
        .collect()
}

/// Adds the leaves below `node` without comments. A string counts as one leaf.
fn collect_tokens<'t>(node: PyNode<'t>, tokens: &mut Vec<PyNode<'t>>) {
    match node.kind() {
        SynKind::Comment | SynKind::LineContinuation => {}
        kind if kind != SynKind::String && !node.is_leaf() => {
            for child in node.children() {
                collect_tokens(child, tokens);
            }
        }
        _ => tokens.push(node),
    }
}

/// Whether `comma` is what makes the code around it a tuple.
fn makes_tuple(comma: PyNode<'_>) -> bool {
    comma.parent().is_some_and(|parent| {
        let commas = (parent.children()).filter(|child| child.kind() == SynKind::TokenComma);
        matches!(parent.kind(), SynKind::Tuple | SynKind::Subscript) && commas.count() == 1
    })
}

/// Adds a string with its line breaks escaped and its continued lines joined.
fn push_string(node: PyNode<'_>, text: &mut String) {
    let source = node.source();
    let mut push = |part: &str| text.push_str(&part.replace("\r\n", "\\n").replace('\n', "\\n"));
    let mut start = node.range().start;
    for escape in node
        .dfs()
        .filter(|inner| inner.kind() == SynKind::EscapeSequence)
    {
        if escape.text().ends_with('\n') {
            push(&source[start..escape.range().start]);
            start = escape.range().end;
        }
    }
    push(&source[start..node.range().end]);
}

/// The source of `node` on one line, without comments.
fn one_line(node: PyNode<'_>) -> String {
    let source = node.source();
    let mut tokens = Vec::new();
    collect_tokens(node, &mut tokens);
    let mut text = String::new();
    let mut previous: Option<PyNode<'_>> = None;
    for &token in &tokens {
        if let Some(previous) = previous {
            let between = &source[previous.range().end..token.range().start];
            if !between.contains('\n') {
                text.push_str(between);
            } else if matches!(token.text(), ")" | "]" | "}") {
                if previous.kind() == SynKind::TokenComma && !makes_tuple(previous) {
                    text.pop();
                }
            } else if !matches!(previous.text(), "(" | "[" | "{") {
                text.push(' ');
            }
        }
        if token.kind() == SynKind::String {
            push_string(token, &mut text);
        } else {
            text.push_str(token.text());
        }
        previous = Some(token);
    }
    text
}

/// The function whose parameters a call of `definition` fills.
fn called_function(definition: PyNode<'_>) -> Option<PyNode<'_>> {
    if definition.kind() == SynKind::FunctionDefinition {
        return Some(definition);
    }
    definition
        .field(SynField::Body)?
        .named_children()
        .find(|item| {
            item.kind() == SynKind::FunctionDefinition
                && (item.field(SynField::Name)).is_some_and(|name| name.text() == "__init__")
        })
}

fn signatures(root: PyNode<'_>, module: &str) -> Vec<(String, Vec<String>)> {
    root.named_children()
        .filter(|item| {
            matches!(
                item.kind(),
                SynKind::FunctionDefinition | SynKind::ClassDefinition
            )
        })
        .filter_map(|definition| {
            let name = definition.field(SynField::Name)?;
            let written = called_function(definition)
                .and_then(|function| function.field(SynField::Parameters))
                .into_iter()
                .flat_map(PyNode::named_children)
                .filter(|parameter| parameter.kind() != SynKind::Comment)
                .map(one_line)
                .collect();
            Some((format!("{module}.{}", name.text()), written))
        })
        .collect()
}

/// The names that the `from` imports at the top of the module give to the objects of other
/// modules, when the module is a package or a literal `__all__` lists them.
fn reexports(root: PyNode<'_>, module: &str, path: &Path) -> Vec<(String, String)> {
    let package = path.file_name().is_some_and(|name| name == INIT);
    let exports: Option<BTreeSet<String>> = if package {
        None
    } else {
        let Some(names) = literal_exports(root) else {
            return Vec::new();
        };
        Some(names.into_iter().collect())
    };
    let mut found = Vec::new();
    for import in root
        .named_children()
        .filter(|node| node.kind() == SynKind::ImportFromStatement)
    {
        let Some(from) = import.field(SynField::ModuleName) else {
            continue;
        };
        let tail = from.text().trim_start_matches('.');
        let dots = from.text().len() - tail.len();
        let resolved = if dots == 0 {
            tail.to_owned()
        } else {
            let mut base = module;
            for _ in 0..dots - usize::from(package) {
                base = base.rsplit_once('.').map_or("", |(parent, _)| parent);
            }
            match (base, tail) {
                ("", _) => continue,
                (base, "") => base.to_owned(),
                (base, tail) => format!("{base}.{tail}"),
            }
        };
        for item in import.field_children(SynField::Name) {
            let name = item.field(SynField::Name).unwrap_or(item);
            let public = item.field(SynField::Alias).unwrap_or(name).text();
            let hidden = public.starts_with('_')
                || exports
                    .as_ref()
                    .is_some_and(|names| !names.contains(public));
            if !hidden {
                found.push((
                    format!("{resolved}.{}", name.text()),
                    format!("{module}.{public}"),
                ));
            }
        }
    }
    found
}

/// The facts of the file at `path`. `module` is its dotted name, if other files can import it.
pub fn extract_default_arg_facts(
    root: PyNode<'_>,
    module: Option<&str>,
    path: &Path,
) -> DefaultArgFacts {
    let mut facts = DefaultArgFacts {
        functions: function_names(root),
        ..DefaultArgFacts::default()
    };
    if let Some(module) = module {
        facts.signatures = signatures(root, module);
        facts.reexports = reexports(root, module, path);
    }
    let mut imports: HashMap<&str, String> = HashMap::new();
    let mut shadowed: HashSet<&str> = HashSet::new();
    for node in root.dfs() {
        match node.kind() {
            SynKind::ImportStatement | SynKind::ImportFromStatement => {
                for (bound, module) in imports_of(node) {
                    facts
                        .packages
                        .extend(module.split('.').next().map(str::to_owned));
                    if (node.parent()).is_none_or(|parent| parent.kind() != SynKind::Module)
                        || imports.contains_key(bound)
                    {
                        shadowed.insert(bound);
                    }
                    imports.insert(bound, module);
                }
            }
            SynKind::Identifier
                if is_parameter_name(node) || is_bound(node) && import_binding(node).is_none() =>
            {
                shadowed.insert(node.text());
            }
            _ => {}
        }
    }
    for call in root.dfs().filter(|node| node.kind() == SynKind::Call) {
        let Some(arguments) = call.field(SynField::Arguments) else {
            continue;
        };
        let keywords: Vec<(usize, &str, &str)> = (arguments.children())
            .filter(|argument| argument.kind() == SynKind::KeywordArgument)
            .filter_map(|argument| {
                let value = argument
                    .field(SynField::Value)
                    .filter(|value| is_plain_literal(*value))?;
                let name = argument.field(SynField::Name)?;
                Some((argument.line(), name.text(), value.text()))
            })
            .collect();
        if keywords.is_empty() {
            continue;
        }
        let Some(callee) = callee(call, &imports, &shadowed) else {
            continue;
        };
        facts
            .keywords
            .extend(keywords.into_iter().map(|(line, name, value)| Keyword {
                line,
                callee: callee.clone(),
                name: name.to_owned(),
                value: value.to_owned(),
            }));
    }
    facts
}

/// The edit that strips `kw_name` from the one call that passes it on `line`.
///
/// The finding names only a line and a keyword. When two calls on that line pass the
/// keyword, as in `np.sum(np.stack(xs, axis=0), axis=0)`, the default may belong to either
/// one, so this returns `None` and the finding keeps its plan instead of losing the wrong
/// keyword. It also returns `None` when the edit would lose a comment.
pub fn fix_default_argument(root: PyNode<'_>, line: usize, kw_name: &str) -> Option<Vec<TextEdit>> {
    let mut calls = nodes_on_line(root, line)
        .filter(|node| {
            node.kind() == SynKind::KeywordArgument
                && (node.field(SynField::Name)).is_some_and(|name| name.text() == kw_name)
        })
        .filter_map(|keyword| keyword.parent()?.parent())
        .filter(|call| call.kind() == SynKind::Call);
    let call = calls.next()?;
    if calls.next().is_some() {
        return None;
    }
    let leaf = called_method_name(call).or_else(|| {
        let function = call.field(SynField::Function)?;
        function.text().rsplit('.').next()
    });
    if leaf.is_some_and(|leaf| is_explicit_default_kwarg(leaf, kw_name)) {
        return None;
    }
    let edit = CallEditor::new(call)?.remove_keyword(kw_name)?;
    Some(vec![text_edit(&edit)])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::tests::{fixed, on};

    fn facts(source: &str, path: &str) -> DefaultArgFacts {
        on(source, |root| {
            extract_default_arg_facts(root, Some("pkg.a"), Path::new(path))
        })
    }

    fn callees(source: &str) -> Vec<Callee> {
        (facts(source, "pkg/a.py").keywords.into_iter())
            .map(|keyword| keyword.callee)
            .collect()
    }

    #[test]
    fn a_keyword_goes_with_its_comma() {
        for (source, line, name, result) in [
            ("f(a, n=1)\n", 1, "n", Some("f(a)\n")),
            ("f(n=1)\n", 1, "n", Some("f()\n")),
            ("f(n=1, m=2)\n", 1, "n", Some("f(m=2)\n")),
            ("f(\n    a,\n    n=1,\n)\n", 3, "n", Some("f(\n    a,\n)\n")),
            ("f(\n    a,\n    n=1,\n)\n", 1, "n", None),
            ("f(a,  # note\n  n=1)\n", 2, "n", None),
            ("g(f(a, n=1), n=1)\n", 1, "n", None),
            ("g(f(a, n=1), m=1)\n", 1, "n", Some("g(f(a), m=1)\n")),
            ("class A(B, n=1): ...\n", 1, "n", None),
            ("a.merge(b, how='inner')\n", 1, "how", None),
            ("f()(n=1)\n", 1, "n", Some("f()()\n")),
            ("f(a)\n", 1, "n", None),
            ("f(a, n=1)\n", 2, "n", None),
        ] {
            let found = fixed(source, |root| fix_default_argument(root, line, name));
            assert_eq!(found.as_deref(), result, "{source}");
        }
    }

    #[test]
    fn a_callee_is_named_by_its_import() {
        let symbol = |name: &str| vec![Callee::Symbol(name.to_owned())];
        let method = |name: &str| vec![Callee::Method(name.to_owned())];
        for (source, expected) in [
            (
                "import numpy as np\nnp.sum(x, axis=None)\n",
                symbol("numpy.sum"),
            ),
            (
                "from numpy import sum as s\ns(x, axis=None)\n",
                symbol("numpy.sum"),
            ),
            (
                "import a as n\ndef f():\n    import b as n\n    n.g(x=1)\n",
                symbol("b.g"),
            ),
            ("import a as n\nn = 1\nn.g(x=1)\n", vec![]),
            ("frame.groupby(k, sort=True)\n", method("groupby")),
            ("self.run(sort=True)\n", vec![]),
            ("run(sort=True)\n", vec![]),
            ("frame.sort(by=k)\n", vec![]),
            ("frame.sort(by=f'{k}')\n", vec![]),
        ] {
            assert_eq!(callees(source), expected, "{source}");
        }
    }

    #[test]
    fn a_file_lists_its_signatures_and_exports() {
        let source = "from .b import c, _d, e as g\nfrom x import y\n\nclass K:\n    def __init__(\n        self,\n        a: int = 1,  # note\n        *,\n        s='x',\n    ): ...\n\ndef f(a, b=(1,\n    2,\n)): ...\n";
        let found = facts(source, "pkg/a/__init__.py");
        assert_eq!(found.functions, ["__init__", "f"]);
        assert_eq!(found.packages, BTreeSet::from(["x".to_owned()]));
        let owned =
            |names: &[&str]| -> Vec<String> { names.iter().map(|&name| name.to_owned()).collect() };
        assert_eq!(
            found.signatures,
            [
                (
                    "pkg.a.K".to_owned(),
                    owned(&["self", "a: int = 1", "*", "s='x'"])
                ),
                ("pkg.a.f".to_owned(), owned(&["a", "b=(1, 2)"])),
            ]
        );
        let pair = |old: &str, new: &str| (old.to_owned(), new.to_owned());
        assert_eq!(
            found.reexports,
            [
                pair("pkg.a.b.c", "pkg.a.c"),
                pair("pkg.a.b.e", "pkg.a.g"),
                pair("x.y", "pkg.a.y"),
            ]
        );
        assert_eq!(facts(source, "pkg/a.py").reexports, []);
        let listed = format!("{source}__all__ = ['g']\n");
        assert_eq!(
            facts(&listed, "pkg/a.py").reexports,
            [pair("pkg.b.e", "pkg.a.g")]
        );
    }

    #[test]
    fn a_default_is_compared_without_its_quotes() {
        assert_eq!(
            default_of("observed: bool = True"),
            Some(("observed", "True"))
        );
        assert_eq!(default_of("a=..."), None);
        assert_eq!(default_of("a: int"), None);
        assert!(same_value("'a'", "\"a\""));
        assert!(same_value("1", "1"));
        assert!(!same_value("'1'", "1"));
    }
}
