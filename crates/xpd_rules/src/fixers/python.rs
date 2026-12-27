//! Structural Python autofixes for general language, standard library, and import rules.

use xpd_fix::Edit;
use xpd_fix::build::CallEditor;
use xpd_fix::edit::{delete, insert, replace};
use xpd_fix::scope::enclosing_definition;
use xpd_python::query::{is_bound, is_parameter_name};
use xpd_python::{PyNode, SynField, SynKind};

use super::common::{
    callee_leaf, delete_full_line, delete_statement_or_pass, find_binding_in_scope, import_binding,
    is_identifier_named, non_comment_children, rename_import_alias, statement_around,
    validate_edits,
};

/// Deletes a standalone statement (or matched assignment) or replaces it with `pass` if sole in a
/// block.
pub fn delete_or_pass_statement(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    if matches!(
        matched.kind(),
        SynKind::ExpressionStatement | SynKind::ImportStatement | SynKind::ImportFromStatement
    ) {
        return validate_edits(vec![delete_statement_or_pass(matched)?]);
    }
    if matched.kind() != SynKind::Assignment {
        return None;
    }
    if matched
        .field(SynField::Right)
        .is_some_and(|rhs| rhs.kind() == SynKind::Assignment)
    {
        return None;
    }
    let parent = matched.parent()?;
    if parent.kind() != SynKind::ExpressionStatement {
        return None;
    }
    validate_edits(vec![delete_statement_or_pass(parent)?])
}

/// Returns the `perf_counter` callee replacement for a zero-arg `time()` or `monotonic()` call.
fn perf_counter_callee(call: PyNode<'_>) -> Option<String> {
    if call.kind() != SynKind::Call {
        return None;
    }
    let args = call.field(SynField::Arguments)?;
    if !non_comment_children(args).is_empty() {
        return None;
    }
    let func = call.field(SynField::Function)?;
    match func.kind() {
        SynKind::Attribute
            if matches!(
                func.field(SynField::Attribute)?.text(),
                "time" | "monotonic"
            ) =>
        {
            Some(format!(
                "{}.perf_counter",
                func.field(SynField::Object)?.text()
            ))
        }
        SynKind::Identifier if matches!(func.text(), "time" | "monotonic") => {
            Some("perf_counter".to_owned())
        }
        _ => None,
    }
}

/// Rewrites matched `time.time()`/`time.monotonic()` elapsed-time pairs to `perf_counter()`.
pub fn python_perf_counter(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    if matched.kind() != SynKind::BinaryOperator {
        return None;
    }
    if matched.field(SynField::Operator)?.text() != "-" {
        return None;
    }
    let end_call = matched.field(SynField::Left)?;
    let start_ident = matched.field(SynField::Right)?;
    if start_ident.kind() != SynKind::Identifier {
        return None;
    }
    let end_replacement = perf_counter_callee(end_call)?;
    let stmt = statement_around(matched)?;
    let (_, assign) = find_binding_in_scope(stmt, start_ident.text())?;
    let start_call = assign.field(SynField::Right)?;
    let start_replacement = perf_counter_callee(start_call)?;
    if start_replacement != end_replacement {
        return None;
    }
    validate_edits(vec![
        replace(
            start_call.field(SynField::Function)?.range(),
            start_replacement,
        ),
        replace(end_call.field(SynField::Function)?.range(), end_replacement),
    ])
}

/// Removes an import alias `from m import X as Y` (or redundant `X as X`) and renames references.
pub fn unalias_import(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    if matches!(
        matched.kind(),
        SynKind::ImportFromStatement | SynKind::ImportStatement
    ) {
        let mut edits = Vec::new();
        for child in matched.named_children() {
            if child.kind() == SynKind::AliasedImport
                && let (Some(name), Some(alias)) =
                    (child.field(SynField::Name), child.field(SynField::Alias))
                && name.text() == alias.text()
            {
                edits.push(replace(child.range(), name.text()));
            }
        }
        return validate_edits(edits);
    }
    if matched.kind() != SynKind::AliasedImport {
        return None;
    }
    let import_stmt = matched.parent()?;
    if !matches!(
        import_stmt.kind(),
        SynKind::ImportFromStatement | SynKind::ImportStatement
    ) {
        return None;
    }
    let name_node = matched.field(SynField::Name)?;
    let alias_node = matched.field(SynField::Alias)?;
    let target_name = name_node.text();
    if target_name.contains('.') {
        return None;
    }
    let root = matched.root();
    let other_same_name_import = root.dfs().any(|node| {
        node.kind() == SynKind::AliasedImport
            && node.range() != matched.range()
            && node
                .field(SynField::Name)
                .is_some_and(|n| n.text() == target_name)
    });
    if other_same_name_import {
        return None;
    }
    if target_name == alias_node.text() {
        return validate_edits(vec![replace(matched.range(), target_name)]);
    }
    if import_stmt
        .parent()
        .is_some_and(|p| p.kind() == SynKind::Module)
    {
        return None;
    }
    rename_import_alias(
        import_stmt,
        alias_node,
        target_name,
        matched.range(),
        target_name,
    )
}

/// Accepts the frozen decorators whose options a `NamedTuple` can preserve.
fn is_frozen_record_decorator(decorator: PyNode<'_>) -> bool {
    let Some(expr) = decorator.named_children().next() else {
        return false;
    };
    let name = expr.field(SynField::Function).unwrap_or(expr).text();
    let mut frozen = match name.rsplit_once('.').unwrap_or(("", name)) {
        ("" | "attr" | "attrs", "frozen") => true,
        ("" | "dataclasses" | "pydantic.dataclasses", "dataclass")
        | ("" | "attr" | "attrs", "define" | "s" | "attrs") => false,
        _ => return false,
    };
    let Some(args) = expr.field(SynField::Arguments) else {
        return frozen;
    };
    for arg in non_comment_children(args) {
        if arg.kind() != SynKind::KeywordArgument {
            return false;
        }
        let (Some(key), Some(value)) = (arg.field(SynField::Name), arg.field(SynField::Value))
        else {
            return false;
        };
        match (key.text(), value.text()) {
            ("frozen", "True") => frozen = true,
            ("init" | "eq" | "repr" | "match_args", "True")
            | ("order" | "kw_only" | "unsafe_hash" | "weakref_slot", "False")
            | ("slots", "True" | "False") => {}
            _ => return false,
        }
    }
    frozen
}

/// Whether `text` mentions a field type that cannot convert cleanly to a `NamedTuple` field.
fn has_excluded_record_type(text: &str) -> bool {
    text.split(|ch: char| !ch.is_alphanumeric() && ch != '_')
        .any(|word| {
            matches!(
                word,
                "ClassVar"
                    | "InitVar"
                    | "KW_ONLY"
                    | "NDArray"
                    | "ndarray"
                    | "DataFrame"
                    | "Series"
                    | "list"
                    | "dict"
                    | "set"
                    | "List"
                    | "Dict"
                    | "Set"
            )
        })
}

/// Returns whether the class has one to four plain fields and an optional docstring.
fn is_simple_record_body(body: PyNode<'_>) -> bool {
    let mut field_count = 0usize;
    let mut first_stmt = true;
    for stmt in body.named_children() {
        if stmt.kind() == SynKind::Comment {
            continue;
        }
        if first_stmt
            && stmt.kind() == SynKind::ExpressionStatement
            && stmt
                .named_children()
                .next()
                .is_some_and(|n| matches!(n.kind(), SynKind::String | SynKind::ConcatenatedString))
        {
            first_stmt = false;
            continue;
        }
        first_stmt = false;
        if stmt.kind() != SynKind::ExpressionStatement {
            return false;
        }
        let Some(assign) = stmt.named_children().next() else {
            return false;
        };
        if assign.kind() != SynKind::Assignment {
            return false;
        }
        let Some(left) = assign.field(SynField::Left) else {
            return false;
        };
        let Some(ty) = assign.field(SynField::Type) else {
            return false;
        };
        if left.kind() != SynKind::Identifier || left.text().starts_with('_') {
            return false;
        }
        if has_excluded_record_type(ty.text()) {
            return false;
        }
        if let Some(rhs) = assign.field(SynField::Right)
            && rhs.dfs().any(|n| {
                n.kind() == SynKind::Call
                    && callee_leaf(n).is_some_and(|leaf| matches!(leaf, "field" | "ib"))
            })
        {
            return false;
        }
        field_count += 1;
    }
    (1..=4).contains(&field_count)
}

/// Rewrites a simple frozen `@dataclass(...)` record class to `class Name(NamedTuple):`.
pub fn dataclass_to_namedtuple(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    if matched.kind() != SynKind::ClassDefinition
        || matched.field(SynField::Superclasses).is_some()
        || matched.field(SynField::TypeParameters).is_some()
    {
        return None;
    }
    let decorated = matched.parent()?;
    if decorated.kind() != SynKind::DecoratedDefinition {
        return None;
    }
    let decorators: Vec<PyNode<'_>> = decorated
        .named_children()
        .filter(|child| child.kind() == SynKind::Decorator)
        .collect();
    let [decorator] = decorators.as_slice() else {
        return None;
    };
    if !is_frozen_record_decorator(*decorator) {
        return None;
    }
    let body = matched.field(SynField::Body)?;
    if !is_simple_record_body(body) {
        return None;
    }
    let root = matched.root();
    let shadowed = root.dfs().any(|occ| {
        is_identifier_named(occ, "NamedTuple")
            && (is_bound(occ) || is_parameter_name(occ))
            && import_binding(occ).is_none()
    });
    if shadowed {
        return None;
    }
    let class_name = matched.field(SynField::Name)?;
    let name_end = class_name.range().end;
    let mut edits = vec![
        delete_full_line(*decorator)?,
        insert(name_end, "(NamedTuple)"),
    ];
    if let Some(import_cleanup) = remove_orphaned_dataclass_import(*decorator) {
        edits.push(import_cleanup);
    }
    validate_edits(edits)
}

fn remove_orphaned_dataclass_import(decorator: PyNode<'_>) -> Option<Edit> {
    let root = decorator.root();
    let source = decorator.source();
    let dec_range = decorator.range();
    let other_uses = root.dfs().any(|occ| {
        if !is_identifier_named(occ, "dataclass") {
            return false;
        }
        let range = occ.range();
        if dec_range.start <= range.start && range.end <= dec_range.end {
            return false;
        }
        !occ.ancestors().any(|anc| {
            matches!(
                anc.kind(),
                SynKind::ImportFromStatement | SynKind::ImportStatement
            )
        })
    });
    if other_uses {
        return None;
    }
    for import_node in root.named_children() {
        if import_node.kind() != SynKind::ImportFromStatement {
            continue;
        }
        if import_node
            .field(SynField::ModuleName)
            .is_none_or(|m| m.text() != "dataclasses")
        {
            continue;
        }
        if !root.dfs().any(|occ| {
            is_identifier_named(occ, "NamedTuple")
                && occ.range().end <= import_node.range().start
                && import_binding(occ).as_deref() == Some("typing.NamedTuple")
        }) {
            return None;
        }
        let names: Vec<PyNode<'_>> = import_node.field_children(SynField::Name).collect();
        let target_idx = names
            .iter()
            .position(|n| n.kind() == SynKind::DottedName && n.text() == "dataclass")?;
        if names.len() == 1 {
            return delete_full_line(import_node);
        }
        let range = names[target_idx].range();
        let is_comma = |node: &PyNode<'_>| node.kind() == SynKind::TokenComma;
        if let Some(comma) = names[target_idx].next_all().find(is_comma) {
            let mut end = comma.range().end;
            while source.as_bytes().get(end).is_some_and(|b| *b == b' ') {
                end += 1;
            }
            return Some(delete(range.start..end));
        }
        if let Some(comma) = names[target_idx].prev_all().find(is_comma) {
            return Some(delete(comma.range().start..range.end));
        }
    }
    None
}

/// Maps a `dict.setdefault(k, default)` literal second argument to its `defaultdict` factory name.
fn defaultdict_factory(default_arg: PyNode<'_>) -> Option<&'static str> {
    match default_arg.text() {
        "[]" | "list()" => Some("list"),
        "{}" | "dict()" => Some("dict"),
        "set()" => Some("set"),
        "0" => Some("int"),
        _ => None,
    }
}

/// Returns the `dict` identifier at the root of an assignment type annotation, if any.
fn root_dict_type_ident(ty: PyNode<'_>) -> Option<PyNode<'_>> {
    let inner = ty.named_children().next()?;
    match inner.kind() {
        SynKind::Identifier if inner.text() == "dict" => Some(inner),
        SynKind::GenericType => inner
            .named_children()
            .next()
            .filter(|n| is_identifier_named(*n, "dict")),
        _ => None,
    }
}

/// Collects indexing rewrites for every `dict_name.setdefault(k, default)` in `scope` after
/// `init_end`.
fn collect_setdefault_edits(
    scope: PyNode<'_>,
    init_end: usize,
    dict_name: &str,
    factory: &str,
    edits: &mut Vec<Edit>,
) -> Option<()> {
    for node in scope.dfs() {
        if node.kind() != SynKind::Call || node.range().start < init_end {
            continue;
        }
        let Some(f) = node.field(SynField::Function) else {
            continue;
        };
        if f.kind() != SynKind::Attribute
            || f.field(SynField::Attribute)
                .is_none_or(|a| a.text() != "setdefault")
            || f.field(SynField::Object)
                .is_none_or(|o| !is_identifier_named(o, dict_name))
        {
            continue;
        }
        let args = node.field(SynField::Arguments)?;
        let call_items = non_comment_children(args);
        let [key, default] = call_items.as_slice() else {
            return None;
        };
        if defaultdict_factory(*default) != Some(factory) {
            return None;
        }
        edits.push(replace(
            node.range(),
            format!("{dict_name}[{}]", key.text()),
        ));
    }
    Some(())
}

/// Rewrites `d = {}` plus `d.setdefault(k, [])` to `d = defaultdict(list)` plus `d[k]`.
pub fn setdefault_to_defaultdict(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let editor = CallEditor::around(matched)?;
    let call = editor.call();
    let func = editor.callee()?;
    if func.kind() != SynKind::Attribute || func.field(SynField::Attribute)?.text() != "setdefault"
    {
        return None;
    }
    let dict_obj = func.field(SynField::Object)?;
    if dict_obj.kind() != SynKind::Identifier {
        return None;
    }
    let dict_name = dict_obj.text();
    let items = editor.arguments();
    let [key_arg, default_arg] = items else {
        return None;
    };
    if matches!(
        key_arg.kind(),
        SynKind::KeywordArgument | SynKind::ListSplat | SynKind::DictionarySplat
    ) || matches!(
        default_arg.kind(),
        SynKind::KeywordArgument | SynKind::ListSplat | SynKind::DictionarySplat
    ) {
        return None;
    }
    let factory = defaultdict_factory(*default_arg)?;
    let stmt = statement_around(call)?;
    let (init_stmt, init_assign) = find_binding_in_scope(stmt, dict_name)?;
    let init_rhs = init_assign.field(SynField::Right)?;
    let empty_dict = (init_rhs.kind() == SynKind::Dictionary
        && non_comment_children(init_rhs).is_empty())
        || init_rhs.text() == "dict()";
    if !empty_dict {
        return None;
    }
    let scope = enclosing_definition(init_stmt).unwrap_or_else(|| init_stmt.root());
    let init_left = init_assign.field(SynField::Left)?;
    let reassigned = scope.dfs().any(|node| {
        is_identifier_named(node, dict_name)
            && node.range() != init_left.range()
            && (is_bound(node) || is_parameter_name(node))
    });
    if reassigned {
        return None;
    }
    let mut edits = vec![replace(init_rhs.range(), format!("defaultdict({factory})"))];
    if let Some(ty) = init_assign.field(SynField::Type)
        && let Some(dict_ty) = root_dict_type_ident(ty)
    {
        edits.push(replace(dict_ty.range(), "defaultdict"));
    }
    collect_setdefault_edits(scope, init_stmt.range().end, dict_name, factory, &mut edits)?;
    validate_edits(edits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use xpd_fix::edit::splice;
    use xpd_python::SyntaxView;

    fn apply(
        source: &str,
        kind: SynKind,
        fixer: impl Fn(PyNode<'_>) -> Option<Vec<Edit>>,
    ) -> Option<String> {
        let view = SyntaxView::parse(source);
        let node = view.root(source).dfs().find(|n| n.kind() == kind)?;
        let edits = fixer(node)?;
        Some(splice(source, &edits))
    }

    #[test]
    fn perf_counter_rewrites_start_and_end_calls() {
        let src = "import time\ndef f():\n    t0 = time.time()\n    return time.time() - t0\n";
        assert_eq!(
            apply(src, SynKind::BinaryOperator, python_perf_counter).as_deref(),
            Some(
                "import time\ndef f():\n    t0 = time.perf_counter()\n    return time.perf_counter() - t0\n"
            )
        );
    }

    #[test]
    fn dataclass_to_namedtuple_cleans_orphaned_import_when_namedtuple_precedes() {
        let src = "from typing import NamedTuple\nfrom dataclasses import dataclass\n\n@dataclass(frozen=True)\nclass Point:\n    x: float\n    y: float\n";
        assert_eq!(
            apply(src, SynKind::ClassDefinition, dataclass_to_namedtuple).as_deref(),
            Some(
                "from typing import NamedTuple\n\nclass Point(NamedTuple):\n    x: float\n    y: float\n"
            )
        );
    }

    #[test]
    fn setdefault_updates_init_annotation_and_call_sites() {
        let src = "def f(pairs):\n    grouped: dict[str, list[int]] = {}\n    for k, v in pairs:\n        grouped.setdefault(k, []).append(v)\n    return grouped\n";
        let view = SyntaxView::parse(src);
        let call = view
            .root(src)
            .dfs()
            .find(|n| n.kind() == SynKind::Call && callee_leaf(*n) == Some("setdefault"))
            .unwrap();
        let edits = setdefault_to_defaultdict(call).unwrap();
        assert_eq!(
            splice(src, &edits),
            "def f(pairs):\n    grouped: defaultdict[str, list[int]] = defaultdict(list)\n    for k, v in pairs:\n        grouped[k].append(v)\n    return grouped\n"
        );
    }
}
