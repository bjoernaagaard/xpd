//! Structural Python autofixes for general language, standard library, and import rules.

use super::call_edit::target_call;
use super::python_edit::{
    block_stmts, callee_leaf, delete_full_line, delete_statement_or_pass, find_binding_in_scope,
    non_comment_children, rename_import_alias, validate_edits,
};
use super::scope::{enclosing_scope, indent_of};
use crate::names::{
    FileIndex, import_binding, is_bound, is_identifier_named, is_parameter_name, statement_around,
};
use crate::syntax::Node;
use crate::text_edit::Replacement;

/// Deletes a standalone statement (or matched assignment) or replaces it with `pass` if sole in a block.
pub(super) fn delete_or_pass_statement(
    matched: &Node<'_>,
    source: &str,
) -> Option<Vec<Replacement>> {
    if matches!(
        matched.kind().as_ref(),
        "expression_statement" | "import_statement" | "import_from_statement"
    ) {
        return validate_edits(vec![delete_statement_or_pass(matched, source)?]);
    }
    if matched.kind() != "assignment" {
        return None;
    }
    if matched
        .field("right")
        .is_some_and(|rhs| rhs.kind() == "assignment")
    {
        return None;
    }
    let parent = matched.parent()?;
    if parent.kind() != "expression_statement" {
        return None;
    }
    validate_edits(vec![delete_statement_or_pass(&parent, source)?])
}

/// Returns the `perf_counter` callee replacement for a zero-arg `time()` or `monotonic()` call.
fn perf_counter_callee(call: &Node<'_>) -> Option<String> {
    if call.kind() != "call" {
        return None;
    }
    let args = call.field("arguments")?;
    if !non_comment_children(&args).is_empty() {
        return None;
    }
    let func = call.field("function")?;
    match func.kind().as_ref() {
        "attribute"
            if matches!(
                func.field("attribute")?.text().as_ref(),
                "time" | "monotonic"
            ) =>
        {
            Some(format!("{}.perf_counter", func.field("object")?.text()))
        }
        "identifier" if matches!(func.text().as_ref(), "time" | "monotonic") => {
            Some("perf_counter".to_owned())
        }
        _ => None,
    }
}

/// Rewrites matched `time.time()`/`time.monotonic()` elapsed-time pairs to `perf_counter()`.
pub(super) fn python_perf_counter(matched: &Node<'_>) -> Option<Vec<Replacement>> {
    if matched.kind() != "binary_operator" {
        return None;
    }
    if matched.field("operator")?.text() != "-" {
        return None;
    }
    let end_call = matched.field("left")?;
    let start_ident = matched.field("right")?;
    if start_ident.kind() != "identifier" {
        return None;
    }
    let end_replacement = perf_counter_callee(&end_call)?;
    let stmt = statement_around(matched.clone())?;
    let (_, assign) = find_binding_in_scope(&stmt, &start_ident.text())?;
    let start_call = assign.field("right")?;
    let start_replacement = perf_counter_callee(&start_call)?;
    if start_replacement != end_replacement {
        return None;
    }
    validate_edits(vec![
        Replacement {
            range: start_call.field("function")?.range(),
            text: start_replacement,
        },
        Replacement {
            range: end_call.field("function")?.range(),
            text: end_replacement,
        },
    ])
}

/// Removes an import alias `from m import X as Y` (or redundant `X as X`) and renames references.
pub(super) fn unalias_import(
    matched: &Node<'_>,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    if matches!(
        matched.kind().as_ref(),
        "import_from_statement" | "import_statement"
    ) {
        let mut edits = Vec::new();
        for child in matched.named_children() {
            if child.kind() == "aliased_import"
                && let (Some(name), Some(alias)) = (child.field("name"), child.field("alias"))
                && name.text() == alias.text()
            {
                edits.push(Replacement {
                    range: child.range(),
                    text: name.text().into_owned(),
                });
            }
        }
        return validate_edits(edits);
    }
    if matched.kind() != "aliased_import" {
        return None;
    }
    let import_stmt = matched.parent()?;
    if !matches!(
        import_stmt.kind().as_ref(),
        "import_from_statement" | "import_statement"
    ) {
        return None;
    }
    let name_node = matched.field("name")?;
    let alias_node = matched.field("alias")?;
    let target_name = name_node.text().into_owned();
    if target_name.contains('.') {
        return None;
    }
    let root = matched.root().root();
    let other_same_name_import = root.dfs().any(|node| {
        node.kind() == "aliased_import"
            && node.range() != matched.range()
            && node.field("name").is_some_and(|n| n.text() == target_name)
    });
    if other_same_name_import {
        return None;
    }
    if target_name == alias_node.text() {
        return validate_edits(vec![Replacement {
            range: matched.range(),
            text: target_name,
        }]);
    }
    rename_import_alias(
        &import_stmt,
        &alias_node,
        &target_name,
        matched.range(),
        &target_name,
        index,
    )
}

/// Returns whether a class body consists solely of optional docstring and simple annotated fields.
fn is_simple_record_body(body: &Node<'_>) -> bool {
    let mut field_count = 0usize;
    let mut first_stmt = true;
    for stmt in body.named_children() {
        if stmt.kind() == "comment" {
            continue;
        }
        if first_stmt
            && stmt.kind() == "expression_statement"
            && stmt
                .named_children()
                .next()
                .is_some_and(|n| matches!(n.kind().as_ref(), "string" | "concatenated_string"))
        {
            first_stmt = false;
            continue;
        }
        first_stmt = false;
        if stmt.kind() != "expression_statement" {
            return false;
        }
        let Some(assign) = stmt.named_children().next() else {
            return false;
        };
        if assign.kind() != "assignment" {
            return false;
        }
        let Some(left) = assign.field("left") else {
            return false;
        };
        let Some(ty) = assign.field("type") else {
            return false;
        };
        if left.kind() != "identifier" || left.text().starts_with("__") {
            return false;
        }
        if ty.dfs().any(|n| {
            n.kind() == "identifier" && matches!(n.text().as_ref(), "ClassVar" | "InitVar")
        }) {
            return false;
        }
        if let Some(rhs) = assign.field("right")
            && rhs.dfs().any(|n| {
                n.kind() == "call"
                    && callee_leaf(&n).is_some_and(|leaf| matches!(leaf.as_str(), "field" | "ib"))
            })
        {
            return false;
        }
        field_count += 1;
    }
    field_count > 0
}

/// Rewrites a simple frozen `@dataclass(...)` record class to `class Name(NamedTuple):`.
pub(super) fn dataclass_to_namedtuple(
    matched: &Node<'_>,
    source: &str,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    if matched.kind() != "class_definition" || matched.field("superclasses").is_some() {
        return None;
    }
    let decorated = matched.parent()?;
    if decorated.kind() != "decorated_definition" {
        return None;
    }
    let decorators: Vec<Node<'_>> = decorated
        .named_children()
        .filter(|child| child.kind() == "decorator")
        .collect();
    let [decorator] = decorators.as_slice() else {
        return None;
    };
    if !decorator.text().contains("frozen") {
        return None;
    }
    let body = matched.field("body")?;
    if !is_simple_record_body(&body) {
        return None;
    }
    let shadowed = index
        .occurrences("NamedTuple")
        .iter()
        .any(|occ| (is_bound(occ) || is_parameter_name(occ)) && import_binding(occ).is_none());
    if shadowed {
        return None;
    }
    let class_name = matched.field("name")?;
    let name_end = class_name.range().end;
    validate_edits(vec![
        delete_full_line(decorator, source)?,
        Replacement {
            range: name_end..name_end,
            text: "(NamedTuple)".to_owned(),
        },
    ])
}

/// Maps a `dict.setdefault(k, default)` literal second argument to its `defaultdict` factory name.
fn defaultdict_factory(default_arg: &Node<'_>) -> Option<&'static str> {
    match default_arg.text().as_ref() {
        "[]" | "list()" => Some("list"),
        "{}" | "dict()" => Some("dict"),
        "set()" => Some("set"),
        "0" => Some("int"),
        _ => None,
    }
}

/// Returns the `dict` identifier at the root of an assignment type annotation, if any.
fn root_dict_type_ident<'t>(ty: &Node<'t>) -> Option<Node<'t>> {
    let inner = ty.named_children().next()?;
    match inner.kind().as_ref() {
        "identifier" if inner.text() == "dict" => Some(inner),
        "generic_type" => inner
            .named_children()
            .next()
            .filter(|n| is_identifier_named(n, "dict")),
        _ => None,
    }
}

/// Collects indexing rewrites for every `dict_name.setdefault(k, default)` in `scope` after `init_end`.
fn collect_setdefault_edits(
    scope: &Node<'_>,
    init_end: usize,
    dict_name: &str,
    factory: &str,
    edits: &mut Vec<Replacement>,
) -> Option<()> {
    for node in scope.dfs() {
        if node.kind() != "call" || node.range().start < init_end {
            continue;
        }
        let Some(f) = node.field("function") else {
            continue;
        };
        if f.kind() != "attribute"
            || f.field("attribute")
                .is_none_or(|a| a.text() != "setdefault")
            || f.field("object")
                .is_none_or(|o| !is_identifier_named(&o, dict_name))
        {
            continue;
        }
        let args = node.field("arguments")?;
        let call_items = non_comment_children(&args);
        let [key, default] = call_items.as_slice() else {
            return None;
        };
        if defaultdict_factory(default) != Some(factory) {
            return None;
        }
        edits.push(Replacement {
            range: node.range(),
            text: format!("{dict_name}[{}]", key.text()),
        });
    }
    Some(())
}

/// Rewrites `d = {}` plus `d.setdefault(k, [])` to `d = defaultdict(list)` plus `d[k]`.
pub(super) fn setdefault_to_defaultdict(matched: &Node<'_>) -> Option<Vec<Replacement>> {
    let call = target_call(matched)?;
    let func = call.field("function")?;
    if func.kind() != "attribute" || func.field("attribute")?.text() != "setdefault" {
        return None;
    }
    let dict_obj = func.field("object")?;
    if dict_obj.kind() != "identifier" {
        return None;
    }
    let dict_name = dict_obj.text().into_owned();
    let args = call.field("arguments")?;
    let items = non_comment_children(&args);
    let [key_arg, default_arg] = items.as_slice() else {
        return None;
    };
    if matches!(
        key_arg.kind().as_ref(),
        "keyword_argument" | "list_splat" | "dictionary_splat"
    ) || matches!(
        default_arg.kind().as_ref(),
        "keyword_argument" | "list_splat" | "dictionary_splat"
    ) {
        return None;
    }
    let factory = defaultdict_factory(default_arg)?;
    let stmt = statement_around(call.clone())?;
    let (init_stmt, init_assign) = find_binding_in_scope(&stmt, &dict_name)?;
    let init_rhs = init_assign.field("right")?;
    let empty_dict = (init_rhs.kind() == "dictionary"
        && non_comment_children(&init_rhs).is_empty())
        || init_rhs.text() == "dict()";
    if !empty_dict {
        return None;
    }
    let scope = enclosing_scope(&init_stmt).unwrap_or_else(|| init_stmt.root().root());
    let init_left = init_assign.field("left")?;
    let reassigned = scope.dfs().any(|node| {
        is_identifier_named(&node, &dict_name)
            && node.range() != init_left.range()
            && (is_bound(&node) || is_parameter_name(&node))
    });
    if reassigned {
        return None;
    }
    let mut edits = vec![Replacement {
        range: init_rhs.range(),
        text: format!("defaultdict({factory})"),
    }];
    if let Some(ty) = init_assign.field("type")
        && let Some(dict_ty) = root_dict_type_ident(&ty)
    {
        edits.push(Replacement {
            range: dict_ty.range(),
            text: "defaultdict".to_owned(),
        });
    }
    collect_setdefault_edits(
        &scope,
        init_stmt.range().end,
        &dict_name,
        factory,
        &mut edits,
    )?;
    validate_edits(edits)
}

/// Dedents a single-`except` `try` body with no `else` or `finally` clause.
pub(super) fn python_unwrap_fallback_try(
    matched: &Node<'_>,
    source: &str,
) -> Option<Vec<Replacement>> {
    if matched.kind() != "try_statement" {
        return None;
    }
    let mut except_count = 0usize;
    for child in matched.named_children() {
        match child.kind().as_ref() {
            "except_clause" => except_count += 1,
            "else_clause" | "finally_clause" | "except_group_clause" => return None,
            _ => {}
        }
    }
    if except_count != 1 {
        return None;
    }
    let body = matched.field("body")?;
    let first = block_stmts(&body).into_iter().next()?;
    let try_indent = indent_of(source, matched)?;
    let body_indent = indent_of(source, &first)?;
    let extra = body_indent.strip_prefix(try_indent)?;
    if extra.is_empty() {
        return None;
    }
    let body_line_start = source[..first.range().start]
        .rfind('\n')
        .map_or(0, |pos| pos + 1);
    let raw = source.get(body_line_start..body.range().end)?;
    let mut out = Vec::new();
    for line in raw.split('\n') {
        if line.trim().is_empty() {
            out.push(String::new());
        } else {
            let rest = line.strip_prefix(extra)?;
            out.push(rest.to_owned());
        }
    }
    let dedented = out.join("\n");
    let aligned = dedented.strip_prefix(try_indent)?.to_owned();
    Some(vec![Replacement {
        range: matched.range(),
        text: aligned,
    }])
}
