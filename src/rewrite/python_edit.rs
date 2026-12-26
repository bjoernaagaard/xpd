//! Shared Python AST inspection and source-editing primitives for structural rewriters.

use std::collections::BTreeMap;
use std::ops::Range;

use super::call_edit::{insert_kwarg, replace_kwarg_value};
use super::scope::{replace_ranges, scope_allows_rewrite};
use crate::names::{
    FileIndex, import_binding, imported_at, is_bound, is_identifier_named, statement_around,
};
use crate::syntax::{Node, keyword_arg, python_string_literal};
use crate::text_edit::Replacement;

/// Positional and keyword arguments extracted from a Python call expression.
pub(super) type SplitArgs<'t> = (Vec<Node<'t>>, Vec<(String, Node<'t>)>);

/// Sorts replacements in source order and rejects empty or overlapping edit sets.
pub(super) fn validate_edits(mut edits: Vec<Replacement>) -> Option<Vec<Replacement>> {
    if edits.is_empty() {
        return None;
    }
    edits.sort_by_key(|edit| (edit.range.start, edit.range.end));
    if edits
        .windows(2)
        .any(|pair| pair[0].range.end > pair[1].range.start)
    {
        return None;
    }
    Some(edits)
}

/// Deduplicates identical replacements and rejects conflicting edits on the same byte range.
pub(super) fn dedup_replacements(edits: Vec<Replacement>) -> Option<Vec<Replacement>> {
    let mut map: BTreeMap<(usize, usize), String> = BTreeMap::new();
    for edit in edits {
        let key = (edit.range.start, edit.range.end);
        if let Some(existing) = map.get(&key) {
            if *existing != edit.text {
                return None;
            }
        } else {
            map.insert(key, edit.text);
        }
    }
    Some(
        map.into_iter()
            .map(|((start, end), text)| Replacement {
                range: start..end,
                text,
            })
            .collect(),
    )
}

pub(super) fn non_comment_children<'t>(node: &Node<'t>) -> Vec<Node<'t>> {
    node.named_children()
        .filter(|child| child.kind() != "comment")
        .collect()
}

/// Returns leading positional arguments before keywords or splats.
pub(super) fn positional_args<'s, 'n>(items: &'s [Node<'n>]) -> Vec<&'s Node<'n>> {
    items
        .iter()
        .take_while(|node| {
            !matches!(
                node.kind().as_ref(),
                "keyword_argument" | "list_splat" | "dictionary_splat"
            )
        })
        .collect()
}

fn partition_call_items<'t>(
    items: impl IntoIterator<Item = Node<'t>>,
    reject_comments: bool,
) -> Option<SplitArgs<'t>> {
    let mut positional = Vec::new();
    let mut kwargs = Vec::new();
    for item in items {
        match item.kind().as_ref() {
            "list_splat" | "dictionary_splat" => return None,
            "comment" if reject_comments => return None,
            "comment" => continue,
            "keyword_argument" => {
                let name = item.field("name")?.text().into_owned();
                let value = item.field("value")?;
                kwargs.push((name, value));
            }
            _ => positional.push(item),
        }
    }
    Some((positional, kwargs))
}

/// Splits call arguments strictly, rejecting splats and inline comments inside the argument list.
pub(super) fn call_args<'t>(call: &Node<'t>) -> Option<SplitArgs<'t>> {
    partition_call_items(call.field("arguments")?.named_children(), true)
}

/// Returns all non-comment named children of `call`'s argument list.
pub(super) fn call_arg_nodes<'t>(call: &Node<'t>) -> Option<Vec<Node<'t>>> {
    let args = call.field("arguments")?;
    if args.kind() != "argument_list" {
        return None;
    }
    Some(non_comment_children(&args))
}

/// Splits call arguments into positional arguments and `(name, value)` pairs, skipping comments and rejecting splats.
pub(super) fn split_call_args<'t>(call: &Node<'t>) -> Option<SplitArgs<'t>> {
    partition_call_items(call_arg_nodes(call)?, false)
}

/// Finds a keyword argument value by name in a parsed keyword argument list.
pub(super) fn find_kw<'a, 't>(kw: &'a [(String, Node<'t>)], name: &str) -> Option<&'a Node<'t>> {
    kw.iter().find(|(k, _)| k == name).map(|(_, v)| v)
}

/// Finds the `keyword_argument` AST node named `name` inside `call`.
pub(super) fn find_kwarg_node<'t>(call: &Node<'t>, name: &str) -> Option<Node<'t>> {
    call.field("arguments")?.named_children().find(|n| {
        n.kind() == "keyword_argument" && n.field("name").is_some_and(|k| k.text() == name)
    })
}

/// Extracts the terminal identifier name of an `identifier` or `attribute` expression.
pub(super) fn leaf_name(node: &Node<'_>) -> Option<String> {
    match node.kind().as_ref() {
        "identifier" => Some(node.text().into_owned()),
        "attribute" => Some(node.field("attribute")?.text().into_owned()),
        _ => None,
    }
}

/// Extracts the leaf symbol name of a `call` node's callee.
pub(super) fn callee_leaf(call: &Node<'_>) -> Option<String> {
    leaf_name(&call.field("function")?)
}

/// Splits an `identifier` or `attribute` callee into `(optional receiver text, leaf name)`.
pub(super) fn split_callee(callee: &Node<'_>) -> Option<(Option<String>, String)> {
    match callee.kind().as_ref() {
        "attribute" => Some((
            Some(callee.field("object")?.text().into_owned()),
            callee.field("attribute")?.text().into_owned(),
        )),
        "identifier" => Some((None, callee.text().into_owned())),
        _ => None,
    }
}

/// Upserts keyword argument `name=value` into `call`.
pub(super) fn upsert_kwarg(
    call: &Node<'_>,
    source: &str,
    name: &str,
    value: &str,
) -> Option<Replacement> {
    if keyword_arg(call, name).is_some() {
        replace_kwarg_value(call, name, value)
    } else {
        insert_kwarg(call, source, name, value)
    }
}

/// Deletes `statement`'s full line, or replaces it with `pass` if it is the sole statement in a block.
pub(super) fn delete_statement_or_pass(statement: &Node<'_>, source: &str) -> Option<Replacement> {
    let parent = statement.parent()?;
    if parent.kind() == "block" {
        let count = parent
            .named_children()
            .filter(|child| child.kind() != "comment")
            .count();
        if count <= 1 {
            return Some(Replacement {
                range: statement.range(),
                text: "pass".to_owned(),
            });
        }
    }
    delete_full_line(statement, source)
}

/// Deletes the full source line containing `node` when nothing else shares the line except a comment.
pub(super) fn delete_full_line(node: &Node<'_>, source: &str) -> Option<Replacement> {
    let start = node.range().start;
    let end = node.range().end;
    let line_start = source[..start].rfind('\n').map_or(0, |pos| pos + 1);
    if !source[line_start..start]
        .bytes()
        .all(|byte| byte == b' ' || byte == b'\t')
    {
        return None;
    }
    let rest = &source[end..];
    if let Some(newline) = rest.find('\n') {
        let tail = &rest[..newline];
        if !tail.trim().is_empty() && !tail.trim_start().starts_with('#') {
            return None;
        }
        return Some(Replacement {
            range: line_start..end + newline + 1,
            text: String::new(),
        });
    }
    if !rest.trim().is_empty() && !rest.trim_start().starts_with('#') {
        return None;
    }
    let delete_start = line_start.saturating_sub(1);
    Some(Replacement {
        range: delete_start..source.len(),
        text: String::new(),
    })
}

/// Computes the byte range deleting the entire line(s) occupied by `stmt`.
pub(super) fn full_stmt_removal_range(source: &str, stmt: &Node<'_>) -> Option<Range<usize>> {
    let line_start = source[..stmt.range().start]
        .rfind('\n')
        .map_or(0, |pos| pos + 1);
    if !source[line_start..stmt.range().start]
        .bytes()
        .all(|b| matches!(b, b' ' | b'\t'))
    {
        return None;
    }
    let line_end = line_end_after(stmt, source)?;
    let end = if source.as_bytes().get(line_end) == Some(&b'\r')
        && source.as_bytes().get(line_end + 1) == Some(&b'\n')
    {
        line_end + 2
    } else if source.as_bytes().get(line_end) == Some(&b'\n') {
        line_end + 1
    } else {
        line_end
    };
    Some(line_start..end)
}

/// Deletes a contiguous slice `first..=last` of items from a delimited container such as `(...)` or `{...}`.
pub(super) fn delete_delimited_span(
    container: &Node<'_>,
    items: &[Node<'_>],
    first: usize,
    last: usize,
    source: &str,
) -> Option<Replacement> {
    let first_range = items.get(first)?.range();
    let last_range = items.get(last)?.range();
    let container_range = container.range();
    let close = container_range.end.checked_sub(1)?;
    if first == 0 && last + 1 == items.len() {
        let open = container_range.start.checked_add(1)?;
        if source[open..close].contains('#') {
            return None;
        }
        return Some(Replacement {
            range: open..close,
            text: String::new(),
        });
    }
    if let Some(next_item) = items.get(last + 1) {
        let next_start = next_item.range().start;
        if source[first_range.start..next_start].contains('#') {
            return None;
        }
        return Some(Replacement {
            range: first_range.start..next_start,
            text: String::new(),
        });
    }
    let prev_end = items.get(first.checked_sub(1)?)?.range().end;
    let between = &source[prev_end..first_range.start];
    if between.contains('#') || source[first_range.start..last_range.end].contains('#') {
        return None;
    }
    let comma = between.find(',')?;
    let tail = &source[last_range.end..close];
    let end = if let Some(trailing) = tail.find(',')
        && !tail[..trailing].contains('#')
    {
        last_range.end + trailing + 1
    } else {
        last_range.end
    };
    let start = if source[container_range].contains('\n') && tail.contains(',') {
        prev_end + comma + 1
    } else {
        prev_end + comma
    };
    Some(Replacement {
        range: start..end,
        text: String::new(),
    })
}

/// Finds the nearest earlier plain assignment `name = ...` visible before `statement` in the same scope.
pub(super) fn find_binding_in_scope<'t>(
    statement: &Node<'t>,
    name: &str,
) -> Option<(Node<'t>, Node<'t>)> {
    let mut current = statement.clone();
    loop {
        for earlier in current.prev_all() {
            if earlier.kind() == "comment" {
                continue;
            }
            if earlier.kind() == "expression_statement" {
                let matched_assign = earlier.named_children().next().filter(|assign| {
                    assign.kind() == "assignment"
                        && assign
                            .field("left")
                            .is_some_and(|left| is_identifier_named(&left, name))
                });
                if let Some(assign) = matched_assign {
                    return Some((earlier, assign));
                }
            }
            if earlier
                .dfs()
                .any(|node| is_identifier_named(&node, name) && is_bound(&node))
            {
                return None;
            }
        }
        let parent_block = current.parent()?;
        let owner = parent_block.parent()?;
        if matches!(
            owner.kind().as_ref(),
            "function_definition" | "class_definition" | "module"
        ) {
            return None;
        }
        current = statement_around(owner)?;
    }
}

/// Walks chained method calls back to the root constructor call whose leaf matches `predicate`.
pub(super) fn unwrap_chained_call<'t>(
    node: &Node<'t>,
    predicate: impl Fn(&str) -> bool,
) -> Option<Node<'t>> {
    let mut current = node.clone();
    loop {
        if current.kind() != "call" {
            return None;
        }
        if callee_leaf(&current).is_some_and(|leaf| predicate(&leaf)) {
            return Some(current);
        }
        let func = current.field("function")?;
        if func.kind() != "attribute" {
            return None;
        }
        current = func.field("object")?;
    }
}

/// Re-indents a multi-line snippet from `from_indent` to `to_indent`, keeping line 0 unindented.
pub(super) fn reindent_snippet(text: &str, from_indent: &str, to_indent: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (idx, line) in text.split('\n').enumerate() {
        if idx == 0 {
            out.push_str(line);
            continue;
        }
        out.push('\n');
        if line.trim().is_empty() {
            continue;
        }
        let stripped = line.strip_prefix(from_indent).unwrap_or(line);
        out.push_str(to_indent);
        out.push_str(stripped);
    }
    out
}

/// Indents every non-empty line of `text` by four spaces relative to its current text.
pub(super) fn indent_block_text(text: &str) -> String {
    text.split('\n')
        .map(|line| {
            if line.trim().is_empty() {
                String::new()
            } else {
                format!("    {line}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn is_attr_or_kwarg_name(ident: &Node<'_>) -> bool {
    let Some(parent) = ident.parent() else {
        return false;
    };
    match parent.kind().as_ref() {
        "attribute" => parent
            .field("attribute")
            .is_some_and(|attr| attr.node_id() == ident.node_id()),
        "keyword_argument" => parent
            .field("name")
            .is_some_and(|name| name.node_id() == ident.node_id()),
        _ => false,
    }
}

/// Checks whether `ident` stands in a non-variable position such as an attribute or keyword name.
pub(super) fn is_non_var_identifier(ident: &Node<'_>) -> bool {
    if is_attr_or_kwarg_name(ident) {
        return true;
    }
    let Some(parent) = ident.parent() else {
        return false;
    };
    parent.kind() == "dotted_name"
        && parent.parent().is_some_and(|grand| {
            matches!(
                grand.kind().as_ref(),
                "aliased_import" | "import_statement" | "import_from_statement"
            )
        })
        && !is_bound(ident)
}

/// Returns whether `node` lies inside an expression that evaluates conditionally or repeatedly inside `stmt`.
pub(super) fn inside_deferred_expr(node: &Node<'_>, stmt: &Node<'_>) -> bool {
    node.ancestors()
        .take_while(|ancestor| ancestor.range() != stmt.range())
        .any(|ancestor| {
            matches!(
                ancestor.kind().as_ref(),
                "lambda"
                    | "list_comprehension"
                    | "dictionary_comprehension"
                    | "set_comprehension"
                    | "generator_expression"
                    | "conditional_expression"
                    | "boolean_operator"
            )
        })
}

/// Returns the single non-comment statement in a `block`, or `None` if zero or multiple statements exist.
pub(super) fn single_body_stmt<'t>(body: &Node<'t>) -> Option<Node<'t>> {
    let mut stmts = body.named_children().filter(|n| n.kind() != "comment");
    let first = stmts.next()?;
    if stmts.next().is_some() {
        return None;
    }
    Some(first)
}

/// Returns the end byte offset of `node`'s line when trailing text is blank or a comment.
pub(super) fn line_end_after(node: &Node<'_>, source: &str) -> Option<usize> {
    let mut after = node.range().end;
    if source
        .get(..after)
        .is_some_and(|prefix| prefix.ends_with('\n'))
    {
        after = after.saturating_sub(1);
        if source
            .get(..after)
            .is_some_and(|prefix| prefix.ends_with('\r'))
        {
            after = after.saturating_sub(1);
        }
        return Some(after);
    }
    let tail = source.get(after..)?.split('\n').next()?;
    if !tail.trim().is_empty() && !tail.trim_start().starts_with('#') {
        return None;
    }
    Some(after + tail.len())
}

/// Returns the local import binding for `target`, falling back to `fallback` if not explicitly imported.
pub(super) fn module_alias(index: &FileIndex<'_>, target: &str, fallback: &str) -> String {
    for imp in &index.import_nodes {
        for node in imp.dfs() {
            if node.kind() == "identifier"
                && is_bound(&node)
                && import_binding(&node).is_some_and(|m| m == target)
            {
                return node.text().into_owned();
            }
        }
    }
    fallback.to_owned()
}

/// Resolves the local import alias for `module_name` (for example `cvxpy` -> `"cp"`).
pub(super) fn module_import_alias(index: &FileIndex<'_>, module_name: &str) -> Option<String> {
    for node in &index.import_nodes {
        match node.kind().as_ref() {
            "aliased_import" => {
                if node
                    .parent()
                    .is_some_and(|p| p.kind() == "import_statement")
                    && node.field("name").is_some_and(|n| n.text() == module_name)
                {
                    return Some(node.field("alias")?.text().into_owned());
                }
            }
            "import_statement" => {
                for child in node.named_children() {
                    if child.kind() == "dotted_name" && child.text() == module_name {
                        return Some(module_name.to_owned());
                    }
                }
            }
            _ => {}
        }
    }
    None
}

/// Checks whether `symbol` is directly imported via `from ... import ...` in the file.
pub(super) fn has_direct_import(index: &FileIndex<'_>, symbol: &str) -> bool {
    index.import_nodes.iter().any(|node| {
        if node.kind() != "import_from_statement" {
            return false;
        }
        node.named_children()
            .skip(1)
            .any(|child| match child.kind().as_ref() {
                "dotted_name" => child.text() == symbol,
                "aliased_import" => child.field("alias").is_some_and(|a| a.text() == symbol),
                _ => false,
            })
    })
}

/// Returns whether `loop_node` contains any control-flow escape or nested scope that blocks vectorization.
pub(super) fn loop_has_control_escape(loop_node: &Node<'_>) -> bool {
    loop_node.dfs().any(|n| {
        matches!(
            n.kind().as_ref(),
            "return_statement"
                | "yield"
                | "raise_statement"
                | "try_statement"
                | "function_definition"
                | "else_clause"
                | "await"
        )
    })
}

/// Whether `node` is a value-level identifier reference to `name` (not an attribute or kwarg key).
pub(super) fn is_identifier_use(node: &Node<'_>, name: &str) -> bool {
    is_identifier_named(node, name) && !is_attr_or_kwarg_name(node)
}

/// Counts value-level identifier references to `name` under `root`.
pub(super) fn count_identifier_uses(root: &Node<'_>, name: &str) -> usize {
    root.dfs().filter(|n| is_identifier_use(n, name)).count()
}

/// Returns non-attribute, non-kwarg-name identifier nodes matching `name` within `scope`.
pub(super) fn value_refs_in_scope<'t>(scope: &Node<'t>, name: &str) -> Vec<Node<'t>> {
    scope.dfs().filter(|n| is_identifier_use(n, name)).collect()
}

/// Checks whether `s` is a valid ASCII Python identifier and not a reserved keyword.
pub(super) fn is_valid_py_ident(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == '_') {
        return false;
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return false;
    }
    !matches!(
        s,
        "False"
            | "None"
            | "True"
            | "and"
            | "as"
            | "assert"
            | "async"
            | "await"
            | "break"
            | "class"
            | "continue"
            | "def"
            | "del"
            | "elif"
            | "else"
            | "except"
            | "finally"
            | "for"
            | "from"
            | "global"
            | "if"
            | "import"
            | "in"
            | "is"
            | "lambda"
            | "nonlocal"
            | "not"
            | "or"
            | "pass"
            | "raise"
            | "return"
            | "try"
            | "while"
            | "with"
            | "yield"
    )
}

/// Replaces every value-level identifier occurrence of `from` in `node` with `to`.
pub(super) fn substitute_identifier(node: &Node<'_>, source: &str, from: &str, to: &str) -> String {
    let mut edits: Vec<(Range<usize>, String)> = node
        .dfs()
        .filter(|n| is_identifier_use(n, from))
        .map(|n| (n.range(), to.to_owned()))
        .collect();
    edits.sort_by_key(|(r, _)| (r.start, r.end));
    replace_ranges(source, node.range(), &edits)
}

/// Rewrites a string literal's file extension when it ends with one of `exts`.
pub(super) fn replace_literal_ext(node: &Node<'_>, exts: &[&str], new_ext: &str) -> Option<String> {
    let raw = python_string_literal(node)?;
    for ext in exts {
        if let Some(stem) = raw.strip_suffix(ext) {
            let full = node.text();
            let quote = full.chars().next()?;
            return Some(format!("{quote}{stem}{new_ext}{quote}"));
        }
    }
    None
}

/// Formats trailing positional and keyword arguments prefixed with `", "` when non-empty.
pub(super) fn format_pos_and_kwargs(pos: &[Node<'_>], kw: &[(String, Node<'_>)]) -> String {
    let mut parts: Vec<String> = pos.iter().map(|n| n.text().into_owned()).collect();
    parts.extend(kw.iter().map(|(k, v)| format!("{k}={}", v.text())));
    if parts.is_empty() {
        String::new()
    } else {
        format!(", {}", parts.join(", "))
    }
}

/// Extracts `(left, right)` from an `expression_statement` wrapping an `assignment`.
pub(super) fn split_assign_stmt<'t>(stmt: &Node<'t>) -> Option<(Node<'t>, Node<'t>)> {
    if stmt.kind() != "expression_statement" {
        return None;
    }
    let assign = stmt.named_children().next()?;
    if assign.kind() != "assignment" {
        return None;
    }
    Some((assign.field("left")?, assign.field("right")?))
}

/// Finds the nearest preceding sibling assignment `var = rhs` in the same block.
pub(super) fn find_preceding_assign<'t>(
    stmt: &Node<'t>,
    var: &str,
) -> Option<(Node<'t>, Node<'t>)> {
    for prev in stmt.prev_all() {
        if let Some((left, right)) = split_assign_stmt(&prev)
            && left.kind() == "identifier"
            && left.text() == var
        {
            return Some((prev, right));
        }
    }
    None
}

/// Collects simple identifier targets from an assignment LHS (`a`, `a, b`, `(a, b)`).
pub(super) fn unpack_target_names(node: &Node<'_>) -> Option<Vec<String>> {
    match node.kind().as_ref() {
        "identifier" => Some(vec![node.text().into_owned()]),
        "pattern_list" | "tuple_pattern" | "list_pattern" => {
            let mut names = Vec::new();
            for child in non_comment_children(node) {
                if child.kind() != "identifier" {
                    return None;
                }
                names.push(child.text().into_owned());
            }
            (!names.is_empty()).then_some(names)
        }
        _ => None,
    }
}

/// Checks whether a statement initializes `var` to an empty list (`[]` or `list()`).
pub(super) fn is_empty_list_init(stmt: &Node<'_>, var: &str) -> bool {
    let Some((left, right)) = split_assign_stmt(stmt) else {
        return false;
    };
    if left.kind() != "identifier" || left.text() != var {
        return false;
    }
    (right.kind() == "list" && right.named_children().next().is_none()) || right.text() == "list()"
}

/// Returns the immediately preceding non-comment sibling statement.
pub(super) fn prev_stmt<'t>(node: &Node<'t>) -> Option<Node<'t>> {
    node.prev_all().find(|n| n.kind() != "comment")
}

/// Returns non-comment statements inside a `block` node.
pub(super) fn block_stmts<'t>(block: &Node<'t>) -> Vec<Node<'t>> {
    non_comment_children(block)
}

/// Returns subscript indices of a `subscript` node (`a[i]` -> `[i]`, `a[:, j]` -> `[:, j]`).
pub(super) fn subscript_indices<'t>(sub: &Node<'t>) -> Vec<Node<'t>> {
    sub.named_children()
        .filter(|n| n.kind() != "comment")
        .skip(1)
        .collect()
}

/// Extracts `(start_expr, count_expr)` from a step-1 `range(...)` call.
pub(super) fn parse_step1_range(call: &Node<'_>) -> Option<(String, String)> {
    if call.kind() != "call" || leaf_name(&call.field("function")?)? != "range" {
        return None;
    }
    let (pos, kwargs) = split_call_args(call)?;
    if !kwargs.is_empty() {
        return None;
    }
    match pos.as_slice() {
        [stop] => Some(("0".to_owned(), stop.text().into_owned())),
        [start, stop] => Some((start.text().into_owned(), range_span_expr(start, stop))),
        [start, stop, stride] if stride.kind() == "integer" && stride.text() == "1" => {
            Some((start.text().into_owned(), range_span_expr(start, stop)))
        }
        _ => None,
    }
}

fn range_span_expr(start: &Node<'_>, stop: &Node<'_>) -> String {
    let s = stop.text();
    let a = start.text();
    let a_simple = matches!(start.kind().as_ref(), "identifier" | "integer");
    let s_simple = matches!(stop.kind().as_ref(), "identifier" | "integer" | "call");
    if s_simple && a_simple {
        format!("{s} - {a}")
    } else if s_simple {
        format!("{s} - ({a})")
    } else if a_simple {
        format!("({s}) - {a}")
    } else {
        format!("({s}) - ({a})")
    }
}

/// Extracts `(accumulator_ident, appended_arg)` from `acc.append(expr)`.
pub(super) fn parse_append_call<'t>(call: &Node<'t>) -> Option<(String, Node<'t>)> {
    if call.kind() != "call" {
        return None;
    }
    let func = call.field("function")?;
    if func.kind() != "attribute" || func.field("attribute")?.text() != "append" {
        return None;
    }
    let obj = func.field("object")?;
    if obj.kind() != "identifier" {
        return None;
    }
    let (pos, kwargs) = split_call_args(call)?;
    if pos.len() != 1 || !kwargs.is_empty() {
        return None;
    }
    Some((obj.text().into_owned(), pos[0].clone()))
}

fn exported_in_dunder_all(module: &Node<'_>, name: &str) -> bool {
    module.named_children().any(|stmt| {
        stmt.kind() == "expression_statement"
            && stmt.named_children().next().is_some_and(|assign| {
                assign.kind() == "assignment"
                    && assign
                        .field("left")
                        .is_some_and(|left| is_identifier_named(&left, "__all__"))
                    && assign.field("right").is_some_and(|rhs| {
                        rhs.dfs()
                            .any(|node| python_string_literal(&node).as_deref() == Some(name))
                    })
            })
    })
}

fn has_name_collision(
    target_name: &str,
    scope_range: &Range<usize>,
    alias_range: &Range<usize>,
    index: &FileIndex<'_>,
) -> bool {
    index.occurrences(target_name).iter().any(|occ| {
        let range = occ.range();
        range.start >= scope_range.start
            && range.end <= scope_range.end
            && !(range.start >= alias_range.start && range.end <= alias_range.end)
            && !is_non_var_identifier(occ)
    })
}

/// Renames an import alias binding and every non-shadowed reference to it within its scope.
pub(super) fn rename_import_alias(
    import_stmt: &Node<'_>,
    alias_node: &Node<'_>,
    target_name: &str,
    alias_range: Range<usize>,
    alias_replacement: &str,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    let parent = import_stmt.parent()?;
    let scope = if parent.kind() == "module" {
        parent
    } else if parent.kind() == "block"
        && let Some(owner) = parent.parent()
        && owner.kind() == "function_definition"
    {
        owner
    } else {
        return None;
    };
    if scope.dfs().any(|node| node.kind() == "wildcard_import") {
        return None;
    }
    scope_allows_rewrite(&scope)?;
    let old_name = alias_node.text().into_owned();
    let scope_range = scope.range();
    if (scope.kind() == "module" && exported_in_dunder_all(&scope, &old_name))
        || has_name_collision(target_name, &scope_range, &alias_range, index)
    {
        return None;
    }
    let mut edits = vec![Replacement {
        range: alias_range,
        text: alias_replacement.to_owned(),
    }];
    for occ in index.occurrences(&old_name) {
        let range = occ.range();
        if range.start < scope_range.start
            || range.end > scope_range.end
            || range == alias_node.range()
            || is_non_var_identifier(occ)
        {
            continue;
        }
        if imported_at(occ, alias_node) {
            edits.push(Replacement {
                range,
                text: target_name.to_owned(),
            });
            continue;
        }
        let in_nested_scope = occ
            .ancestors()
            .take_while(|anc| anc.range() != scope_range)
            .any(|anc| {
                matches!(
                    anc.kind().as_ref(),
                    "function_definition"
                        | "class_definition"
                        | "lambda"
                        | "list_comprehension"
                        | "dictionary_comprehension"
                        | "set_comprehension"
                        | "generator_expression"
                )
            });
        if !in_nested_scope {
            return None;
        }
    }
    validate_edits(edits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syntax::parse;

    fn apply_edits(source: &str, edits: Vec<Replacement>) -> String {
        let sorted = validate_edits(edits).expect("valid non-overlapping edits");
        let refs: Vec<&Replacement> = sorted.iter().collect();
        crate::text_edit::splice(source, &refs)
    }

    fn find_stmt_by_text<'t>(root: &'t crate::syntax::Root, text: &str) -> Node<'t> {
        root.root()
            .dfs()
            .find(|n| {
                matches!(n.kind().as_ref(), "expression_statement" | "for_statement")
                    && n.text() == text
            })
            .unwrap_or_else(|| panic!("statement not found: {text}"))
    }

    #[test]
    fn full_stmt_removal_range_handles_own_line_and_rejects_same_line_neighbors() {
        let own_line = "def f():\n    a = 1  # keep\n    b = 2\n";
        let root = parse(own_line);
        let stmt = find_stmt_by_text(&root, "a = 1");
        let range = full_stmt_removal_range(own_line, &stmt).expect("own line removable");
        let mut after = own_line.to_owned();
        after.replace_range(range, "");
        assert_eq!(after, "def f():\n    b = 2\n");

        let crlf = "def f():\r\n    a = 1\r\n    b = 2\r\n";
        let root = parse(crlf);
        let stmt = find_stmt_by_text(&root, "a = 1");
        let range = full_stmt_removal_range(crlf, &stmt).expect("crlf line removable");
        let mut after = crlf.to_owned();
        after.replace_range(range, "");
        assert_eq!(after, "def f():\r\n    b = 2\r\n");

        let before_neighbor =
            "def f():\n    total += 1; rng = np.random.default_rng()\n    return rng\n";
        let root = parse(before_neighbor);
        let stmt = find_stmt_by_text(&root, "rng = np.random.default_rng()");
        assert_eq!(full_stmt_removal_range(before_neighbor, &stmt), None);

        let after_neighbor =
            "def f():\n    rng = np.random.default_rng(); total += 1\n    return rng\n";
        let root = parse(after_neighbor);
        let stmt = find_stmt_by_text(&root, "rng = np.random.default_rng()");
        assert_eq!(full_stmt_removal_range(after_neighbor, &stmt), None);

        let trailing_semi = "def f():\n    a = 1;\n    b = 2\n";
        let root = parse(trailing_semi);
        let stmt = find_stmt_by_text(&root, "a = 1");
        assert_eq!(full_stmt_removal_range(trailing_semi, &stmt), None);

        let multiline_before = "def f():\n    x = 1; a = (\n        2\n    )\n    return a\n";
        let root = parse(multiline_before);
        let stmt = find_stmt_by_text(&root, "a = (\n        2\n    )");
        assert_eq!(full_stmt_removal_range(multiline_before, &stmt), None);

        let multiline_after = "def f():\n    a = (\n        2\n    ); y = 3\n    return a\n";
        let root = parse(multiline_after);
        let stmt = find_stmt_by_text(&root, "a = (\n        2\n    )");
        assert_eq!(full_stmt_removal_range(multiline_after, &stmt), None);
    }

    #[test]
    fn delete_full_line_rejects_same_line_neighbors() {
        let before_neighbor = "x = 1; y = 2\n";
        let root = parse(before_neighbor);
        let stmt = find_stmt_by_text(&root, "y = 2");
        assert!(delete_full_line(&stmt, before_neighbor).is_none());

        let after_neighbor = "x = 1; y = 2\n";
        let root = parse(after_neighbor);
        let stmt = find_stmt_by_text(&root, "x = 1");
        assert!(delete_full_line(&stmt, after_neighbor).is_none());
    }

    #[test]
    fn numpy_rng_in_loop_preserves_same_line_neighbors() {
        let with_before = "import numpy as np\ndef f(n):\n    total = 0\n    out = np.empty(n)\n    for i in range(n):\n        total += 1; rng = np.random.default_rng()\n        out[i] = rng.normal()\n    return total, out\n";
        let root = parse(with_before);
        let index = FileIndex::new(&root);
        let call = root
            .root()
            .find("np.random.default_rng()")
            .expect("call match");
        assert!(super::super::array_fixes::numpy_rng_in_loop(&call, with_before, &index).is_none());

        let with_after = "import numpy as np\ndef f(n):\n    total = 0\n    out = np.empty(n)\n    for i in range(n):\n        rng = np.random.default_rng(); total += 1\n        out[i] = rng.normal()\n    return total, out\n";
        let root = parse(with_after);
        let index = FileIndex::new(&root);
        let call = root
            .root()
            .find("np.random.default_rng()")
            .expect("call match");
        assert!(super::super::array_fixes::numpy_rng_in_loop(&call, with_after, &index).is_none());

        let own_line = "import numpy as np\ndef f(n):\n    out = np.empty(n)\n    for i in range(n):\n        rng = np.random.default_rng()\n        out[i] = rng.normal()\n    return out\n";
        let root = parse(own_line);
        let index = FileIndex::new(&root);
        let call = root
            .root()
            .find("np.random.default_rng()")
            .expect("call match");
        let edits = super::super::array_fixes::numpy_rng_in_loop(&call, own_line, &index)
            .expect("own-line rng hoist");
        let rewritten = apply_edits(own_line, edits);
        assert_eq!(
            rewritten,
            "import numpy as np\ndef f(n):\n    out = np.empty(n)\n    rng = np.random.default_rng()\n    for i in range(n):\n        out[i] = rng.normal()\n    return out\n"
        );
    }

    #[test]
    fn pandas_assign_echo_keywords_preserves_same_line_neighbors() {
        let with_before = "import pandas as pd\ndef f(df, x):\n    x = 1; a = x + 1\n    b = x + 2\n    c = x + 3\n    return df.assign(a=a, b=b, c=c)\n";
        let root = parse(with_before);
        let call = root
            .root()
            .find("df.assign(a=a, b=b, c=c)")
            .expect("assign match");
        assert!(
            super::super::pandas_fixes::pandas_assign_echo_keywords(&call, with_before).is_none()
        );

        let shared_pair = "import pandas as pd\ndef f(df, x):\n    a = x + 1; b = x + 2\n    c = x + 3\n    return df.assign(a=a, b=b, c=c)\n";
        let root = parse(shared_pair);
        let call = root
            .root()
            .find("df.assign(a=a, b=b, c=c)")
            .expect("assign match");
        assert!(
            super::super::pandas_fixes::pandas_assign_echo_keywords(&call, shared_pair).is_none()
        );

        let with_after = "import pandas as pd\ndef f(df, x):\n    a = x + 1; y = 2\n    b = x + 2\n    c = x + 3\n    return df.assign(a=a, b=b, c=c)\n";
        let root = parse(with_after);
        let call = root
            .root()
            .find("df.assign(a=a, b=b, c=c)")
            .expect("assign match");
        let edits = super::super::pandas_fixes::pandas_assign_echo_keywords(&call, with_after)
            .expect("unrelated trailing stmt keeps a untouched");
        let rewritten = apply_edits(with_after, edits);
        assert_eq!(
            rewritten,
            "import pandas as pd\ndef f(df, x):\n    a = x + 1; y = 2\n    return df.assign(a=a, b=x + 2, c=x + 3)\n"
        );

        let own_line = "import pandas as pd\ndef f(df, x):\n    a = x + 1\n    b = x + 2\n    c = x + 3\n    return df.assign(a=a, b=b, c=c)\n";
        let root = parse(own_line);
        let call = root
            .root()
            .find("df.assign(a=a, b=b, c=c)")
            .expect("assign match");
        let edits = super::super::pandas_fixes::pandas_assign_echo_keywords(&call, own_line)
            .expect("own-line assign inline");
        let rewritten = apply_edits(own_line, edits);
        assert_eq!(
            rewritten,
            "import pandas as pd\ndef f(df, x):\n    return df.assign(a=x + 1, b=x + 2, c=x + 3)\n"
        );
    }

    #[test]
    fn pandas_column_loop_to_long_preserves_same_line_neighbors() {
        let with_before = "import pandas as pd\ndef f(df):\n    x = 1; parts = []\n    for c in ['a', 'b']:\n        parts.append(pd.DataFrame({'col': c, 'val': df[c]}))\n    return pd.concat(parts, ignore_index=True)\n";
        let root = parse(with_before);
        let loop_match = root
            .root()
            .find("for c in ['a', 'b']:\n        parts.append(pd.DataFrame({'col': c, 'val': df[c]}))")
            .expect("loop match");
        assert!(
            super::super::pandas_fixes::pandas_column_loop_to_long(&loop_match, with_before)
                .is_none()
        );

        let comp_same_line_after = "import pandas as pd\ndef f(df):\n    parts = [pd.DataFrame({'col': c, 'val': df[c]}) for c in ['a', 'b']]; out = pd.concat(parts, ignore_index=True)\n    return out\n";
        let root = parse(comp_same_line_after);
        let comp_match = root
            .root()
            .find("[pd.DataFrame({'col': c, 'val': df[c]}) for c in ['a', 'b']]")
            .expect("comp match");
        assert!(
            super::super::pandas_fixes::pandas_column_loop_to_long(
                &comp_match,
                comp_same_line_after
            )
            .is_none()
        );
    }

    #[test]
    fn call_args_and_split_call_args_preserve_comment_and_generator_policies() {
        let commented = "f(\n    a,\n    # note\n    b=1,\n)\n";
        let root = parse(commented);
        let call = root
            .root()
            .dfs()
            .find(|n| n.kind() == "call")
            .expect("call node");
        assert!(call_args(&call).is_none());
        let (pos, kw) = split_call_args(&call).expect("split_call_args skips comments");
        assert_eq!(pos.len(), 1);
        assert_eq!(kw.len(), 1);
        assert_eq!(kw[0].0, "b");

        let generator_call = "sum(x for x in xs)\n";
        let root = parse(generator_call);
        let call = root
            .root()
            .dfs()
            .find(|n| n.kind() == "call")
            .expect("call node");
        assert!(call_args(&call).is_some());
        assert!(split_call_args(&call).is_none());
    }

    #[test]
    fn identifier_role_helpers_keep_dotted_import_distinction() {
        let src = "import pkg.foo as bar\nx = obj.foo + f(foo=foo)\n";
        let root = parse(src);
        let foos: Vec<Node<'_>> = root
            .root()
            .dfs()
            .filter(|n| n.kind() == "identifier" && n.text() == "foo")
            .collect();
        assert_eq!(foos.len(), 4);
        assert!(is_non_var_identifier(&foos[0]));
        assert!(is_identifier_use(&foos[0], "foo"));
        assert!(is_non_var_identifier(&foos[1]));
        assert!(!is_identifier_use(&foos[1], "foo"));
        assert!(is_non_var_identifier(&foos[2]));
        assert!(!is_identifier_use(&foos[2], "foo"));
        assert!(!is_non_var_identifier(&foos[3]));
        assert!(is_identifier_use(&foos[3], "foo"));
    }

    #[test]
    fn insert_parameter_handles_empty_trailing_comma_and_typed_kwargs() {
        for (src, decl, expected) in [
            (
                "def f():\n    pass\n",
                "random_state=None",
                "def f(random_state=None):\n    pass\n",
            ),
            (
                "def f(a,):\n    pass\n",
                "random_state=None",
                "def f(a, random_state=None):\n    pass\n",
            ),
            (
                "def f(a, **kwargs):\n    pass\n",
                "random_state=None",
                "def f(a, random_state=None, **kwargs):\n    pass\n",
            ),
            (
                "def f(a, **kwargs: object):\n    pass\n",
                "random_state=None",
                "def f(a, random_state=None, **kwargs: object):\n    pass\n",
            ),
        ] {
            let root = parse(src);
            let func = root
                .root()
                .dfs()
                .find(|n| n.kind() == "function_definition")
                .expect("def");
            let edit =
                super::super::rng_migrate::insert_parameter(&func, src, decl).expect("insert edit");
            assert_eq!(apply_edits(src, vec![edit]), expected);
        }
    }

    #[test]
    fn shap_linear_masker_and_wrap_prefit_preserve_rewrites() {
        let shap_kw =
            "shap.LinearExplainer(model, masker=X, feature_perturbation='interventional')\n";
        let root = parse(shap_kw);
        let call = root
            .root()
            .dfs()
            .find(|n| n.kind() == "call")
            .expect("call");
        let edits = super::super::ml_fixes::shap_linear_masker(&call, shap_kw).expect("shap edits");
        assert_eq!(
            apply_edits(shap_kw, edits),
            "shap.LinearExplainer(model, masker=shap.maskers.Independent(X))\n"
        );

        let shap_pos = "shap.LinearExplainer(model, X, feature_dependence='independent')\n";
        let root = parse(shap_pos);
        let call = root
            .root()
            .dfs()
            .find(|n| n.kind() == "call")
            .expect("call");
        let edits =
            super::super::ml_fixes::shap_linear_masker(&call, shap_pos).expect("shap pos edits");
        assert_eq!(
            apply_edits(shap_pos, edits),
            "shap.LinearExplainer(model, shap.maskers.Independent(X))\n"
        );

        let shap_splat =
            "shap.LinearExplainer(model, *args, feature_perturbation='interventional')\n";
        let root = parse(shap_splat);
        let call = root
            .root()
            .dfs()
            .find(|n| n.kind() == "call")
            .expect("call");
        assert!(super::super::ml_fixes::shap_linear_masker(&call, shap_splat).is_none());

        let cv_src = "cross_val_score(clf, scaler.fit_transform(X), y)\n";
        let root = parse(cv_src);
        let inner = root
            .root()
            .find("scaler.fit_transform(X)")
            .expect("inner call");
        let edits =
            super::super::ml_fixes::wrap_prefit_in_pipeline(&inner, cv_src).expect("cv edits");
        assert_eq!(
            apply_edits(cv_src, edits),
            "cross_val_score(make_pipeline(scaler, clf), X, y)\n"
        );
    }
}
