//! The edits that fix `untangle` findings.
//!
//! Each function takes the parsed file and what the finding says, and returns the edits of that
//! file. `None` means that no edit is known to keep the behavior of the code. Which file to edit,
//! and whether another file reads a name that an edit takes away, is for the caller to decide.

use std::collections::{BTreeMap, BTreeSet};
use std::iter::successors;
use std::path::Path;

use xpd_fix::build::Rename;
use xpd_python::authoring::{import_block_end, references_to};
use xpd_python::module_facts::extract_module_facts;
use xpd_python::query::{
    is_bound, is_docstring, is_label, is_parameter_name, python_string_literal,
};
use xpd_python::{PyNode, SynField, SynKind, SyntaxView};

use super::default_args::is_plain_literal;
use super::inline_expressions::inline_expression_edit;
use super::inline_helpers::inline_copy_edit;
use super::{INIT, TextEdit, module_name, nodes_on_line, owns_lines, text_edit};

fn is_import(node: PyNode<'_>) -> bool {
    matches!(
        node.kind(),
        SynKind::ImportStatement | SynKind::ImportFromStatement
    )
}

fn binds(name: PyNode<'_>) -> bool {
    is_bound(name) || is_parameter_name(name)
}

/// Whether `name` is part of an import but not the name that the import binds.
fn is_import_source(name: PyNode<'_>) -> bool {
    !is_bound(name) && name.ancestors().any(is_import)
}

/// Whether the file has a syntax error or looks names up by their text.
fn is_dynamic(root: PyNode<'_>) -> bool {
    root.error_count() > 0
        || root.dfs().any(|node| {
            node.kind() == SynKind::Identifier
                && matches!(node.text(), "eval" | "exec" | "locals" | "globals" | "vars")
        })
}

/// Whether the file resolves names in ways that a rewrite cannot follow: it [`is_dynamic`], it
/// imports `*`, or it reads attributes by their text.
fn is_reflective(root: PyNode<'_>) -> bool {
    is_dynamic(root)
        || root.dfs().any(|node| match node.kind() {
            SynKind::WildcardImport => true,
            SynKind::Identifier => {
                matches!(node.text(), "getattr" | "setattr" | "delattr" | "hasattr")
            }
            _ => false,
        })
}

/// The function, lambda, class or module whose names `node` reads or binds. A default, a
/// decorator and an annotation belong to the code around their function.
fn scope_of(node: PyNode<'_>) -> PyNode<'_> {
    let mut inner = node;
    for around in node.ancestors() {
        let in_body = inner.is_field(SynField::Body);
        let in_parameters = inner.is_field(SynField::Parameters);
        let owns = match around.kind() {
            SynKind::FunctionDefinition => in_body || in_parameters && is_parameter_name(node),
            SynKind::Lambda => in_body || in_parameters && is_bound(node),
            SynKind::ClassDefinition => in_body,
            _ => false,
        };
        if owns {
            return around;
        }
        inner = around;
    }
    node.root()
}

/// The scopes around `node`, from the inside out. The module comes last.
fn scopes_of(node: PyNode<'_>) -> impl Iterator<Item = PyNode<'_>> {
    successors(Some(scope_of(node)), |scope| {
        (scope.kind() != SynKind::Module).then(|| scope_of(*scope))
    })
}

fn is_function(scope: PyNode<'_>) -> bool {
    matches!(scope.kind(), SynKind::FunctionDefinition | SynKind::Lambda)
}

/// Whether `node` stands in the annotation of a parameter, a return value or a variable.
fn in_annotation(node: PyNode<'_>) -> bool {
    node.ancestors().any(|around| {
        around.kind() == SynKind::Type
            && (around.is_field(SynField::Type) || around.is_field(SynField::ReturnType))
    })
}

fn has_future_annotations(root: PyNode<'_>) -> bool {
    root.children().any(|statement| {
        statement.kind() == SynKind::FutureImportStatement
            && (statement.field_children(SynField::Name)).any(|name| name.text() == "annotations")
    })
}

/// The edit that cuts the absolute module of the `from ... import` statement on `line` back to
/// `facade`, which exports every name the statement imports. `facade` is a module name below the
/// import root, so the written prefix before it stays.
pub fn fix_facade_import(root: PyNode<'_>, line: usize, facade: &str) -> Option<Vec<TextEdit>> {
    let statement =
        nodes_on_line(root, line).find(|node| node.kind() == SynKind::ImportFromStatement)?;
    let module = (statement.field(SynField::ModuleName))
        .filter(|module| module.kind() == SynKind::DottedName)?;
    let segments: Vec<&str> = module.text().split('.').collect();
    let wanted: Vec<&str> = facade.split('.').collect();
    let start = segments
        .windows(wanted.len())
        .take(segments.len().checked_sub(wanted.len())?)
        .rposition(|found| found == wanted)?;
    Some(vec![(
        module.range(),
        segments[..start + wanted.len()].join("."),
    )])
}

/// The edit that deletes the definition or the assignment at the top of the module that `line` is
/// in, with the blank lines after it.
pub fn fix_unreferenced_def(root: PyNode<'_>, line: usize) -> Option<Vec<TextEdit>> {
    let statement = root.children().find(|child| {
        matches!(
            child.kind(),
            SynKind::FunctionDefinition
                | SynKind::ClassDefinition
                | SynKind::DecoratedDefinition
                | SynKind::ExpressionStatement
        ) && (child.line()..=child.end_line()).contains(&line)
    })?;
    let range = statement.range();
    let rest = &root.source()[range.end..];
    let blank = rest.len() - rest.trim_start_matches('\n').len();
    Some(vec![(range.start..range.end + blank, String::new())])
}

/// Whether `after` is `before` without the definition on `line`. No caller graph can make a removed
/// definition eligible again. The names that stay are compared in order, because another
/// definition may move to the old line.
pub fn verify_definition_removal(before: &str, after: &str, line: usize) -> bool {
    let mut expected = extract_module_facts(before).definitions;
    let Some(index) = expected
        .iter()
        .position(|definition| definition.line == line)
    else {
        return false;
    };
    expected.remove(index);
    let remaining = extract_module_facts(after).definitions;
    (expected.iter().map(|definition| &definition.name))
        .eq(remaining.iter().map(|definition| &definition.name))
}

/// The names that an import binds: `pkg` for `import pkg.b`, and `c` for `import pkg.b as c`.
fn bound_names(import: PyNode<'_>) -> BTreeSet<&str> {
    import
        .field_children(SynField::Name)
        .filter_map(|item| match item.kind() {
            SynKind::AliasedImport => item.field(SynField::Alias),
            _ => item.child(0),
        })
        .map(PyNode::text)
        .collect()
}

/// Whether the annotation `text` reads one of `names`.
fn annotation_reads(text: &str, names: &BTreeSet<&str>) -> bool {
    let view = SyntaxView::parse(text);
    let root = view.root(text);
    view.error_count() == 0
        && names
            .iter()
            .any(|name| references_to(root, name).next().is_some())
}

/// Whether the string `node` is a value of `Literal[...]`, which names no type.
fn is_literal_type(node: PyNode<'_>) -> bool {
    node.ancestors().any(|around| {
        matches!(around.kind(), SynKind::GenericType | SynKind::Subscript)
            && (around.child(0))
                .is_some_and(|head| head.text().rsplit('.').next() == Some("Literal"))
    })
}

fn in_dunder_all(node: PyNode<'_>) -> bool {
    node.ancestors()
        .find(|around| around.kind() == SynKind::ExpressionStatement)
        .is_some_and(|statement| {
            statement
                .dfs()
                .any(|part| part.kind() == SynKind::Identifier && part.text() == "__all__")
        })
}

/// Whether annotations read a name of `import`, and nothing else in the file does. An annotation
/// can be a string. A name in `__all__` is read by other modules.
fn only_annotations_use(import: PyNode<'_>) -> bool {
    let root = import.root();
    let names = bound_names(import);
    if names.is_empty() || is_dynamic(root) {
        return false;
    }
    let mut used = false;
    for node in root.dfs().filter(|node| !import.holds(*node)) {
        match node.kind() {
            SynKind::Identifier
                if names.contains(node.text()) && !is_label(node) && !is_import_source(node) =>
            {
                if !in_annotation(node) {
                    return false;
                }
                used = true;
            }
            SynKind::String => {
                let Some(text) = python_string_literal(node) else {
                    continue;
                };
                if in_annotation(node) {
                    used |= !is_literal_type(node) && annotation_reads(&text, &names);
                } else if names.contains(text.as_str()) && in_dunder_all(node) {
                    return false;
                }
            }
            _ => {}
        }
    }
    used
}

/// Where an import from `__future__` goes: after the comments, the docstring and the imports from
/// `__future__` at the start of the file.
fn future_import_offset(root: PyNode<'_>) -> usize {
    let source = root.source();
    let line_after = |node: PyNode<'_>| {
        let end = node.range().end;
        source[end..]
            .find('\n')
            .map_or(source.len(), |newline| end + newline + 1)
    };
    let mut offset = if source.starts_with('\u{feff}') { 3 } else { 0 };
    let mut only_comments = true;
    for child in root.children() {
        match child.kind() {
            SynKind::Comment => {
                if only_comments {
                    offset = line_after(child);
                }
            }
            SynKind::ExpressionStatement if only_comments && is_docstring(child) => {
                only_comments = false;
                offset = line_after(child);
            }
            SynKind::FutureImportStatement => {
                only_comments = false;
                offset = line_after(child);
            }
            _ => break,
        }
    }
    offset
}

/// The edits that put an import of the cycle under `if TYPE_CHECKING:`. `line` picks the import,
/// and `None` allows any at the top of the module.
///
/// The import must bind names that only annotations read, because a name that the running code
/// reads, as `pkg` in `pkg.LIMIT` after `import pkg.b`, would be gone.
pub fn fix_type_checking_import_cycle(
    root: PyNode<'_>,
    line: Option<usize>,
) -> Option<Vec<TextEdit>> {
    let import = root.children().find(|node| {
        is_import(*node)
            && line.is_none_or(|line| node.line() == line)
            && owns_lines(*node)
            && only_annotations_use(*node)
    })?;
    let mut header = String::new();
    if !has_future_annotations(root) {
        header.push_str("from __future__ import annotations\n");
    }
    let typing = root.children().find(|node| {
        node.kind() == SynKind::ImportFromStatement && bound_names(*node).contains("TYPE_CHECKING")
    });
    match typing {
        None => header.push_str("from typing import TYPE_CHECKING\n"),
        Some(typing) if typing.range().start > import.range().start => return None,
        Some(_) => {}
    }
    let mut edits = Vec::new();
    if !header.is_empty() {
        let offset = future_import_offset(root);
        edits.push((offset..offset, header));
    }
    let mut block = "if TYPE_CHECKING:".to_owned();
    for line in import.text().lines() {
        block.push('\n');
        if !line.is_empty() {
            block.push_str("    ");
            block.push_str(line);
        }
    }
    edits.push((import.range(), block));
    Some(edits)
}

/// The names that the definitions, the plain assignments and the imports at the top of a module
/// give. An import counts by the text of its first item.
fn top_level_names(root: PyNode<'_>) -> BTreeSet<&str> {
    root.children()
        .filter_map(|statement| match statement.kind() {
            SynKind::DecoratedDefinition => {
                statement.field(SynField::Definition)?.field(SynField::Name)
            }
            SynKind::ExpressionStatement => statement
                .named_children()
                .next()
                .filter(|value| value.kind() == SynKind::Assignment)?
                .field(SynField::Left)
                .filter(|left| left.kind() == SynKind::Identifier),
            _ => statement.field(SynField::Name),
        })
        .map(PyNode::text)
        .collect()
}

/// Whether `name` stands as a word in a string that is no docstring, such as an entry of
/// `__all__` or an annotation.
fn is_quoted(root: PyNode<'_>, name: &str) -> bool {
    root.dfs()
        .filter(|node| node.kind() == SynKind::StringContent)
        .filter(|node| {
            node.text()
                .split(|c: char| !c.is_alphanumeric() && c != '_')
                .any(|word| word == name)
        })
        .any(|node| !node.ancestors().any(is_docstring))
}

/// The reads of `name`, which `import` binds at the top of its module. `None` when something else
/// in the module, outside the scope of one function, binds the name too.
fn reads_of_import<'t>(import: PyNode<'t>, name: &str) -> Option<Vec<PyNode<'t>>> {
    let rename = Rename::everywhere(import, name);
    let (bindings, reads): (Vec<_>, Vec<_>) = (rename.references().iter().copied())
        .filter(|node| !import.holds(*node) && !is_import_source(*node))
        .partition(|node| binds(*node));
    let mut shadows = Vec::new();
    for binding in bindings {
        let scope = scope_of(binding);
        let is_shared = (binding.ancestors())
            .take_while(|around| *around != scope)
            .any(|around| {
                matches!(
                    around.kind(),
                    SynKind::GlobalStatement | SynKind::NonlocalStatement | SynKind::ForInClause
                )
            });
        if is_shared || !is_function(scope) {
            return None;
        }
        shadows.push(scope);
    }
    let reads = (reads.into_iter())
        .filter(|read| !scopes_of(*read).any(|scope| shadows.contains(&scope)))
        .collect();
    Some(reads)
}

/// Whether Python evaluates `node` while it imports the module.
fn runs_on_import(node: PyNode<'_>, lazy_annotations: bool) -> bool {
    !(scopes_of(node).any(is_function) || lazy_annotations && in_annotation(node))
}

/// The edits that move the module `helper_root` into `caller_root`, its only importer, in place of
/// `import_stmt`. The caller of this function deletes the file of the helper.
///
/// An alias of the import is replaced by the name of the definition, so that no `alias = run` is
/// left. `None` when that could change what a name means: the definition is not in the helper, the
/// caller uses its name already, binds the alias again, spells it in a string or looks names
/// up by their text. The code of the helper goes to the end of the caller, so the
/// caller may not read an imported name before that, while it is imported itself.
pub fn inline_single_use_module_edits(
    caller_root: PyNode<'_>,
    helper_root: PyNode<'_>,
    import_stmt: PyNode<'_>,
) -> Option<Vec<TextEdit>> {
    let has = |root: PyNode<'_>, kind: SynKind| root.dfs().any(|node| node.kind() == kind);
    if import_stmt.kind() != SynKind::ImportFromStatement
        || import_stmt.parent() != Some(caller_root)
        || has(caller_root, SynKind::WildcardImport)
        || has(helper_root, SynKind::WildcardImport)
        || has(helper_root, SynKind::FutureImportStatement)
    {
        return None;
    }
    let helper_names = top_level_names(helper_root);
    if helper_names.is_empty() || !helper_names.is_disjoint(&top_level_names(caller_root)) {
        return None;
    }
    let lazy_annotations = has_future_annotations(caller_root);
    let mut edits = Vec::new();
    for item in import_stmt.field_children(SynField::Name) {
        let original = item.field(SynField::Name).unwrap_or(item).text();
        let bound = item.field(SynField::Alias).map_or(original, PyNode::text);
        if bound == original {
            let early = references_to(caller_root, bound)
                .filter(|node| {
                    !import_stmt.holds(*node) && !binds(*node) && !is_import_source(*node)
                })
                .any(|node| runs_on_import(node, lazy_annotations));
            if early {
                return None;
            }
            continue;
        }
        let is_free = references_to(caller_root, original).all(|node| import_stmt.holds(node));
        if !helper_names.contains(original)
            || !is_free
            || is_reflective(caller_root)
            || is_quoted(caller_root, bound)
        {
            return None;
        }
        let reads = reads_of_import(import_stmt, bound)?;
        if reads.is_empty()
            || reads
                .iter()
                .any(|node| runs_on_import(*node, lazy_annotations))
        {
            return None;
        }
        edits.extend(
            reads
                .into_iter()
                .map(|node| (node.range(), original.to_owned())),
        );
    }
    let source = caller_root.source();
    let mut import = import_stmt.range();
    import.end += usize::from(source[import.end..].starts_with('\n'));
    edits.push((import, String::new()));
    edits.push((
        source.len()..source.len(),
        format!("\n{}\n", helper_root.source().trim()),
    ));
    edits.sort_by_key(|(range, _)| (range.start, range.end));
    Some(edits)
}

/// One argument of the wrapped call: a wrapper parameter or a plain literal.
enum WrapperArgSlot<'t> {
    ParamPositional(&'t str),
    ParamKeyword { kw: &'t str, param: &'t str },
    LiteralText(&'t str),
}

/// A single-use wrapper whose sole call can be redirected to its target without changing
/// evaluation order or name resolution.
struct ProvenWrapper<'t> {
    function: PyNode<'t>,
    params: Vec<&'t str>,
    callee: &'t str,
    slots: Vec<WrapperArgSlot<'t>>,
    returns_value: bool,
}

/// Whether the module binds `name` once, in a statement at its top.
fn is_stable_target(root: PyNode<'_>, name: &str) -> bool {
    let mut bindings = root
        .dfs()
        .filter(|node| node.kind() == SynKind::Identifier && node.text() == name && binds(*node));
    let (Some(binding), None) = (bindings.next(), bindings.next()) else {
        return false;
    };
    !is_parameter_name(binding)
        && binding
            .ancestors()
            .take_while(|around| around.kind() != SynKind::Block)
            .any(|around| {
                (around.parent()).is_some_and(|parent| parent.kind() == SynKind::Module)
                    && matches!(
                        around.kind(),
                        SynKind::ExpressionStatement
                            | SynKind::FunctionDefinition
                            | SynKind::ClassDefinition
                            | SynKind::DecoratedDefinition
                            | SynKind::ImportStatement
                            | SynKind::ImportFromStatement
                    )
            })
}

/// Reads `def wrapper(a, b): return target(b=b, a=a, flag=True)` as a [`ProvenWrapper`].
///
/// The target must be a plain name bound once in the module at top level, so no local, class or
/// comprehension scope can shadow it at the caller and no call can rebind it. Every parameter is
/// passed once and the remaining arguments are literals.
fn parse_proven_wrapper<'t>(
    root: PyNode<'t>,
    def_line: usize,
    wrapper_name: &str,
) -> Option<ProvenWrapper<'t>> {
    let function = root.children().find(|child| {
        child.kind() == SynKind::FunctionDefinition
            && child.line() == def_line
            && (child.field(SynField::Name)).is_some_and(|name| name.text() == wrapper_name)
    })?;
    if (function.children()).any(|child| child.kind() == SynKind::TokenAsync)
        || (function.dfs()).any(|node| matches!(node.kind(), SynKind::Yield | SynKind::Await))
    {
        return None;
    }
    let params = wrapper_parameters(function)?;
    let mut executable = function
        .field(SynField::Body)?
        .named_children()
        .filter(|statement| statement.kind() != SynKind::Comment)
        .skip_while(|statement| is_docstring(*statement));
    let only = executable.next()?;
    if executable.next().is_some() {
        return None;
    }
    let returns_value = match only.kind() {
        SynKind::ReturnStatement => true,
        SynKind::ExpressionStatement => false,
        _ => return None,
    };
    let call = (only.named_children().next()).filter(|node| node.kind() == SynKind::Call)?;
    let callee = (call.field(SynField::Function))
        .filter(|callee| callee.kind() == SynKind::Identifier)?
        .text();
    if callee == wrapper_name || params.contains(&callee) || !is_stable_target(root, callee) {
        return None;
    }
    let arguments = (call.field(SynField::Arguments))
        .filter(|arguments| arguments.kind() == SynKind::ArgumentList)?;
    let is_param =
        |node: PyNode<'_>| node.kind() == SynKind::Identifier && params.contains(&node.text());
    let mut slots = Vec::new();
    let mut passed: Vec<&str> = Vec::new();
    for argument in arguments.named_children() {
        match argument.kind() {
            SynKind::Comment => {}
            SynKind::KeywordArgument => {
                let kw = argument.field(SynField::Name)?.text();
                let value = argument.field(SynField::Value)?;
                if is_param(value) {
                    let param = value.text();
                    passed.push(param);
                    slots.push(WrapperArgSlot::ParamKeyword { kw, param });
                } else if is_plain_literal(value) {
                    slots.push(WrapperArgSlot::LiteralText(argument.text()));
                } else {
                    return None;
                }
            }
            _ if is_param(argument) => {
                passed.push(argument.text());
                slots.push(WrapperArgSlot::ParamPositional(argument.text()));
            }
            _ if is_plain_literal(argument) => {
                slots.push(WrapperArgSlot::LiteralText(argument.text()));
            }
            _ => return None,
        }
    }
    let distinct: BTreeSet<&str> = passed.iter().copied().collect();
    (passed.len() == params.len() && distinct.len() == passed.len()).then_some(ProvenWrapper {
        function,
        params,
        callee,
        slots,
        returns_value,
    })
}

/// The parameters of a wrapper. `None` when it has none, or one with a default or a star.
fn wrapper_parameters(function: PyNode<'_>) -> Option<Vec<&str>> {
    let params: Vec<&str> = function
        .field(SynField::Parameters)?
        .named_children()
        .filter(|param| param.kind() != SynKind::Comment)
        .map(|param| {
            let name = match param.kind() {
                SynKind::Identifier => param,
                SynKind::TypedParameter => param
                    .named_children()
                    .next()
                    .filter(|first| first.kind() == SynKind::Identifier)?,
                _ => return None,
            };
            Some(name.text())
        })
        .collect::<Option<_>>()?;
    (!params.is_empty()).then_some(params)
}

/// Redirects the sole call of a proven wrapper to its target, keeping the wrapper definition.
///
/// Caller arguments must be names or literals: evaluating them cannot run code, so looking the
/// target up before them, as the redirected call does, is unobservable.
pub fn fix_single_use_wrapper(
    root: PyNode<'_>,
    def_line: usize,
    caller_line: usize,
    wrapper_name: &str,
) -> Option<Vec<TextEdit>> {
    let is_named_in_string = || {
        root.dfs()
            .filter_map(python_string_literal)
            .any(|text| text.rsplit(['.', ':']).next() == Some(wrapper_name))
    };
    if is_reflective(root) || is_named_in_string() {
        return None;
    }
    let wrapper = parse_proven_wrapper(root, def_line, wrapper_name)?;
    let definition = wrapper.function.field(SynField::Name)?;
    let mut uses = references_to(root, wrapper_name).filter(|node| *node != definition);
    let sole_use = uses.next()?;
    if uses.next().is_some() || binds(sole_use) {
        return None;
    }
    let call = (sole_use.parent())
        .filter(|call| call.kind() == SynKind::Call && sole_use.is_field(SynField::Function))?;
    let is_statement =
        (call.parent()).is_some_and(|parent| parent.kind() == SynKind::ExpressionStatement);
    if call.line() != caller_line || !wrapper.returns_value && !is_statement {
        return None;
    }
    let arguments = (call.field(SynField::Arguments))
        .filter(|arguments| arguments.kind() == SynKind::ArgumentList)?;
    let mut bound: BTreeMap<&str, &str> = BTreeMap::new();
    let mut positional = wrapper.params.iter();
    let mut seen_keyword = false;
    for argument in arguments.named_children() {
        if argument.kind() == SynKind::Comment {
            continue;
        }
        let (param, value) = if argument.kind() == SynKind::KeywordArgument {
            seen_keyword = true;
            let name = argument.field(SynField::Name)?.text();
            let param = wrapper.params.iter().find(|param| **param == name)?;
            (*param, argument.field(SynField::Value)?)
        } else if seen_keyword {
            return None;
        } else {
            (*positional.next()?, argument)
        };
        if value.kind() != SynKind::Identifier && !is_plain_literal(value)
            || bound.insert(param, value.text()).is_some()
        {
            return None;
        }
    }
    if bound.len() != wrapper.params.len() {
        return None;
    }
    let rendered: Vec<String> = wrapper
        .slots
        .iter()
        .map(|slot| match slot {
            WrapperArgSlot::ParamPositional(param) => bound[param].to_owned(),
            WrapperArgSlot::ParamKeyword { kw, param } => format!("{kw}={}", bound[param]),
            WrapperArgSlot::LiteralText(literal) => (*literal).to_owned(),
        })
        .collect();
    Some(vec![(
        call.range(),
        format!("{}({})", wrapper.callee, rendered.join(", ")),
    )])
}

/// The dotted module that `module_text`, imported by `importer`, names. Resolves leading dots
/// against the importer's package.
fn absolute_import(importer: &str, importer_is_package: bool, module_text: &str) -> String {
    let rest = module_text.trim_start_matches('.');
    let dots = module_text.len() - rest.len();
    if dots == 0 {
        return module_text.to_owned();
    }
    let mut package: Vec<&str> = importer.split('.').collect();
    let above = dots - usize::from(importer_is_package);
    package.truncate(package.len().saturating_sub(above));
    if !rest.is_empty() {
        package.push(rest);
    }
    package.join(".")
}

/// Whether the file named `module` imports anything from its own top-level package, anywhere in
/// the file. A module that does not is a leaf of the project's import graph, so importing it can
/// close no import or package cycle.
fn imports_own_project(root: PyNode<'_>, module: &str) -> bool {
    let top = module.split('.').next();
    let is_internal = |name: PyNode<'_>| name.text().split('.').next() == top;
    root.dfs().any(|node| match node.kind() {
        SynKind::ImportStatement => (node.field_children(SynField::Name))
            .any(|item| is_internal(item.field(SynField::Name).unwrap_or(item))),
        SynKind::ImportFromStatement => (node.field(SynField::ModuleName))
            .is_some_and(|name| name.kind() == SynKind::RelativeImport || is_internal(name)),
        _ => false,
    })
}

/// Whether `helper_path` sits in a package whose `__init__.py` declares `__all__` and
/// `site_path` lies outside that package, so importing past the facade would raise
/// `untangle/bypassed-package-facade`.
fn is_behind_facade(site_path: &Path, helper_path: &Path) -> bool {
    let Some(package) = helper_path.parent() else {
        return false;
    };
    !site_path.starts_with(package)
        && std::fs::read_to_string(package.join(INIT)).is_ok_and(|text| text.contains("__all__"))
}

/// Whether the top level of `root` holds `from <module> import <name>`.
fn has_from_import(root: PyNode<'_>, path: &Path, module: &str, name: &str) -> bool {
    let importer = module_name(path).unwrap_or_default();
    let is_package = path.file_stem().is_some_and(|stem| stem == "__init__");
    root.children().any(|statement| {
        statement.kind() == SynKind::ImportFromStatement
            && (statement.field(SynField::ModuleName))
                .is_some_and(|from| absolute_import(&importer, is_package, from.text()) == module)
            && (statement.field_children(SynField::Name))
                .any(|item| item.kind() == SynKind::DottedName && item.text() == name)
    })
}

/// Edits, in the order of their ranges, that write the replacement of `edit` over its range in the
/// site and import `name` from the module at `helper_path`. `None` when the file already binds `name` to something else, the
/// helper's module imports other modules of its project or sits behind a package facade the site
/// is outside of, or a same-module site runs before the helper is defined.
pub fn call_edits(
    (site_path, site): (&Path, PyNode<'_>),
    edit: TextEdit,
    (helper_path, helper): (&Path, PyNode<'_>),
    name: &str,
) -> Option<Vec<TextEdit>> {
    let range = edit.0.clone();
    if site_path == helper_path {
        let definition = helper.children().find(|node| {
            node.kind() == SynKind::FunctionDefinition
                && (node.field(SynField::Name)).is_some_and(|found| found.text() == name)
        })?;
        let in_function = (site.spanning(&range).next()?.ancestors())
            .any(|around| around.kind() == SynKind::FunctionDefinition);
        return (in_function || range.start >= definition.range().end).then(|| vec![edit]);
    }
    let module = module_name(helper_path)?;
    if has_from_import(site, site_path, &module, name) {
        return Some(vec![edit]);
    }
    let has_name =
        (site.dfs()).any(|node| node.kind() == SynKind::Identifier && node.text() == name);
    if has_name || imports_own_project(helper, &module) || is_behind_facade(site_path, helper_path)
    {
        return None;
    }
    let offset = import_block_end(site).filter(|offset| *offset <= range.start)?;
    let import = xpd_fix::edit::insert(offset, format!("from {module} import {name}\n"));
    Some(vec![text_edit(&import), edit])
}

/// Edits that replace the inline copy of `name` reported on `line` with the helper call and
/// import the helper (dynd/xpd#124).
pub fn fix_inline_project_helper(
    site: (&Path, PyNode<'_>),
    line: usize,
    helper: (&Path, PyNode<'_>),
    name: &str,
) -> Option<Vec<TextEdit>> {
    let edit = inline_copy_edit(site.1, line, helper.1, name)?;
    call_edits(site, edit, helper, name)
}

/// Edits that replace the inline copy of the formula `name` reported on `line` with the
/// suggested call, keeping the other terms of a longer sum or product, and import the formula
/// function (dynd/xpd#129).
pub fn fix_inline_exported_expression(
    site: (&Path, PyNode<'_>),
    line: usize,
    formula: (&Path, PyNode<'_>),
    name: &str,
) -> Option<Vec<TextEdit>> {
    let (site_module, formula_module) = (module_name(site.0)?, module_name(formula.0)?);
    let edit = inline_expression_edit(
        (site.1, &site_module),
        line,
        (formula.1, &formula_module),
        name,
    )?;
    call_edits(site, edit, formula, name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::tests::{fixed, on};

    fn type_checking(source: &str) -> Option<String> {
        fixed(source, |root| fix_type_checking_import_cycle(root, None))
    }

    #[test]
    fn an_import_that_only_annotations_read_moves_under_type_checking() {
        for (source, result) in [
            (
                "import pkg.b\n\n\ndef unbox(box: pkg.b.Box) -> int:\n    return box.size\n",
                "from __future__ import annotations\nfrom typing import TYPE_CHECKING\nif TYPE_CHECKING:\n    import pkg.b\n\n\ndef unbox(box: pkg.b.Box) -> int:\n    return box.size\n",
            ),
            (
                "\"\"\"Doc.\"\"\"\nfrom __future__ import annotations\nfrom typing import TYPE_CHECKING\nfrom pkg.b import (\n    Box,\n)\n\nx: Box\n",
                "\"\"\"Doc.\"\"\"\nfrom __future__ import annotations\nfrom typing import TYPE_CHECKING\nif TYPE_CHECKING:\n    from pkg.b import (\n        Box,\n    )\n\nx: Box\n",
            ),
            (
                "import pkg.b as b\n\n\ndef f(x: \"b.Box | None\") -> None: ...\n",
                "from __future__ import annotations\nfrom typing import TYPE_CHECKING\nif TYPE_CHECKING:\n    import pkg.b as b\n\n\ndef f(x: \"b.Box | None\") -> None: ...\n",
            ),
        ] {
            assert_eq!(type_checking(source).as_deref(), Some(result), "{source}");
        }
    }

    /// `import pkg.b` binds `pkg`, so any read of `pkg` in the running code needs the import.
    #[test]
    fn an_import_that_the_running_code_reads_stays() {
        for source in [
            "import pkg.b\n\n\ndef limit(box: \"pkg.b.Box | None\") -> int:\n    return pkg.LIMIT\n\n\ndef unbox(box: pkg.b.Box) -> int:\n    return box.size\n",
            "import pkg.b\n\n\ndef f(x: pkg.b.Box) -> int:\n    return pkg.b.size(x)\n",
            "from pkg.b import Box as B\n\n\ndef f(x: B) -> object:\n    return B()\n",
            "from pkg.b import Box\n\n\ndef f(x: Box = Box()) -> None: ...\n",
            "from pkg.b import Box\n\n\nclass Big(Box):\n    other: Box\n",
            "from pkg.b import Box\n\n__all__ = [\"Box\"]\nx: Box\n",
            "from pkg.b import Box\n\nx: Box = eval(\"Box()\")\n",
            "from pkg.b import Box\n",
            "from pkg.b import Box\nfrom typing import Literal\n\nx: Literal[\"Box\"]\n",
            "from pkg.b import Box; y = 1\nx: Box\n",
            "from pkg.b import Box\nfrom typing import TYPE_CHECKING\n\nx: Box\n",
            "from pkg.b import *\n\nx: Box\n",
        ] {
            let found = fixed(source, |root| fix_type_checking_import_cycle(root, Some(1)));
            assert_eq!(found, None, "{source}");
        }
    }

    #[test]
    fn a_line_picks_the_import_of_the_cycle() {
        let source = "from a import A\nfrom b import B\n\nx: A\ny: B\n";
        let at = |line| {
            fixed(source, |root| {
                fix_type_checking_import_cycle(root, Some(line))
            })
        };
        assert!(
            at(2).is_some_and(|after| after.contains("if TYPE_CHECKING:\n    from b import B"))
        );
        assert_eq!(at(3), None);
    }

    const HELPER: &str = "BASE = 5\n\n\ndef run() -> int:\n    return BASE\n";

    fn inlined(caller: &str, helper: &str) -> Option<String> {
        let view = SyntaxView::parse(helper);
        fixed(caller, |root| {
            let import = root.dfs().find(|node| is_import(*node))?;
            inline_single_use_module_edits(root, view.root(helper), import)
        })
    }

    #[test]
    fn an_inlined_module_leaves_no_alias() {
        for (caller, body) in [
            (
                "from pkg.helper import run as alias\n\n\ndef doubled() -> int:\n    return 2 * alias()\n",
                "\n\ndef doubled() -> int:\n    return 2 * run()\n",
            ),
            (
                "from pkg.helper import run as alias, BASE as base\n\n\ndef f() -> int:\n    return alias() + base\n",
                "\n\ndef f() -> int:\n    return run() + BASE\n",
            ),
            (
                "from pkg.helper import run as alias\n\n\ndef f() -> int:\n    return alias()\n\n\ndef g(alias: int) -> int:\n    return h(alias, alias=alias)\n",
                "\n\ndef f() -> int:\n    return run()\n\n\ndef g(alias: int) -> int:\n    return h(alias, alias=alias)\n",
            ),
            (
                "from pkg.helper import run as alias\n\n\ndef f(x) -> int:\n    return x.alias + alias()\n",
                "\n\ndef f(x) -> int:\n    return x.alias + run()\n",
            ),
        ] {
            let expected = format!("{body}\n{HELPER}");
            assert_eq!(inlined(caller, HELPER), Some(expected), "{caller}");
        }
    }

    #[test]
    fn a_module_whose_names_would_change_meaning_is_not_inlined() {
        for (why, caller) in [
            (
                "the name is a local",
                "from pkg.helper import run as alias\n\n\ndef f(run) -> int:\n    return run + alias()\n",
            ),
            (
                "the name is a definition",
                "from pkg.helper import run as alias\n\n\ndef run() -> int:\n    return alias()\n",
            ),
            (
                "the helper has no such name",
                "from pkg.helper import walk as alias\n\n\ndef f() -> int:\n    return alias()\n",
            ),
            (
                "the alias is bound again",
                "from pkg.helper import run as alias\n\nalias = wrap(alias)\n\n\ndef f() -> int:\n    return alias()\n",
            ),
            (
                "the alias is global in a function",
                "from pkg.helper import run as alias\n\n\ndef f() -> int:\n    global alias\n    alias = None\n",
            ),
            (
                "the alias is exported",
                "from pkg.helper import run as alias\n\n__all__ = [\"alias\"]\n\n\ndef f() -> int:\n    return alias()\n",
            ),
            (
                "the alias may be for other modules",
                "from pkg.helper import run as alias\n",
            ),
            (
                "names are looked up by text",
                "from pkg.helper import run as alias\n\n\ndef f() -> int:\n    return alias() + globals()[\"al\" + \"ias\"]()\n",
            ),
            (
                "the alias is read on import",
                "from pkg.helper import run as alias\n\nTOTAL = alias()\n",
            ),
            (
                "another name is read on import",
                "from pkg.helper import run as alias, BASE\n\nTOTAL = BASE\n\n\ndef f() -> int:\n    return alias()\n",
            ),
            (
                "the import binds the name of the definition",
                "from pkg.helper import run\n\n\ndef f() -> int:\n    return run()\n",
            ),
            (
                "the import is in a block",
                "if x:\n    from pkg.helper import run as alias\n\n\ndef f() -> int:\n    return alias()\n",
            ),
            (
                "the import binds the module",
                "import pkg.helper as alias\n\n\ndef f() -> int:\n    return alias.run()\n",
            ),
        ] {
            assert_eq!(inlined(caller, HELPER), None, "{why}");
        }
        let caller =
            "from pkg.helper import run as alias\n\n\ndef f() -> int:\n    return alias()\n";
        assert!(inlined(caller, "def run(): ...\n").is_some());
        for helper in [
            "",
            "from x import *\n\n\ndef run(): ...\n",
            "from __future__ import annotations\n\n\ndef run(): ...\n",
            "def f(): ...\n\n\ndef run(): ...\n",
        ] {
            assert_eq!(inlined(caller, helper), None, "{helper}");
        }
    }

    #[test]
    fn an_import_is_cut_back_to_its_facade() {
        for (source, facade, result) in [
            (
                "from pkg.core._impl import run\n",
                "pkg.core",
                Some("from pkg.core import run\n"),
            ),
            (
                "from src.pkg.core._impl import run\n",
                "pkg.core",
                Some("from src.pkg.core import run\n"),
            ),
            ("from pkg.core import run\n", "pkg.core", None),
            ("from pkg.corelib.a import run\n", "pkg.core", None),
            ("from .core._impl import run\n", "core", None),
            ("import pkg.core._impl\n", "pkg.core", None),
        ] {
            let found = fixed(source, |root| fix_facade_import(root, 1, facade));
            assert_eq!(found.as_deref(), result, "{source}");
        }
    }

    #[test]
    fn a_definition_goes_with_the_blank_lines_after_it() {
        let source = "@cache\ndef a():\n    return 1\n\n\ndef b():\n    return 2\n\n\nC = 3\n";
        for (line, result) in [
            (1, Some("def b():\n    return 2\n\n\nC = 3\n")),
            (2, Some("def b():\n    return 2\n\n\nC = 3\n")),
            (6, Some("@cache\ndef a():\n    return 1\n\n\nC = 3\n")),
            (
                10,
                Some("@cache\ndef a():\n    return 1\n\n\ndef b():\n    return 2\n\n\n"),
            ),
            (4, None),
        ] {
            let found = fixed(source, |root| fix_unreferenced_def(root, line));
            assert_eq!(found.as_deref(), result, "{line}");
        }
    }

    #[test]
    fn a_removal_is_verified_by_the_names_that_stay() {
        let before = "def a(): ...\n\n\ndef b(): ...\n\n\ndef c(): ...\n";
        for (after, line, result) in [
            ("def b(): ...\n\n\ndef c(): ...\n", 1, true),
            ("def a(): ...\n\n\ndef c(): ...\n", 4, true),
            ("def a(): ...\n\n\ndef c(): ...\n", 1, false),
            ("def c(): ...\n", 1, false),
            (before, 1, false),
            ("def b(): ...\n\n\ndef c(): ...\n", 2, false),
        ] {
            let found = verify_definition_removal(before, after, line);
            assert_eq!(found, result, "{line}: {after}");
        }
    }

    #[test]
    fn the_call_of_a_wrapper_goes_to_its_target() {
        let wrapped = |target: &str, body: &str, call: &str| {
            format!("{target}\n\ndef wrap(a, b):\n    {body}\n\ndef use(x, y):\n    {call}\n")
        };
        let target = "from lib import target";
        let body = "return target(b, k=a, flag=True)";
        for (source, result) in [
            (
                wrapped(target, body, "return wrap(x, y)"),
                Some(wrapped(target, body, "return target(y, k=x, flag=True)")),
            ),
            (
                wrapped(target, body, "return wrap(b=1, a=x)"),
                Some(wrapped(target, body, "return target(1, k=x, flag=True)")),
            ),
            (wrapped(target, body, "return wrap(x, y())"), None),
            (wrapped(target, body, "return wrap(x)"), None),
            (wrapped(target, body, "return wrap(*x)"), None),
            (
                wrapped(target, body, "return wrap(x, y) + wrap(y, x)"),
                None,
            ),
            (
                wrapped(target, body, "return getattr(x, y)(wrap(x, y))"),
                None,
            ),
            (wrapped(target, body, "return wrap(x, 'wrap')"), None),
            (
                wrapped(target, "return target(a)", "return wrap(x, y)"),
                None,
            ),
            (
                wrapped(target, "return target(a, b, c)", "return wrap(x, y)"),
                None,
            ),
            (wrapped(target, "target(a, b)", "return wrap(x, y)"), None),
            (
                wrapped(target, "target(a, b)", "wrap(x, y)"),
                Some(wrapped(target, "target(a, b)", "target(x, y)")),
            ),
            (
                wrapped("target = 1; target = 2", body, "return wrap(x, y)"),
                None,
            ),
        ] {
            let found = fixed(&source, |root| fix_single_use_wrapper(root, 3, 7, "wrap"));
            assert_eq!(found, result, "{source}");
        }
    }

    const CHECKS: &str = "import numpy as np\n\n\ndef is_int(value):\n    return isinstance(value, (int, np.integer)) and not isinstance(value, bool)\n";
    const COPY: &str = "def f(x):\n    ok = isinstance(x, (int, np.integer)) and not isinstance(x, bool)\n    return ok\n";

    #[test]
    fn a_copy_calls_the_helper_and_imports_it() {
        let call = |site: &str, line: usize, helper: &str| {
            let view = SyntaxView::parse(helper);
            let helper = (Path::new("nowhere/checks.py"), view.root(helper));
            fixed(site, |root| {
                let site = (Path::new("nowhere/user.py"), root);
                fix_inline_project_helper(site, line, helper, "is_int")
            })
        };
        let called = "def f(x):\n    ok = is_int(x)\n    return ok\n";
        assert_eq!(
            call(&format!("import numpy as np\n\n\n{COPY}"), 5, CHECKS),
            Some(format!(
                "import numpy as np\nfrom checks import is_int\n\n\n{called}"
            ))
        );
        assert_eq!(
            call(&format!("from checks import is_int\n\n\n{COPY}"), 5, CHECKS),
            Some(format!("from checks import is_int\n\n\n{called}"))
        );
        let taken = format!("import numpy as np\n\nis_int = 1\n\n\n{COPY}");
        assert_eq!(call(&taken, 7, CHECKS), None);
        let cyclic = format!("import checks.other\n{CHECKS}");
        assert_eq!(
            call(&format!("import numpy as np\n\n\n{COPY}"), 5, &cyclic),
            None
        );
    }

    #[test]
    fn a_copy_in_the_module_of_the_helper_needs_no_import() {
        let path = Path::new("nowhere/checks.py");
        let call = |source: &str, line: usize| {
            fixed(source, |root| {
                fix_inline_project_helper((path, root), line, (path, root), "is_int")
            })
        };
        let early = "import numpy as np\n\nx = 1\nok = isinstance(x, (int, np.integer)) and not isinstance(x, bool)\n";
        assert_eq!(
            call(&format!("{CHECKS}\n\n{COPY}"), 9),
            Some(format!(
                "{CHECKS}\n\ndef f(x):\n    ok = is_int(x)\n    return ok\n"
            ))
        );
        assert_eq!(call(&format!("{early}\n\n{CHECKS}"), 4), None);
    }

    /// A module is in a package when its folder has an `__init__.py`.
    #[test]
    fn a_call_across_modules_respects_the_packages() {
        let top = std::env::temp_dir().join(format!("xpd_rules_calls_{}", std::process::id()));
        let (package, core) = (top.join("pkg"), top.join("pkg/core"));
        std::fs::create_dir_all(&core).unwrap();
        std::fs::write(package.join(INIT), "").unwrap();
        let user = package.join("user.py");

        let formulas = "import numpy as np\n\n\ndef capture_price(price, generation):\n    return np.vdot(price, generation) / np.sum(generation)\n";
        let view = SyntaxView::parse(formulas);
        let path = package.join("formulas.py");
        let formula = (path.as_path(), view.root(formulas));
        let site = "import numpy as np\n\n\ndef f(p, g):\n    return np.vdot(p, g) / np.sum(g)\n";
        let price = fixed(site, |root| {
            fix_inline_exported_expression((&user, root), 5, formula, "capture_price")
        });

        let view = SyntaxView::parse(CHECKS);
        let path = core.join("checks.py");
        let helper = (path.as_path(), view.root(CHECKS));
        let site = format!("import numpy as np\n\n\n{COPY}");
        let checked = |init: &str| {
            std::fs::write(core.join(INIT), init).unwrap();
            fixed(&site, |root| {
                fix_inline_project_helper((&user, root), 5, helper, "is_int")
            })
        };
        let (open, hidden) = (checked(""), checked("__all__ = []\n"));
        std::fs::remove_dir_all(&top).unwrap();

        assert_eq!(
            price.as_deref(),
            Some(
                "import numpy as np\nfrom pkg.formulas import capture_price\n\n\ndef f(p, g):\n    return capture_price(p, g)\n"
            )
        );
        assert!(open.is_some_and(|after| after.contains("from pkg.core.checks import is_int\n")));
        assert_eq!(hidden, None);
    }

    #[test]
    fn a_relative_import_is_resolved_against_its_package() {
        for (importer, is_package, module, result) in [
            ("a.b.c", false, ".d", "a.b.d"),
            ("a.b.c", false, "..d", "a.d"),
            ("a.b", true, ".d", "a.b.d"),
            ("a.b", true, "..", "a"),
            ("a.b", false, "x.y", "x.y"),
        ] {
            assert_eq!(absolute_import(importer, is_package, module), result);
        }
        assert!(on("from . import x\n", |root| imports_own_project(
            root, "a.b"
        )));
        assert!(!on("import os, ab\n", |root| imports_own_project(
            root, "a.b"
        )));
    }
}
