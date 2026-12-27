//! What one Python file says about itself, read without the rest of its project.
//!
//! [`extract_module_facts`] walks the [`SyntaxView`] of Ruff's syntax tree. The facts hold names
//! and line numbers, and neither nodes nor byte offsets. Their maps and sets are ordered, so equal
//! facts have equal values and Salsa can stop where an edit changes none of them.

use std::collections::{BTreeMap, BTreeSet};

#[cfg(feature = "semantics")]
use ruff_db::files::File;
#[cfg(feature = "semantics")]
use ruff_db::source::source_text;
use ruff_python_ast::visitor::source_order::{SourceOrderVisitor, walk_expr, walk_stmt};
use ruff_python_ast::{Expr, Stmt};
use ruff_text_size::{Ranged, TextRange};
use serde::{Deserialize, Serialize};

#[cfg(feature = "semantics")]
use crate::Db;
use crate::notebook::{CellOffsets, NotebookDocument, NotebookError, parse_cells};
use crate::query::{
    called_method_name, code_children, is_docstring, is_label, python_string_literal,
};
use crate::syntax_view::{PyNode, SynField, SynKind, SyntaxView};

/// Whether a reader of the module can resolve its names.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Bindings {
    Static,
    /// The module has a syntax error, evaluates code, imports `*` or reflects on attributes.
    #[default]
    Dynamic,
}

/// When an import statement runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ImportScope {
    /// When the module itself is imported.
    TopLevel,
    /// When a function or lambda runs.
    Deferred,
    /// Never, because a branch on `TYPE_CHECKING` guards it.
    TypeChecking,
}

/// One name that an import statement binds, before anything looks for the module. A `*` import and
/// a `__future__` import bind no such name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawImport {
    /// The number of leading dots. An absolute import has none.
    pub level: u32,
    /// The dotted module, such as `a.b`. `None` for `from . import c`.
    pub module: Option<String>,
    /// The name that a `from` import takes from the module. `None` for `import a.b`.
    pub name: Option<String>,
    /// The name after `as`. Without one, the module of an `import` or the name of a `from` import.
    pub bound: String,
    pub is_from: bool,
    /// The line of the statement, from 1.
    pub line: usize,
    pub scope: ImportScope,
}

/// Which side of a [`Forwarder`] calls the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ForwarderDirection {
    /// A method whose body only calls a top-level function of the module.
    MethodToFunction,
    /// A top-level function whose body only builds a class of the module and calls one method.
    FunctionToMethod,
}

/// A public method and a function where one does nothing but call the other.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Forwarder {
    pub direction: ForwarderDirection,
    pub class_name: String,
    pub method: String,
    pub function: String,
    /// The line of the `def` that forwards, from 1.
    pub line: usize,
}

/// A top-level `left = module_binding.attr` without a type, which can alias a symbol of another
/// module.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DottedAliasCandidate {
    pub left: String,
    pub module_binding: String,
    pub attr: String,
    pub line: usize,
}

/// An `__init__` parameter that is stored on `self.<attr>` and that its class never reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnreadInitCandidate {
    pub class_name: String,
    pub param: String,
    pub attr: String,
    pub line: usize,
}

/// A function or class at the top of the module.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TopLevelDefinition {
    pub name: String,
    /// The line of the `def` or `class`, from 1, and not that of a decorator.
    pub line: usize,
    pub decorated: bool,
    /// `None` for a class, and for a function with `*args` or `**kwargs`, whose calls cannot be
    /// matched to its parameters.
    pub parameters: Option<Vec<String>>,
    /// The identifiers in the definition and its decorators, except its own name.
    pub references: BTreeSet<String>,
    /// What a plain function calls when that one call is its whole body and it adds or rearranges
    /// arguments.
    pub thin_wrapper_callee: Option<String>,
    /// Whether `@overload` or a route, CLI, tool or registration decorator is on the definition.
    pub route_or_overload_decorated: bool,
    /// The statements in the body of a function without its docstring. `None` for a class and for
    /// a generator, whose body cannot move to a call site.
    pub body_statements: Option<usize>,
}

/// One call, under the last part of the name it calls.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ParsedCall {
    pub name: String,
    pub line: usize,
    /// The first line of the statement that holds the call.
    pub statement_line: usize,
}

/// What one Python file says about itself. Lines count from 1. In a notebook they are lines of the
/// joined source, which [`NotebookDocument::cell_for_line`] maps to cells.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PythonModuleFacts {
    /// The number of lines.
    pub loc: usize,
    /// The number of statements at any depth, without docstrings.
    pub statements: usize,
    /// The first line of the module docstring that is not empty, cut after 88 characters.
    pub doc: Option<String>,
    pub has_dunder_all: bool,
    /// The names in `__all__` when it is one list or tuple of string literals.
    pub static_all: Option<Vec<String>>,
    pub bindings: Bindings,
    pub has_main_guard: bool,
    /// Whether the module holds only imports, `__all__`, strings and plain aliases.
    pub is_facade: bool,
    pub imports: Vec<RawImport>,
    /// How often each identifier is written.
    pub mentions: BTreeMap<String, usize>,
    /// How often each identifier is written in an import statement.
    pub import_mentions: BTreeMap<String, usize>,
    /// The identifiers in top-level code outside imports and definitions.
    pub top_level_mentions: BTreeSet<String>,
    /// The names that strings and `IPython` commands use, such as those in `__all__` or a doctest.
    pub quoted: BTreeSet<String>,
    /// The dotted modules that strings name, such as `"pkg.plugins.foo"`.
    pub quoted_modules: BTreeSet<String>,
    pub definitions: Vec<TopLevelDefinition>,
    /// The name of every `def`, also of methods and nested functions.
    pub function_names: Vec<String>,
    pub calls: Vec<ParsedCall>,
    /// The attributes that are read on anything but `self`.
    pub external_attr_reads: BTreeSet<String>,
    /// These come from every file. The caller leaves out those in tests and scripts.
    pub unread_init_candidates: Vec<UnreadInitCandidate>,
    /// The attributes that each top-level class reads on `self`.
    pub class_self_reads: BTreeMap<String, BTreeSet<String>>,
    /// The last part of the name of each direct base of each top-level class.
    pub class_bases: Vec<(String, Vec<String>)>,
    pub dotted_aliases: Vec<DottedAliasCandidate>,
    /// The lines of the top-level imports, without those of `__future__` and `warnings`, when the
    /// module holds only imports, `__all__`, strings, aliases, `pass` and calls of `warn`.
    pub compat_reexport_import_lines: Option<Vec<usize>>,
    pub forwarders: Vec<Forwarder>,
}

impl PythonModuleFacts {
    /// Whether the module exports `name`: a static `__all__` lists it, or the name is public and
    /// there is no `__all__`. A dynamic `__all__` exports nothing that can be proven.
    pub fn exports(&self, name: &str) -> bool {
        match &self.static_all {
            Some(names) => names.iter().any(|exported| exported == name),
            None => !self.has_dunder_all && !name.starts_with('_'),
        }
    }
}

/// The facts of the Python module `source`. After a syntax error they hold what the parser could
/// recover, and the bindings are [`Bindings::Dynamic`].
pub fn extract_module_facts(source: &str) -> PythonModuleFacts {
    extract_module_facts_with_view(source, &SyntaxView::parse(source))
}

/// Extracts module facts from the syntax view already parsed for `source`.
pub fn extract_module_facts_with_view(source: &str, view: &SyntaxView) -> PythonModuleFacts {
    facts_of(view.root(source))
}

/// The facts of a Jupyter notebook, from the JSON text of its `.ipynb` file.
pub fn extract_notebook_module_facts(raw_json: &str) -> Result<PythonModuleFacts, NotebookError> {
    let document = NotebookDocument::from_source_code(raw_json)?;
    Ok(notebook_facts(
        document.source_code(),
        document.cell_offsets(),
    ))
}

/// The facts of `file`, which is a Python module or a Jupyter notebook. An edit that changes no
/// fact, such as other words in a comment, does not run the queries that read them. A file that
/// cannot be read has the facts of an empty module with [`Bindings::Dynamic`].
#[cfg(feature = "semantics")]
#[salsa::tracked(returns(ref))]
pub fn module_facts(db: &dyn Db, file: File) -> PythonModuleFacts {
    let source = source_text(db, file);
    let mut facts = match source.as_notebook() {
        Some(notebook) => notebook_facts(notebook.source_code(), notebook.cell_offsets()),
        None => extract_module_facts(source.as_str()),
    };
    if source.read_error().is_some() {
        facts.bindings = Bindings::Dynamic;
    }
    facts
}

/// The `IPython` commands of a notebook, such as `%time f()`, `!ls` and `frame?`.
#[derive(Default)]
struct IpythonCommands<'a> {
    found: Vec<(TextRange, &'a str)>,
}

impl<'a> SourceOrderVisitor<'a> for IpythonCommands<'a> {
    fn visit_stmt(&mut self, statement: &'a Stmt) {
        if let Stmt::IpyEscapeCommand(command) = statement {
            self.found.push((command.range(), &command.value));
        } else {
            walk_stmt(self, statement);
        }
    }

    fn visit_expr(&mut self, expression: &'a Expr) {
        if let Expr::IpyEscapeCommand(command) = expression {
            self.found.push((command.range(), &command.value));
        } else {
            walk_expr(self, expression);
        }
    }
}

/// `source` with a `0` and spaces in place of each range. Every other byte keeps its offset and
/// its line.
fn mask(source: &str, ranges: impl Iterator<Item = TextRange>) -> String {
    let mut bytes = source.as_bytes().to_vec();
    for range in ranges {
        let covered = &mut bytes[range.start().to_usize()..range.end().to_usize()];
        for byte in covered.iter_mut() {
            if !matches!(byte, b'\n' | b'\r') {
                *byte = b' ';
            }
        }
        if let Some(first) = covered.first_mut() {
            *first = b'0';
        }
    }
    String::from_utf8(bytes).expect("a command covers whole characters")
}

/// The facts of the joined cells `source`. A [`SyntaxView`] has no node for an `IPython` command,
/// so it reads each one as the number `0`. The names in a command count like those in a string.
fn notebook_facts(source: &str, cells: &CellOffsets) -> PythonModuleFacts {
    let parsed = parse_cells(source, cells);
    let mut commands = IpythonCommands::default();
    commands.visit_body(&parsed.syntax().body);
    if commands.found.is_empty() {
        return facts_of(SyntaxView::from_parsed(source, &parsed).root(source));
    }
    let masked = mask(source, commands.found.iter().map(|(range, _)| *range));
    let view = SyntaxView::from_parsed(&masked, &parse_cells(&masked, cells));
    let mut facts = facts_of(view.root(&masked));
    for (_, command) in &commands.found {
        collect_string_facts(command, &mut facts.quoted, &mut facts.quoted_modules);
    }
    if !parsed.errors().is_empty() {
        facts.bindings = Bindings::Dynamic;
    }
    facts
}

fn facts_of(module: PyNode<'_>) -> PythonModuleFacts {
    let top = inspect_top_level(module);
    let classes = class_facts(module);
    let mut facts = PythonModuleFacts {
        loc: module.source().lines().count(),
        statements: count_statements(module),
        doc: doc_summary(module),
        has_dunder_all: top.has_dunder_all,
        static_all: literal_exports(module),
        bindings: if is_reflective(module) {
            Bindings::Dynamic
        } else {
            Bindings::Static
        },
        has_main_guard: top.has_main_guard,
        is_facade: top.is_facade,
        imports: Vec::new(),
        mentions: BTreeMap::new(),
        import_mentions: BTreeMap::new(),
        top_level_mentions: top.mentions,
        quoted: BTreeSet::new(),
        quoted_modules: BTreeSet::new(),
        definitions: definitions(module),
        function_names: Vec::new(),
        calls: Vec::new(),
        external_attr_reads: BTreeSet::new(),
        unread_init_candidates: classes.unread_init,
        class_self_reads: classes.self_reads,
        class_bases: classes.bases,
        dotted_aliases: top.dotted_aliases,
        compat_reexport_import_lines: top.compat_reexport_import_lines,
        forwarders: forwarders(module),
    };
    for node in module.dfs() {
        match node.kind() {
            SynKind::Identifier => {
                let name = node.text();
                if node.ancestors().any(is_import) {
                    *facts.import_mentions.entry(name.to_owned()).or_default() += 1;
                }
                *facts.mentions.entry(name.to_owned()).or_default() += 1;
            }
            SynKind::StringContent => {
                collect_string_facts(node.text(), &mut facts.quoted, &mut facts.quoted_modules);
            }
            SynKind::ImportStatement | SynKind::ImportFromStatement => {
                collect_imports(node, &mut facts.imports);
            }
            SynKind::FunctionDefinition => {
                if let Some(name) = node.field(SynField::Name) {
                    facts.function_names.push(name.text().to_owned());
                }
            }
            SynKind::Call => facts.calls.extend(parse_call(node)),
            SynKind::Attribute => {
                if let Some((object, attribute)) = attribute_parts(node)
                    && !is_name(object, "self")
                    && !is_assignment_target(node)
                {
                    facts
                        .external_attr_reads
                        .insert(attribute.text().to_owned());
                }
            }
            _ => {}
        }
    }
    facts
}

fn is_name(node: PyNode<'_>, name: &str) -> bool {
    node.kind() == SynKind::Identifier && node.text() == name
}

fn is_import(node: PyNode<'_>) -> bool {
    matches!(
        node.kind(),
        SynKind::ImportStatement | SynKind::ImportFromStatement
    )
}

/// The object and the name of the attribute `node`.
fn attribute_parts(node: PyNode<'_>) -> Option<(PyNode<'_>, PyNode<'_>)> {
    Some((
        node.field(SynField::Object)?,
        node.field(SynField::Attribute)?,
    ))
}

/// The definition in `item` and whether it has a decorator. `item` itself when it has none.
fn undecorated(item: PyNode<'_>) -> Option<(PyNode<'_>, bool)> {
    if item.kind() == SynKind::DecoratedDefinition {
        Some((item.field(SynField::Definition)?, true))
    } else {
        Some((item, false))
    }
}

/// The number of statements in `root` at any depth, without docstrings.
fn count_statements(root: PyNode<'_>) -> usize {
    root.dfs()
        .filter(|node| {
            matches!(
                node.kind(),
                SynKind::ExpressionStatement
                    | SynKind::ReturnStatement
                    | SynKind::DeleteStatement
                    | SynKind::RaiseStatement
                    | SynKind::PassStatement
                    | SynKind::BreakStatement
                    | SynKind::ContinueStatement
                    | SynKind::GlobalStatement
                    | SynKind::NonlocalStatement
                    | SynKind::AssertStatement
                    | SynKind::ImportStatement
                    | SynKind::ImportFromStatement
                    | SynKind::FutureImportStatement
                    | SynKind::TypeAliasStatement
                    | SynKind::IfStatement
                    | SynKind::ForStatement
                    | SynKind::WhileStatement
                    | SynKind::WithStatement
                    | SynKind::TryStatement
                    | SynKind::MatchStatement
                    | SynKind::FunctionDefinition
                    | SynKind::ClassDefinition
            ) && !is_docstring(*node)
        })
        .count()
}

fn doc_summary(module: PyNode<'_>) -> Option<String> {
    let first = code_children(module).next()?;
    if first.kind() != SynKind::ExpressionStatement {
        return None;
    }
    let text = python_string_literal(first.named_children().next()?)?;
    let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    Some(match line.char_indices().nth(88) {
        Some((end, _)) => format!("{}...", &line[..end]),
        None => line.to_owned(),
    })
}

/// The strings of a top-level `__all__ = [...]` that is the only use of `__all__`.
fn literal_exports(module: PyNode<'_>) -> Option<Vec<String>> {
    let mut uses = module.dfs().filter(|node| is_name(*node, "__all__"));
    let (Some(target), None) = (uses.next(), uses.next()) else {
        return None;
    };
    let assignment = target.parent()?;
    let statement = assignment.parent()?;
    if assignment.kind() != SynKind::Assignment
        || !target.is_field(SynField::Left)
        || statement.kind() != SynKind::ExpressionStatement
        || statement.parent() != Some(module)
    {
        return None;
    }
    let value = assignment.field(SynField::Right)?;
    if !matches!(value.kind(), SynKind::List | SynKind::Tuple) {
        return None;
    }
    value.named_children().map(python_string_literal).collect()
}

fn is_reflective(module: PyNode<'_>) -> bool {
    module.error_count() > 0
        || module.dfs().any(|node| match node.kind() {
            SynKind::WildcardImport => true,
            SynKind::Identifier => matches!(
                node.text(),
                "eval"
                    | "exec"
                    | "locals"
                    | "globals"
                    | "vars"
                    | "getattr"
                    | "setattr"
                    | "delattr"
                    | "hasattr"
            ),
            _ => false,
        })
}

/// The dotted name `node` without the spaces that Python allows around its dots.
fn dotted_text(node: PyNode<'_>) -> String {
    let parts: Vec<&str> = node.text().split('.').map(str::trim).collect();
    parts.join(".")
}

fn collect_imports(statement: PyNode<'_>, into: &mut Vec<RawImport>) {
    let is_from = statement.kind() == SynKind::ImportFromStatement;
    let line = statement.line();
    let scope = import_scope(statement);
    let (mut level, mut from_module) = (0, None);
    if let Some(module) = statement.field(SynField::ModuleName) {
        if module.kind() == SynKind::RelativeImport {
            level = module.child(0).map_or(1, |prefix| {
                u32::try_from(prefix.children().count()).unwrap_or(u32::MAX)
            });
            from_module = module
                .children()
                .find(|child| child.kind() == SynKind::DottedName)
                .map(dotted_text);
        } else {
            from_module = Some(dotted_text(module));
        }
    }
    for item in statement.field_children(SynField::Name) {
        let (target, alias) = if item.kind() == SynKind::AliasedImport {
            let Some(target) = item.field(SynField::Name) else {
                continue;
            };
            (target, item.field(SynField::Alias))
        } else {
            (item, None)
        };
        let target = dotted_text(target);
        let bound = alias.map_or_else(|| target.clone(), |alias| alias.text().to_owned());
        let (module, name) = if is_from {
            (from_module.clone(), Some(target))
        } else {
            (Some(target), None)
        };
        into.push(RawImport {
            level,
            module,
            name,
            bound,
            is_from,
            line,
            scope,
        });
    }
}

/// The value of `condition` at runtime, where `TYPE_CHECKING` is false. `None` when it depends on
/// anything else.
fn runtime_truth(condition: PyNode<'_>) -> Option<bool> {
    match condition.kind() {
        SynKind::ParenthesizedExpression => code_children(condition).next().and_then(runtime_truth),
        SynKind::True => Some(true),
        SynKind::False => Some(false),
        SynKind::Identifier | SynKind::Attribute => {
            is_type_checking_name(condition).then_some(false)
        }
        SynKind::NotOperator => condition
            .field(SynField::Argument)
            .and_then(runtime_truth)
            .map(|value| !value),
        SynKind::BooleanOperator => {
            let left = condition.field(SynField::Left).and_then(runtime_truth);
            let right = condition.field(SynField::Right).and_then(runtime_truth);
            let decides = condition.field(SynField::Operator)?.kind() == SynKind::TokenOr;
            if left == Some(decides) || right == Some(decides) {
                Some(decides)
            } else {
                left.and(right)
            }
        }
        SynKind::ComparisonOperator => {
            let mut operands = code_children(condition);
            let (Some(left), Some(right), None) =
                (operands.next(), operands.next(), operands.next())
            else {
                return None;
            };
            let equal = runtime_truth(left)? == runtime_truth(right)?;
            match condition.field(SynField::Operators)?.kind() {
                SynKind::TokenEqualEqual | SynKind::TokenIs => Some(equal),
                SynKind::TokenNotEqual | SynKind::TokenIsNot => Some(!equal),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Whether `node` is `TYPE_CHECKING` or an attribute of that name, as in `typing.TYPE_CHECKING`.
fn is_type_checking_name(node: PyNode<'_>) -> bool {
    is_name(node, "TYPE_CHECKING")
        || node.kind() == SynKind::Attribute
            && node
                .field(SynField::Attribute)
                .is_some_and(|attribute| attribute.text() == "TYPE_CHECKING")
}

/// The value at runtime of the condition of an `if` or `elif` that reads `TYPE_CHECKING`.
fn type_checking_runtime_truth(branch: PyNode<'_>) -> Option<bool> {
    let condition = branch.field(SynField::Condition)?;
    if !condition.dfs().any(is_type_checking_name) {
        return None;
    }
    runtime_truth(condition)
}

fn import_scope(import: PyNode<'_>) -> ImportScope {
    let mut scope = ImportScope::TopLevel;
    let mut child = import;
    for ancestor in import.ancestors() {
        match ancestor.kind() {
            SynKind::IfStatement | SynKind::ElifClause => {
                let only_for_types = match type_checking_runtime_truth(ancestor) {
                    Some(false) => child.is_field(SynField::Consequence),
                    Some(true) => {
                        ancestor.kind() == SynKind::IfStatement
                            && matches!(child.kind(), SynKind::ElseClause | SynKind::ElifClause)
                    }
                    None => false,
                };
                if only_for_types {
                    return ImportScope::TypeChecking;
                }
            }
            SynKind::FunctionDefinition | SynKind::Lambda => scope = ImportScope::Deferred,
            _ => {}
        }
        child = ancestor;
    }
    scope
}

/// The names that `text` uses the way code does: called, as in a doctest that writes
/// `total(rows)`, or read from an object, as in source built from `module.Name`. Prose that only
/// mentions a name does not count.
fn names_used_as_code(text: &str) -> impl Iterator<Item = &str> {
    let bytes = text.as_bytes();
    let part_of_name = |byte: &u8| byte.is_ascii_alphanumeric() || *byte == b'_';
    let mut next = 0;
    std::iter::from_fn(move || {
        loop {
            let start = next + bytes.get(next..)?.iter().position(part_of_name)?;
            let end = bytes[start..]
                .iter()
                .position(|byte| !part_of_name(byte))
                .map_or(bytes.len(), |length| start + length);
            next = end;
            let called = bytes.get(end) == Some(&b'(');
            let read_from_object = start > 0 && bytes[start - 1] == b'.';
            if (called || read_from_object) && !bytes[start].is_ascii_digit() {
                return Some(&text[start..end]);
            }
        }
    })
}

/// Adds what the string `content` can name: one identifier, `module:attr`, a dotted module, and
/// the names it uses as code.
fn collect_string_facts(
    content: &str,
    quoted: &mut BTreeSet<String>,
    quoted_modules: &mut BTreeSet<String>,
) {
    let is_path = |text: &str| is_identifier_like(text) || is_dotted_module(text);
    let trimmed = content.trim_start_matches('.');
    if is_identifier_like(trimmed) {
        quoted.insert(trimmed.to_owned());
    } else if let Some((module, attribute)) = trimmed.split_once(':')
        && is_path(module)
        && is_path(attribute)
    {
        quoted_modules.insert(module.to_owned());
        quoted.extend(module.rsplit('.').next().map(str::to_owned));
        quoted.extend(attribute.split('.').next().map(str::to_owned));
    } else if is_dotted_module(trimmed) {
        quoted_modules.insert(trimmed.to_owned());
        quoted.extend(trimmed.rsplit('.').next().map(str::to_owned));
    }
    quoted.extend(names_used_as_code(content).map(str::to_owned));
}

fn is_identifier_like(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|c| c.is_alphanumeric() || c == '_')
}

fn is_dotted_module(text: &str) -> bool {
    text.contains('.') && text.split('.').all(is_identifier_like)
}

/// What the statements at the top of a module show.
#[derive(Default)]
struct TopLevel {
    has_dunder_all: bool,
    has_main_guard: bool,
    is_facade: bool,
    compat_reexport_import_lines: Option<Vec<usize>>,
    dotted_aliases: Vec<DottedAliasCandidate>,
    mentions: BTreeSet<String>,
}

fn inspect_top_level(module: PyNode<'_>) -> TopLevel {
    let mut top = TopLevel::default();
    let mut has_import = false;
    let mut only_facade_items = true;
    let mut only_compat_items = true;
    let mut import_lines = Vec::new();
    for child in module.named_children() {
        match child.kind() {
            SynKind::Comment | SynKind::FutureImportStatement => {}
            SynKind::PassStatement => only_facade_items = false,
            SynKind::ImportStatement | SynKind::ImportFromStatement => {
                has_import = true;
                if !is_warnings_import(child) {
                    import_lines.push(child.line());
                }
            }
            SynKind::FunctionDefinition
            | SynKind::ClassDefinition
            | SynKind::DecoratedDefinition
            | SynKind::TypeAliasStatement => {
                only_facade_items = false;
                only_compat_items = false;
            }
            SynKind::ExpressionStatement => {
                collect_identifiers(child, &mut top.mentions);
                let expression = child.named_children().next();
                if let Some(alias) = expression.and_then(dotted_alias) {
                    top.dotted_aliases.push(alias);
                    only_facade_items = false;
                    continue;
                }
                match expression {
                    Some(node) if node.kind() == SynKind::String => {}
                    Some(node) if assigns_dunder_all(node) => top.has_dunder_all = true,
                    Some(node) if is_plain_alias(node) => {}
                    Some(node) if is_warn_call(node) => only_facade_items = false,
                    _ => {
                        only_facade_items = false;
                        only_compat_items = false;
                    }
                }
            }
            kind => {
                only_facade_items = false;
                only_compat_items = false;
                top.has_main_guard |= kind == SynKind::IfStatement && is_main_guard(child);
                collect_identifiers(child, &mut top.mentions);
            }
        }
    }
    top.is_facade = has_import && only_facade_items;
    top.compat_reexport_import_lines =
        (only_compat_items && !import_lines.is_empty()).then_some(import_lines);
    top
}

fn collect_identifiers(node: PyNode<'_>, into: &mut BTreeSet<String>) {
    into.extend(
        node.dfs()
            .filter(|item| item.kind() == SynKind::Identifier)
            .map(|item| item.text().to_owned()),
    );
}

/// The two sides of an assignment without a type.
fn untyped_assignment(node: PyNode<'_>) -> Option<(PyNode<'_>, PyNode<'_>)> {
    if node.kind() != SynKind::Assignment || node.field(SynField::Type).is_some() {
        return None;
    }
    Some((node.field(SynField::Left)?, node.field(SynField::Right)?))
}

/// The alias that `left = module.attr` makes. A private name or a constant makes none.
fn dotted_alias(node: PyNode<'_>) -> Option<DottedAliasCandidate> {
    let (left, right) = untyped_assignment(node)?;
    if left.kind() != SynKind::Identifier || right.kind() != SynKind::Attribute {
        return None;
    }
    let name = left.text();
    let is_constant = name
        .chars()
        .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
    let (object, attribute) = attribute_parts(right)?;
    if name.starts_with('_') || is_constant || object.kind() != SynKind::Identifier {
        return None;
    }
    Some(DottedAliasCandidate {
        left: name.to_owned(),
        module_binding: object.text().to_owned(),
        attr: attribute.text().to_owned(),
        line: node.line(),
    })
}

fn assigns_dunder_all(node: PyNode<'_>) -> bool {
    matches!(
        node.kind(),
        SynKind::Assignment | SynKind::AugmentedAssignment
    ) && node
        .field(SynField::Left)
        .is_some_and(|left| is_name(left, "__all__"))
}

/// Whether `node` is `alias = name`, where the alias is neither `_` nor a dunder name.
fn is_plain_alias(node: PyNode<'_>) -> bool {
    untyped_assignment(node).is_some_and(|(left, right)| {
        let alias = left.text();
        left.kind() == SynKind::Identifier
            && right.kind() == SynKind::Identifier
            && alias != "_"
            && !(alias.starts_with("__") && alias.ends_with("__"))
    })
}

fn is_warnings_import(statement: PyNode<'_>) -> bool {
    if statement.kind() == SynKind::ImportFromStatement {
        return statement
            .field(SynField::ModuleName)
            .is_some_and(|module| module.text() == "warnings");
    }
    let mut names = statement.field_children(SynField::Name).peekable();
    names.peek().is_some() && names.all(|name| name.text() == "warnings")
}

fn is_warn_call(node: PyNode<'_>) -> bool {
    node.kind() == SynKind::Call && called_method_name(node) == Some("warn")
}

/// The name itself, or the attribute of a dotted name. `None` for any other expression.
fn last_name(node: PyNode<'_>) -> Option<&str> {
    match node.kind() {
        SynKind::Identifier => Some(node.text()),
        SynKind::Attribute => node.field(SynField::Attribute).map(PyNode::text),
        _ => None,
    }
}

fn is_main_guard(statement: PyNode<'_>) -> bool {
    statement
        .field(SynField::Condition)
        .is_some_and(|condition| {
            condition.dfs().any(|node| is_name(node, "__name__"))
                && condition
                    .dfs()
                    .any(|node| node.kind() == SynKind::StringContent && node.text() == "__main__")
        })
}

fn definitions(module: PyNode<'_>) -> Vec<TopLevelDefinition> {
    module
        .named_children()
        .filter_map(|item| {
            let (definition, decorated) = undecorated(item)?;
            let is_class = match definition.kind() {
                SynKind::FunctionDefinition => false,
                SynKind::ClassDefinition => true,
                _ => return None,
            };
            let name = definition.field(SynField::Name)?;
            let references = item
                .dfs()
                .filter(|node| node.kind() == SynKind::Identifier && *node != name)
                .map(|node| node.text().to_owned())
                .collect();
            let parameters = (!is_class).then(|| parameters(definition)).flatten();
            let thin_wrapper_callee = parameters
                .as_deref()
                .filter(|_| !decorated)
                .and_then(|parameters| thin_wrapper_callee(definition, name.text(), parameters));
            let body_statements = definition
                .field(SynField::Body)
                .filter(|body| !is_class && !body.dfs().any(|node| node.kind() == SynKind::Yield))
                .map(count_statements);
            Some(TopLevelDefinition {
                name: name.text().to_owned(),
                line: definition.line(),
                decorated,
                parameters,
                references,
                thin_wrapper_callee,
                route_or_overload_decorated: decorated && has_route_or_overload_decorator(item),
                body_statements,
            })
        })
        .collect()
}

/// The parameters of `definition`. `None` when it takes `*args` or `**kwargs`.
fn parameters(definition: PyNode<'_>) -> Option<Vec<String>> {
    let mut names = Vec::new();
    for parameter in definition.field(SynField::Parameters)?.named_children() {
        let name = match parameter.kind() {
            SynKind::Identifier => parameter,
            SynKind::TypedParameter => parameter
                .child(0)
                .filter(|name| name.kind() == SynKind::Identifier)?,
            SynKind::DefaultParameter | SynKind::TypedDefaultParameter => {
                parameter.field(SynField::Name)?
            }
            SynKind::ListSplatPattern | SynKind::DictionarySplatPattern => return None,
            _ => continue,
        };
        names.push(name.text().to_owned());
    }
    Some(names)
}

/// The statements in the body of `definition`, without comments and its docstring.
fn body_code(definition: PyNode<'_>) -> Option<Vec<PyNode<'_>>> {
    let body = definition.field(SynField::Body)?;
    Some(
        code_children(body)
            .filter(|statement| !is_docstring(*statement))
            .collect(),
    )
}

/// The call that a `return` or an expression statement consists of.
fn statement_call(statement: PyNode<'_>) -> Option<PyNode<'_>> {
    if !matches!(
        statement.kind(),
        SynKind::ReturnStatement | SynKind::ExpressionStatement
    ) {
        return None;
    }
    statement
        .named_children()
        .next()
        .filter(|node| node.kind() == SynKind::Call)
}

/// The call that is the whole body of `definition`.
fn only_call(definition: PyNode<'_>) -> Option<PyNode<'_>> {
    match body_code(definition)?.as_slice() {
        [only] => statement_call(*only),
        _ => None,
    }
}

/// The argument list of `call`. `None` when the argument is a bare generator.
fn argument_list(call: PyNode<'_>) -> Option<PyNode<'_>> {
    call.field(SynField::Arguments)
        .filter(|arguments| arguments.kind() == SynKind::ArgumentList)
}

/// What the function `name` calls when that one call is its whole body. `None` when it has no
/// parameters, passes them on unchanged, passes nothing, or calls its own name.
fn thin_wrapper_callee(
    definition: PyNode<'_>,
    name: &str,
    parameters: &[String],
) -> Option<String> {
    if parameters.is_empty() {
        return None;
    }
    let call = only_call(definition)?;
    let callee = call.field(SynField::Function)?.text();
    if callee.rsplit('.').next() == Some(name) {
        return None;
    }
    let arguments: Vec<_> = code_children(argument_list(call)?).collect();
    let passes = |argument: PyNode<'_>, parameter: &str| {
        is_name(argument, parameter)
            || argument.kind() == SynKind::KeywordArgument
                && [SynField::Name, SynField::Value].into_iter().all(|side| {
                    argument
                        .field(side)
                        .is_some_and(|node| is_name(node, parameter))
                })
    };
    let only_forwards = arguments.len() == parameters.len()
        && arguments
            .iter()
            .zip(parameters)
            .all(|(argument, parameter)| passes(*argument, parameter));
    (!arguments.is_empty() && !only_forwards).then(|| callee.to_owned())
}

const ROUTE_DECORATORS: &[&str] = &[
    "api_route",
    "callback",
    "command",
    "delete",
    "exception_handler",
    "field_validator",
    "fixture",
    "get",
    "head",
    "hookimpl",
    "job",
    "listener",
    "middleware",
    "model_validator",
    "on_event",
    "options",
    "patch",
    "post",
    "prompt",
    "put",
    "register",
    "resource",
    "route",
    "singledispatch",
    "task",
    "tool",
    "validator",
    "websocket",
];

fn has_route_or_overload_decorator(decorated: PyNode<'_>) -> bool {
    decorated
        .children()
        .filter(|child| child.kind() == SynKind::Decorator)
        .filter_map(|decorator| {
            let expression = decorator.named_children().next()?;
            last_name(if expression.kind() == SynKind::Call {
                expression.field(SynField::Function)?
            } else {
                expression
            })
        })
        .any(|name| name == "overload" || ROUTE_DECORATORS.contains(&name))
}

fn parse_call(call: PyNode<'_>) -> Option<ParsedCall> {
    let name = called_method_name(call)?;
    let statement = std::iter::once(call).chain(call.ancestors()).find(|node| {
        node.parent()
            .is_some_and(|parent| matches!(parent.kind(), SynKind::Module | SynKind::Block))
    });
    Some(ParsedCall {
        name: name.to_owned(),
        line: call.line(),
        statement_line: statement.unwrap_or(call).line(),
    })
}

/// Whether an assignment writes to `node`, alone or in a pattern.
fn is_assignment_target(node: PyNode<'_>) -> bool {
    let mut current = node;
    while let Some(parent) = current.parent() {
        match parent.kind() {
            SynKind::Assignment | SynKind::AugmentedAssignment => {
                return current.is_field(SynField::Left);
            }
            SynKind::PatternList
            | SynKind::TuplePattern
            | SynKind::ListPattern
            | SynKind::ParenthesizedExpression => current = parent,
            _ => return false,
        }
    }
    false
}

/// Bases whose constructor parameters the framework reads, so the class need not.
const EXCLUDED_INIT_BASES: &[&str] = &[
    "ABC",
    "ABCMeta",
    "BaseEstimator",
    "BaseException",
    "BaseModel",
    "BaseSettings",
    "ClassifierMixin",
    "ClusterMixin",
    "Enum",
    "Exception",
    "Flag",
    "Generic",
    "IntEnum",
    "IntFlag",
    "IsolatedAsyncioTestCase",
    "Meta",
    "NamedTuple",
    "Namespace",
    "Protocol",
    "RegressorMixin",
    "RootModel",
    "Signature",
    "SimpleNamespace",
    "StrEnum",
    "TestCase",
    "TransformerMixin",
    "TypedDict",
    "UserDict",
    "UserList",
    "UserString",
    "Warning",
    "bytes",
    "dict",
    "float",
    "int",
    "list",
    "object",
    "set",
    "str",
    "tuple",
];

#[derive(Default)]
struct ClassFacts {
    unread_init: Vec<UnreadInitCandidate>,
    self_reads: BTreeMap<String, BTreeSet<String>>,
    bases: Vec<(String, Vec<String>)>,
}

fn class_facts(module: PyNode<'_>) -> ClassFacts {
    let mut facts = ClassFacts::default();
    for (class, decorated) in module.named_children().filter_map(undecorated) {
        if class.kind() != SynKind::ClassDefinition {
            continue;
        }
        let Some(name) = class.field(SynField::Name).map(PyNode::text) else {
            continue;
        };
        let bases = base_names(class);
        let self_reads: BTreeSet<String> = class
            .dfs()
            .filter(|node| node.kind() == SynKind::Attribute && !is_assignment_target(*node))
            .filter_map(attribute_parts)
            .filter(|(object, _)| is_name(*object, "self"))
            .map(|(_, attribute)| attribute.text().to_owned())
            .collect();
        if !decorated
            && !bases
                .iter()
                .any(|base| EXCLUDED_INIT_BASES.contains(&base.as_str()))
            && let Some(body) = class.field(SynField::Body)
            && !uses_reflection(class, body)
        {
            collect_unread_init(name, body, &self_reads, &mut facts.unread_init);
        }
        facts.bases.push((name.to_owned(), bases));
        facts.self_reads.insert(name.to_owned(), self_reads);
    }
    facts
}

fn base_names(class: PyNode<'_>) -> Vec<String> {
    let Some(bases) = class.field(SynField::Superclasses) else {
        return Vec::new();
    };
    bases
        .named_children()
        .filter_map(|base| {
            last_name(if base.kind() == SynKind::Subscript {
                base.field(SynField::Value)?
            } else {
                base
            })
        })
        .map(str::to_owned)
        .collect()
}

/// The methods in the body of a class, with or without a decorator, and their names.
fn methods(body: PyNode<'_>) -> impl Iterator<Item = (&str, PyNode<'_>)> {
    body.named_children()
        .filter_map(undecorated)
        .filter(|(method, _)| method.kind() == SynKind::FunctionDefinition)
        .filter_map(|(method, _)| Some((method.field(SynField::Name)?.text(), method)))
}

/// Whether the class can read its attributes by name, itself or as an estimator.
fn uses_reflection(class: PyNode<'_>, body: PyNode<'_>) -> bool {
    methods(body).any(|(name, _)| {
        matches!(
            name,
            "get_params" | "set_params" | "__getattr__" | "__getattribute__" | "__dir__"
        )
    }) || class.dfs().any(|node| match node.kind() {
        SynKind::Identifier => matches!(
            node.text(),
            "vars" | "getattr" | "setattr" | "hasattr" | "asdict" | "fields"
        ),
        SynKind::Attribute => {
            last_name(node).is_some_and(|name| matches!(name, "__dict__" | "__slots__"))
        }
        _ => false,
    })
}

/// Adds the `__init__` parameters whose only use is `self.<attr> = param`, when the class never
/// reads that attribute. A class without another method only holds data and gives none.
fn collect_unread_init(
    class_name: &str,
    body: PyNode<'_>,
    self_reads: &BTreeSet<String>,
    into: &mut Vec<UnreadInitCandidate>,
) {
    let has_other_method =
        methods(body).any(|(name, _)| !(name.starts_with("__") && name.ends_with("__")));
    let Some((_, init)) = methods(body)
        .filter(|(name, _)| *name == "__init__" && has_other_method)
        .last()
    else {
        return;
    };
    let (Some(names), Some(init_body)) = (parameters(init), init.field(SynField::Body)) else {
        return;
    };
    let mut reads: BTreeMap<&str, usize> = names
        .iter()
        .filter(|name| *name != "self" && !name.starts_with('_'))
        .map(|name| (name.as_str(), 0))
        .collect();
    for node in init_body.dfs() {
        if node.kind() == SynKind::Identifier
            && let Some(count) = reads.get_mut(node.text())
            && !is_assignment_target(node)
            && !is_label(node)
        {
            *count += 1;
        }
    }
    for statement in init_body.named_children() {
        let Some(assignment) = (statement.kind() == SynKind::ExpressionStatement)
            .then(|| statement.named_children().next())
            .flatten()
            .filter(|node| node.kind() == SynKind::Assignment)
        else {
            continue;
        };
        let (Some(left), Some(right)) = (
            assignment.field(SynField::Left),
            assignment.field(SynField::Right),
        ) else {
            continue;
        };
        if left.kind() == SynKind::Attribute
            && right.kind() == SynKind::Identifier
            && let Some((object, attribute)) = attribute_parts(left)
            && is_name(object, "self")
            && reads.get(right.text()) == Some(&1)
            && !self_reads.contains(attribute.text())
        {
            into.push(UnreadInitCandidate {
                class_name: class_name.to_owned(),
                param: right.text().to_owned(),
                attr: attribute.text().to_owned(),
                line: assignment.line(),
            });
        }
    }
}

fn forwarders(module: PyNode<'_>) -> Vec<Forwarder> {
    let mut functions = BTreeSet::new();
    let mut plain_functions = Vec::new();
    let mut classes = Vec::new();
    for (definition, decorated) in module.named_children().filter_map(undecorated) {
        let Some(name) = definition.field(SynField::Name).map(PyNode::text) else {
            continue;
        };
        match definition.kind() {
            SynKind::FunctionDefinition => {
                functions.insert(name);
                if !decorated {
                    plain_functions.push((name, definition));
                }
            }
            SynKind::ClassDefinition => classes.push((name, definition)),
            _ => {}
        }
    }
    let class_names: BTreeSet<&str> = classes.iter().map(|(name, _)| *name).collect();
    let mut found = Vec::new();
    for (class_name, class) in classes {
        let Some(body) = class.field(SynField::Body) else {
            continue;
        };
        for method in body.named_children() {
            if method.kind() == SynKind::FunctionDefinition
                && let Some((name, function)) = method_forward(method, &functions)
            {
                found.push(Forwarder {
                    direction: ForwarderDirection::MethodToFunction,
                    class_name: class_name.to_owned(),
                    method: name.to_owned(),
                    function: function.to_owned(),
                    line: method.line(),
                });
            }
        }
    }
    for (name, function) in plain_functions {
        if let Some((class_name, method)) = function_forward(function, &class_names) {
            found.push(Forwarder {
                direction: ForwarderDirection::FunctionToMethod,
                class_name: class_name.to_owned(),
                method: method.to_owned(),
                function: name.to_owned(),
                line: function.line(),
            });
        }
    }
    found
}

/// The name of a function that can forward: it is public and not `async`.
fn forwarding_name(definition: PyNode<'_>) -> Option<&str> {
    let name = definition.field(SynField::Name)?.text();
    let is_async = definition
        .children()
        .any(|child| child.kind() == SynKind::TokenAsync);
    (!name.starts_with('_') && !is_async).then_some(name)
}

/// The method and the function when the public `method` only calls a top-level function with its
/// parameters, attributes of `self` and literals.
fn method_forward<'t>(
    method: PyNode<'t>,
    functions: &BTreeSet<&str>,
) -> Option<(&'t str, &'t str)> {
    let name = forwarding_name(method)?;
    let parameters = all_parameters(method)?;
    let receiver = *parameters.first()?;
    let call = only_call(method)?;
    let callee = call.field(SynField::Function)?;
    let target = callee.text();
    if callee.kind() != SynKind::Identifier
        || !functions.contains(target)
        || parameters.contains(&target)
    {
        return None;
    }
    let is_own_attribute = |argument: PyNode<'_>| {
        argument.kind() == SynKind::Attribute
            && argument
                .field(SynField::Object)
                .is_some_and(|object| is_name(object, receiver))
    };
    has_plain_arguments(call, &parameters, is_own_attribute).then_some((name, target))
}

/// The class and the method when the public `function` only builds a class of the module and calls
/// a public method on it, in one expression or through one local name.
fn function_forward<'t>(
    function: PyNode<'t>,
    classes: &BTreeSet<&str>,
) -> Option<(&'t str, &'t str)> {
    forwarding_name(function)?;
    let parameters = all_parameters(function)?;
    let (construct, invoke) = match body_code(function)?.as_slice() {
        [only] => {
            let call = statement_call(*only)?;
            (
                call.field(SynField::Function)?.field(SynField::Object)?,
                call,
            )
        }
        [first, second] => {
            let assignment = (first.kind() == SynKind::ExpressionStatement)
                .then(|| first.named_children().next())
                .flatten()?;
            let (local, value) = untyped_assignment(assignment)?;
            let call = statement_call(*second)?;
            let receiver = call.field(SynField::Function)?.field(SynField::Object)?;
            if local.kind() != SynKind::Identifier
                || parameters.contains(&local.text())
                || !is_name(receiver, local.text())
            {
                return None;
            }
            (value, call)
        }
        _ => return None,
    };
    if construct.kind() != SynKind::Call {
        return None;
    }
    let class = construct.field(SynField::Function)?;
    let method = invoke
        .field(SynField::Function)?
        .field(SynField::Attribute)?
        .text();
    let forwards = class.kind() == SynKind::Identifier
        && classes.contains(class.text())
        && !method.starts_with('_')
        && has_plain_arguments(construct, &parameters, |_| false)
        && has_plain_arguments(invoke, &parameters, |_| false);
    forwards.then_some((class.text(), method))
}

/// The parameters of `definition`, with `*args` and `**kwargs`.
fn all_parameters(definition: PyNode<'_>) -> Option<Vec<&str>> {
    let mut names = Vec::new();
    for parameter in definition.field(SynField::Parameters)?.named_children() {
        let name = match parameter.kind() {
            SynKind::Identifier => Some(parameter),
            SynKind::TypedParameter
            | SynKind::ListSplatPattern
            | SynKind::DictionarySplatPattern => parameter
                .named_children()
                .find(|child| child.kind() == SynKind::Identifier),
            SynKind::DefaultParameter | SynKind::TypedDefaultParameter => {
                parameter.field(SynField::Name)
            }
            _ => None,
        };
        names.extend(name.map(PyNode::text));
    }
    Some(names)
}

/// Whether each argument of `call` is a parameter, a literal, or a node that `extra` takes. It can
/// also be a keyword or a splat of one of these.
fn has_plain_arguments(
    call: PyNode<'_>,
    parameters: &[&str],
    extra: impl Fn(PyNode<'_>) -> bool,
) -> bool {
    argument_list(call).is_some_and(|arguments| {
        code_children(arguments).all(|argument| {
            let value = match argument.kind() {
                SynKind::KeywordArgument => argument.field(SynField::Value),
                SynKind::ListSplat | SynKind::DictionarySplat => argument.named_children().next(),
                _ => Some(argument),
            };
            value.is_some_and(|value| {
                value.kind() == SynKind::Identifier && parameters.contains(&value.text())
                    || is_literal(value)
                    || extra(value)
            })
        })
    })
}

/// Whether `node` is a number, a bool, `None` or a string without values in it.
fn is_literal(node: PyNode<'_>) -> bool {
    let is_number = |node: PyNode<'_>| matches!(node.kind(), SynKind::Integer | SynKind::Float);
    match node.kind() {
        SynKind::True | SynKind::False | SynKind::NoneLiteral => true,
        SynKind::String => python_string_literal(node).is_some(),
        SynKind::UnaryOperator => node.field(SynField::Argument).is_some_and(is_number),
        _ => is_number(node),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts(source: &str) -> PythonModuleFacts {
        extract_module_facts(source)
    }

    fn set(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|name| (*name).to_owned()).collect()
    }

    fn definition(source: &str) -> TopLevelDefinition {
        facts(source).definitions.pop().unwrap()
    }

    fn unread(source: &str) -> Vec<String> {
        (facts(source).unread_init_candidates.into_iter())
            .map(|found| {
                format!(
                    "{}.{}={}:{}",
                    found.class_name, found.attr, found.param, found.line
                )
            })
            .collect()
    }

    fn forwards(source: &str) -> Vec<String> {
        (facts(source).forwarders.into_iter())
            .map(|found| {
                let method = format!("{}.{}", found.class_name, found.method);
                match found.direction {
                    ForwarderDirection::MethodToFunction => {
                        format!("{method}>{}:{}", found.function, found.line)
                    }
                    ForwarderDirection::FunctionToMethod => {
                        format!("{}>{method}:{}", found.function, found.line)
                    }
                }
            })
            .collect()
    }

    fn notebook(cells: &[&str]) -> String {
        let cells: Vec<String> = cells
            .iter()
            .map(|source| {
                format!(
                    r#"{{"cell_type":"code","execution_count":null,"metadata":{{}},"outputs":[],"source":{source:?}}}"#
                )
            })
            .collect();
        format!(
            r#"{{"cells":[{}],"metadata":{{}},"nbformat":4,"nbformat_minor":4}}"#,
            cells.join(",")
        )
    }

    #[test]
    fn imports_keep_their_spelling() {
        let source = "from __future__ import annotations\nimport a.b, c as d\nfrom a . b import (\n    e as f,\n    g,\n)\nfrom . import h\nfrom .. x import i\nfrom ... import j\nfrom k import *\n";
        let found: Vec<_> = facts(source)
            .imports
            .into_iter()
            .map(|import| {
                assert_eq!(import.is_from, import.name.is_some());
                assert_eq!(import.scope, ImportScope::TopLevel);
                (
                    import.level,
                    import.module.unwrap_or_default(),
                    import.name.unwrap_or_default(),
                    import.bound,
                    import.line,
                )
            })
            .collect();
        let expected = [
            (0, "a.b", "", "a.b", 2),
            (0, "c", "", "d", 2),
            (0, "a.b", "e", "f", 3),
            (0, "a.b", "g", "g", 3),
            (1, "", "h", "h", 7),
            (2, "x", "i", "i", 8),
            (3, "", "j", "j", 9),
        ]
        .map(|(level, module, name, bound, line)| {
            (
                level,
                module.to_owned(),
                name.to_owned(),
                bound.to_owned(),
                line,
            )
        });
        assert_eq!(found, expected);
    }

    #[test]
    fn type_checking_branches_follow_their_runtime_value() {
        use ImportScope::{Deferred, TopLevel, TypeChecking};
        for (source, expected) in [
            ("if TYPE_CHECKING:\n    import b\n", TypeChecking),
            ("if typing.TYPE_CHECKING:\n    import b\n", TypeChecking),
            ("if (TYPE_CHECKING):\n    import b\n", TypeChecking),
            ("if TYPE_CHECKING and flag:\n    import b\n", TypeChecking),
            ("if TYPE_CHECKING == True:\n    import b\n", TypeChecking),
            (
                "if TYPE_CHECKING is not False:\n    import b\n",
                TypeChecking,
            ),
            (
                "if x:\n    pass\nelif TYPE_CHECKING:\n    import b\n",
                TypeChecking,
            ),
            (
                "if not TYPE_CHECKING:\n    pass\nelse:\n    import b\n",
                TypeChecking,
            ),
            (
                "if not TYPE_CHECKING:\n    pass\nelif x:\n    import b\n",
                TypeChecking,
            ),
            (
                "if TYPE_CHECKING:\n    def f():\n        import b\n",
                TypeChecking,
            ),
            (
                "def f():\n    if TYPE_CHECKING:\n        import b\n",
                TypeChecking,
            ),
            ("if not TYPE_CHECKING:\n    import b\n", TopLevel),
            (
                "if TYPE_CHECKING:\n    pass\nelse:\n    import b\n",
                TopLevel,
            ),
            ("if TYPE_CHECKING or flag:\n    import b\n", TopLevel),
            ("if TYPE_CHECKING is False:\n    import b\n", TopLevel),
            ("if not TYPE_CHECKING and flag:\n    import b\n", TopLevel),
            ("if TYPE_CHECKING == flag:\n    import b\n", TopLevel),
            ("if False:\n    import b\n", TopLevel),
            ("class A:\n    import b\n", TopLevel),
            (
                "try:\n    import b\nexcept ImportError:\n    pass\n",
                TopLevel,
            ),
            ("def f():\n    import b\n", Deferred),
            ("async def f():\n    import b\n", Deferred),
            (
                "class A:\n    def f(self):\n        if x:\n            import b\n",
                Deferred,
            ),
        ] {
            let scopes: Vec<_> = (facts(source).imports.iter())
                .map(|import| import.scope)
                .collect();
            assert_eq!(scopes, [expected], "{source}");
        }
    }

    #[test]
    fn statements_leave_out_docstrings_and_comments() {
        let found = facts(
            "\"\"\"\n\n  Summary.  \nMore.\n\"\"\"\n# note\ndef f():\n    'doc'\n    if x:\n        'text'\n    return 1; pass\n",
        );
        assert_eq!((found.loc, found.statements), (11, 5));
        assert_eq!(found.doc.as_deref(), Some("Summary."));
        assert_eq!(found.definitions[0].body_statements, Some(4));
        assert_eq!(facts("").loc, 0);
        assert_eq!(facts("x = 1\n'late'\n").doc, None);
        assert_eq!(facts("'a' 'b'\n").doc, None);
    }

    #[test]
    fn a_long_summary_is_cut_at_a_character() {
        let doc = |length: usize| facts(&format!("'{}'\n", "é".repeat(length))).doc.unwrap();
        assert_eq!(doc(88), "é".repeat(88));
        assert_eq!(doc(89), format!("{}...", "é".repeat(88)));
    }

    #[test]
    fn exports_need_one_literal_list() {
        let literal = facts("__all__ = ['a', \"_b\"]\n");
        assert_eq!(
            literal.static_all,
            Some(vec!["a".to_owned(), "_b".to_owned()])
        );
        assert!(literal.has_dunder_all && literal.exports("_b") && !literal.exports("c"));
        for source in [
            "__all__ = ['a'] + b\n",
            "__all__ = ['a']\n__all__ += ['b']\n",
            "__all__ = ['a', b]\n",
            "__all__ = other = ['a']\n",
        ] {
            let dynamic = facts(source);
            assert!(dynamic.has_dunder_all && !dynamic.exports("a"), "{source}");
        }
        let nested = facts("if x:\n    __all__ = ['a']\n");
        assert_eq!((nested.has_dunder_all, nested.static_all), (false, None));
        let absent = facts("a = 1\n");
        assert!(absent.exports("a") && !absent.exports("_a"));
        assert_eq!(facts("__all__ = ()\n").static_all, Some(Vec::new()));
    }

    #[test]
    fn code_that_looks_names_up_is_dynamic() {
        for source in [
            "eval(x)\n",
            "run = exec\n",
            "locals()\n",
            "globals()['a'] = 1\n",
            "vars(x)\n",
            "getattr(x, 'a')\n",
            "setattr(x, 'a', 1)\n",
            "delattr(x, 'a')\n",
            "hasattr(x, 'a')\n",
            "from a import *\n",
            "x = = 1\n",
            "%time f()\n",
        ] {
            assert_eq!(facts(source).bindings, Bindings::Dynamic, "{source}");
        }
        for source in ["", "x = 'eval'\n", "evaluate(a * b)\n"] {
            assert_eq!(facts(source).bindings, Bindings::Static, "{source}");
        }
    }

    #[test]
    fn a_syntax_error_keeps_the_facts_around_it() {
        let found = facts("import a\n\ndef f(x):\n    return x\n\ny = (\n");
        assert_eq!(found.bindings, Bindings::Dynamic);
        assert_eq!(found.imports.len(), 1);
        assert_eq!(found.function_names, ["f"]);
    }

    #[test]
    fn a_facade_holds_only_imports_and_aliases() {
        for (source, facade, compat) in [
            ("from a import b\n__all__ = ['b']\n", true, Some(vec![1])),
            (
                "'doc'\nfrom __future__ import annotations\n# c\nimport a\nx = a\n",
                true,
                Some(vec![4]),
            ),
            ("from __future__ import annotations\n", false, None),
            ("__all__ = []\n", false, None),
            ("import warnings\n", true, None),
            (
                "import warnings\nfrom a import b\nwarnings.warn('old')\n",
                false,
                Some(vec![2]),
            ),
            (
                "from warnings import warn\nfrom a import b\nwarn('old')\n",
                false,
                Some(vec![2]),
            ),
            ("import warnings as w\n", true, Some(vec![1])),
            ("import a\npass\n", false, Some(vec![1])),
            ("import a\nb = a.c\n", false, Some(vec![1])),
            ("import a\n__version__ = a\n", false, None),
            ("import a\nb: int = a\n", false, None),
            ("import a\nb = a()\n", false, None),
            ("import a\nif x:\n    pass\n", false, None),
            ("import a\ndef f(): ...\n", false, None),
            ("import a\ntype X = int\n", false, None),
        ] {
            let found = facts(source);
            assert_eq!(found.is_facade, facade, "{source}");
            assert_eq!(found.compat_reexport_import_lines, compat, "{source}");
        }
    }

    #[test]
    fn a_dotted_alias_is_no_constant_and_no_private_name() {
        let found = facts(
            "a = m.x\n_b = m.x\nC_1 = m.x\nd: T = m.x\ne = m.n.x\nf = m.x()\nG = m.x\nHi = m.Y\n",
        );
        let aliases: Vec<_> = (found.dotted_aliases.iter())
            .map(|alias| {
                (
                    alias.left.as_str(),
                    alias.module_binding.as_str(),
                    alias.attr.as_str(),
                    alias.line,
                )
            })
            .collect();
        assert_eq!(aliases, [("a", "m", "x", 1), ("Hi", "m", "Y", 8)]);
    }

    #[test]
    fn a_main_guard_compares_the_module_name() {
        assert!(facts("if __name__ == '__main__':\n    f()\n").has_main_guard);
        assert!(facts("if '__main__' == __name__:\n    f()\n").has_main_guard);
        assert!(!facts("if __name__ == 'main':\n    f()\n").has_main_guard);
        assert!(!facts("def g():\n    if __name__ == '__main__':\n        f()\n").has_main_guard);
    }

    #[test]
    fn mentions_count_every_identifier() {
        let found = facts("from a import b\nb(b, key=c.d)\ndef f():\n    e = b\n");
        assert_eq!(found.mentions["b"], 4);
        assert_eq!(
            found.import_mentions,
            BTreeMap::from([("a".to_owned(), 1), ("b".to_owned(), 1)])
        );
        assert_eq!(found.top_level_mentions, set(&["b", "c", "d", "key"]));
        assert_eq!(found.definitions[0].references, set(&["b", "e"]));
    }

    #[test]
    fn strings_name_symbols_and_modules() {
        let found = facts(
            "x = ['name', '.rel', 'pkg.mod', 'pkg.app:make.it', 'one:two', 'some prose here', 'a-b']\ndef f():\n    \"\"\"Doc.\n\n    >>> total(rows) + frame.Width\n    \"\"\"\ny = f'{z}_tail'\n",
        );
        assert_eq!(
            found.quoted,
            set(&[
                "name", "rel", "mod", "app", "make", "one", "two", "total", "Width", "_tail"
            ])
            .into_iter()
            .chain(["it".to_owned()])
            .collect()
        );
        assert_eq!(found.quoted_modules, set(&["one", "pkg.app", "pkg.mod"]));
    }

    #[test]
    fn a_call_knows_its_statement() {
        let calls: Vec<_> =
            facts("@deco(1)\ndef f():\n    x = [\n        a.g(),\n        h[0](),\n    ]\n")
                .calls
                .into_iter()
                .map(|call| (call.name, call.line, call.statement_line))
                .collect();
        assert_eq!(calls, [("deco".to_owned(), 1, 1), ("g".to_owned(), 4, 3)]);
    }

    #[test]
    fn definitions_describe_their_signature() {
        let found = facts(
            "@app.get('/x')\ndef f(a, /, b: int, *, c=1, d: int = 2):\n    return a\n\nclass C: ...\n\ndef g(*args): ...\ndef h(**kw): ...\ndef i(): yield 1\ndef j():\n    yield from x\n@overload\ndef k(): ...\n@cache\ndef l(): ...\n",
        );
        let names = |at: usize| found.definitions[at].parameters.clone();
        assert_eq!(
            names(0),
            Some(["a", "b", "c", "d"].map(str::to_owned).to_vec())
        );
        assert_eq!([names(1), names(2), names(3)], [None, None, None]);
        let rows: Vec<_> = (found.definitions.iter())
            .map(|item| {
                (
                    item.line,
                    item.decorated,
                    item.route_or_overload_decorated,
                    item.body_statements,
                )
            })
            .collect();
        assert_eq!(
            rows,
            [
                (2, true, true, Some(1)),
                (5, false, false, None),
                (7, false, false, Some(1)),
                (8, false, false, Some(1)),
                (9, false, false, None),
                (10, false, false, None),
                (13, true, true, Some(1)),
                (15, true, false, Some(1)),
            ]
        );
    }

    #[test]
    fn a_thin_wrapper_changes_its_arguments() {
        for (source, callee) in [
            (
                "def f(a):\n    'doc'\n    # note\n    return m.g(a, 1)\n",
                Some("m.g"),
            ),
            ("def f(a, b):\n    g(b, a)\n", Some("g")),
            ("def f(a):\n    return g(x=a)\n", Some("g")),
            ("def f(a, b):\n    return g(a, b)\n", None),
            ("def f(a, b):\n    return g(a, b=b)\n", None),
            ("def f(a):\n    return f(a, 1)\n", None),
            ("def f(a):\n    return m.f(a, 1)\n", None),
            ("def f(a):\n    return g()\n", None),
            ("def f(a):\n    return g(x for x in a)\n", None),
            ("def f(a):\n    x = 1\n    return g(a, x)\n", None),
            ("def f():\n    return g(1)\n", None),
            ("def f(*a):\n    return g(1)\n", None),
            ("def f(**a):\n    return g(1)\n", None),
            ("@d\ndef f(a):\n    return g(a, 1)\n", None),
        ] {
            assert_eq!(
                definition(source).thin_wrapper_callee.as_deref(),
                callee,
                "{source}"
            );
        }
    }

    #[test]
    fn attributes_count_where_they_are_read() {
        let found = facts(
            "class A(m.Base[T], metaclass=M):\n    def f(self):\n        self.a, x.b = self.c, y.d\n        self.e += 1\n        self.g.h = 1\nclass B: pass\n",
        );
        assert_eq!(found.external_attr_reads, set(&["Base", "d"]));
        assert_eq!(
            found.class_self_reads,
            BTreeMap::from([
                ("A".to_owned(), set(&["c", "g"])),
                ("B".to_owned(), set(&[]))
            ])
        );
        assert_eq!(
            found.class_bases,
            [
                ("A".to_owned(), vec!["Base".to_owned()]),
                ("B".to_owned(), Vec::new())
            ]
        );
    }

    #[test]
    fn an_init_parameter_that_nothing_reads_is_a_candidate() {
        const REST: &str = "    def run(self):\n        return self.b\n";
        const INIT: &str = "    def __init__(self, a, b, _c=0):\n        self.a = a\n        self.b = b\n        self._c = _c\n";
        let class = |head: &str, rest: &str| unread(&format!("{head}\n{INIT}{rest}"));
        assert_eq!(class("class A:", REST), ["A.a=a:3"]);
        assert_eq!(class("class A(Base):", REST), ["A.a=a:3"]);
        for head in [
            "class A(BaseModel):",
            "class A(abc.ABC):",
            "class A(Generic[T]):",
            "class A(Exception):",
        ] {
            assert!(class(head, REST).is_empty(), "{head}");
        }
        assert!(unread(&format!("@dataclass\nclass A:\n{INIT}{REST}")).is_empty());
        for rest in [
            "",
            "    def __repr__(self):\n        return ''\n",
            "    def run(self):\n        return self.a, self.b\n",
            "    def run(self):\n        return vars(self), self.b\n",
            "    def run(self):\n        return self.__dict__, self.b\n",
            "    def run(self):\n        return self.__slots__, self.b\n",
            "    def run(self):\n        return self.b\n    def get_params(self): ...\n",
            "    def run(self):\n        return self.b\n    @x\n    def __getattr__(self, n): ...\n",
        ] {
            assert!(class("class A:", rest).is_empty(), "{rest}");
        }
        let used = "class A:\n    def __init__(self, a):\n        self.a = a\n        log(a)\n    def run(self): ...\n";
        assert!(unread(used).is_empty());
        let label = used.replace("log(a)", "log(a=1, b=x.a)");
        assert_eq!(unread(&label), ["A.a=a:3"]);
        assert!(
            unread(
                &used
                    .replace("log(a)", "pass")
                    .replace("self, a", "self, a, *r")
            )
            .is_empty()
        );
    }

    #[test]
    fn a_method_can_forward_to_a_function() {
        let method = |code: &str| forwards(&format!("def g(*a, **k): ...\n\nclass A:\n{code}"));
        for code in [
            "    def m(self, x):\n        'doc'\n        return g(x, self.y, 1, -2, 'a', k=None)\n",
            "    def m(self, *x, **y):\n        g(*x, **y)\n",
        ] {
            assert_eq!(method(code), ["A.m>g:4"], "{code}");
        }
        for code in [
            "    def _m(self, x):\n        return g(x)\n",
            "    async def m(self, x):\n        return g(x)\n",
            "    @d\n    def m(self, x):\n        return g(x)\n",
            "    def m():\n        return g()\n",
            "    def m(self, g):\n        return g(self.x)\n",
            "    def m(self, x):\n        return h(x)\n",
            "    def m(self, x):\n        return o.g(x)\n",
            "    def m(self, x):\n        return g(x + 1)\n",
            "    def m(self, x):\n        return g(other)\n",
            "    def m(self, x):\n        return g(f'{x}')\n",
            "    def m(self, x):\n        return g(self)[0]\n",
        ] {
            assert!(method(code).is_empty(), "{code}");
        }
    }

    #[test]
    fn a_function_can_forward_to_a_method() {
        let function = |code: &str| forwards(&format!("{code}class A:\n    def m(self): ...\n"));
        for code in [
            "def f(x, y=1):\n    return A(x).m(y, k=2)\n",
            "def f(x):\n    a = A(x)\n    return a.m()\n",
        ] {
            assert_eq!(function(code), ["f>A.m:1"], "{code}");
        }
        for code in [
            "def _f(x):\n    return A(x).m()\n",
            "async def f(x):\n    return A(x).m()\n",
            "@d\ndef f(x):\n    return A(x).m()\n",
            "def f(x):\n    return A(x)._m()\n",
            "def f(x):\n    return B(x).m()\n",
            "def f(x):\n    return A(x + 1).m()\n",
            "def f(x):\n    a: A = A(x)\n    return a.m()\n",
            "def f(x):\n    x = A(1)\n    return x.m()\n",
            "def f(x):\n    a = A(x)\n    return b.m()\n",
            "def f(x):\n    a = A(x)\n    a.n()\n    return a.m()\n",
            "def f(x):\n    return A.m(x)\n",
        ] {
            assert!(function(code).is_empty(), "{code}");
        }
    }

    #[test]
    fn a_notebook_has_the_facts_of_its_cells() {
        let found = extract_notebook_module_facts(&notebook(&[
            "%matplotlib inline\nimport a",
            "%%bash\nimport no",
            "def f(x):\n    files = !ls é\n    return a.g(x)",
            "%time f(1)\nf?\nh = f",
        ]))
        .unwrap();
        assert_eq!(found.bindings, Bindings::Static);
        assert_eq!(found.imports.len(), 1);
        assert_eq!((found.imports[0].line, found.loc), (2, 8));
        assert_eq!((found.definitions[0].line, found.calls[0].line), (3, 5));
        assert_eq!(found.quoted, set(&["f"]));
        assert_eq!(found.mentions["f"], 2);
        assert_eq!(found.statements, 8);
        assert!(!found.mentions.contains_key("no"));
    }

    #[test]
    fn commands_do_not_shift_the_code_after_them() {
        let commands = extract_notebook_module_facts(&notebook(&[
            "if x:\n    !ls \\\n      é\n    f(1)\n?g\nx = %pwd\ny.z?\nh(2)\n",
        ]))
        .unwrap();
        let calls: Vec<_> = (commands.calls.iter())
            .map(|call| (call.name.as_str(), call.line))
            .collect();
        assert_eq!(calls, [("f", 4), ("h", 8)]);
        assert_eq!(commands.top_level_mentions, set(&["f", "h", "x"]));
    }

    #[test]
    fn a_broken_cell_makes_a_notebook_dynamic() {
        for cells in [&["x = (1,", "2)"][..], &["%time f()", "x = = 1"]] {
            let found = extract_notebook_module_facts(&notebook(cells)).unwrap();
            assert_eq!(found.bindings, Bindings::Dynamic, "{cells:?}");
        }
        assert!(extract_notebook_module_facts("x = 1").is_err());
    }

    #[cfg(feature = "semantics")]
    mod query {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        use ruff_db::files::system_path_to_file;
        use ruff_db::system::{SystemPath, TestSystem};
        use xpd_db::{Environment, OverlaySystem};

        use super::*;
        use crate::ProjectDatabase;

        fn project(files: &[(&str, &str)]) -> ProjectDatabase {
            let system = TestSystem::default();
            system
                .memory_file_system()
                .write_files_all(files.iter().copied())
                .unwrap();
            ProjectDatabase::new(
                OverlaySystem::new(Arc::new(system)),
                SystemPath::new("/app"),
                Environment::default(),
            )
            .unwrap()
        }

        fn read(db: &ProjectDatabase, path: &str) -> PythonModuleFacts {
            module_facts(db, system_path_to_file(db, path).unwrap()).clone()
        }

        static RUNS: AtomicUsize = AtomicUsize::new(0);

        #[salsa::tracked(returns(copy))]
        fn import_count(db: &dyn Db, file: File) -> usize {
            RUNS.fetch_add(1, Ordering::Relaxed);
            module_facts(db, file).imports.len()
        }

        #[test]
        fn an_edit_that_changes_no_fact_stops_at_the_facts() {
            const SOURCE: &str = "import a  # one\n\ndef f(x):\n    return a.g(x)\n";
            let path = SystemPath::new("/app/m.py");
            let mut db = project(&[("/app/m.py", SOURCE)]);
            let before = read(&db, "/app/m.py");
            assert_eq!(before, extract_module_facts(SOURCE));
            let count =
                |db: &ProjectDatabase| import_count(db, system_path_to_file(db, path).unwrap());
            assert_eq!((count(&db), RUNS.load(Ordering::Relaxed)), (1, 1));

            for same in [
                SOURCE.replace("# one", "# other words"),
                SOURCE.replace("a.g(x)", "a.g( x )"),
            ] {
                db.set_text(path, Some(&same)).unwrap();
                assert_eq!(read(&db, "/app/m.py"), before);
                assert_eq!((count(&db), RUNS.load(Ordering::Relaxed)), (1, 1));
            }

            db.set_text(path, Some(&SOURCE.replace("import a", "import a, b")))
                .unwrap();
            assert_ne!(read(&db, "/app/m.py"), before);
            assert_eq!((count(&db), RUNS.load(Ordering::Relaxed)), (2, 2));

            db.set_text(path, Some(&SOURCE.replace("def f", "def g")))
                .unwrap();
            assert_eq!(read(&db, "/app/m.py").function_names, ["g"]);
        }

        #[test]
        fn a_notebook_file_is_read_as_a_notebook() {
            let json = notebook(&["%time f()\nimport a", "def f(): ..."]);
            let path = SystemPath::new("/app/n.ipynb");
            let mut db = project(&[("/app/n.ipynb", &json)]);
            let found = read(&db, "/app/n.ipynb");
            assert_eq!(found, extract_notebook_module_facts(&json).unwrap());
            assert_eq!(found.function_names, ["f"]);
            db.set_text(path, Some(&notebook(&["import b, c"])))
                .unwrap();
            assert_eq!(read(&db, "/app/n.ipynb").imports.len(), 2);
            db.set_text(path, Some("no JSON")).unwrap();
            assert_eq!(read(&db, "/app/n.ipynb").bindings, Bindings::Dynamic);
        }
    }
}
