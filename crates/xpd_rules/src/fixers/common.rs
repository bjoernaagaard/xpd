//! Shared [`PyNode`] inspection and edit helpers for structural fixers.

use std::ops::Range;

use xpd_fix::Edit;
use xpd_fix::build::StmtEditor;
use xpd_fix::edit::{delete, line_start, range_of, replace};
use xpd_fix::scope::accepts_new_names;
use xpd_python::query::{is_bound, is_label, is_parameter_name, python_string_literal};
use xpd_python::{PyNode, SynField, SynKind};

/// Positional and keyword arguments extracted from a Python call expression.
pub(crate) type SplitArgs<'t> = (Vec<PyNode<'t>>, Vec<(&'t str, PyNode<'t>)>);

/// Sorts edits in source order and rejects empty or overlapping edit sets.
pub(crate) fn validate_edits(mut edits: Vec<Edit>) -> Option<Vec<Edit>> {
    if edits.is_empty() {
        return None;
    }
    edits.sort_by_key(|edit| {
        let range = range_of(edit);
        (range.start, range.end)
    });
    if edits
        .windows(2)
        .any(|pair| range_of(&pair[0]).end > range_of(&pair[1]).start)
    {
        return None;
    }
    Some(edits)
}

/// Returns all named children of `node` except comments.
pub(crate) fn non_comment_children(node: PyNode<'_>) -> Vec<PyNode<'_>> {
    node.named_children()
        .filter(|child| child.kind() != SynKind::Comment)
        .collect()
}

/// Returns leading positional arguments before keywords or splats.
pub(crate) fn positional_args<'t>(items: &[PyNode<'t>]) -> Vec<PyNode<'t>> {
    items
        .iter()
        .copied()
        .take_while(|node| {
            !matches!(
                node.kind(),
                SynKind::KeywordArgument | SynKind::ListSplat | SynKind::DictionarySplat
            )
        })
        .collect()
}

/// Returns all non-comment named children of `call`'s argument list.
pub(crate) fn call_arg_nodes(call: PyNode<'_>) -> Option<Vec<PyNode<'_>>> {
    let args = call.field(SynField::Arguments)?;
    if args.kind() != SynKind::ArgumentList {
        return None;
    }
    Some(non_comment_children(args))
}

/// Splits call arguments into positional arguments and `(name, value)` pairs, skipping comments
/// and rejecting splats.
pub(crate) fn split_call_args(call: PyNode<'_>) -> Option<SplitArgs<'_>> {
    let mut positional = Vec::new();
    let mut kwargs = Vec::new();
    for item in call_arg_nodes(call)? {
        match item.kind() {
            SynKind::ListSplat | SynKind::DictionarySplat => return None,
            SynKind::KeywordArgument => {
                let name = item.field(SynField::Name)?.text();
                let value = item.field(SynField::Value)?;
                kwargs.push((name, value));
            }
            _ => positional.push(item),
        }
    }
    Some((positional, kwargs))
}

/// Finds a keyword argument value by name in a parsed keyword argument list.
pub(crate) fn find_kw<'t>(kw: &[(&str, PyNode<'t>)], name: &str) -> Option<PyNode<'t>> {
    kw.iter().find(|(k, _)| *k == name).map(|(_, v)| *v)
}

/// Finds the `keyword_argument` node named `name` inside `call`.
pub(crate) fn find_kwarg_node<'t>(call: PyNode<'t>, name: &str) -> Option<PyNode<'t>> {
    call.field(SynField::Arguments)?.named_children().find(|n| {
        n.kind() == SynKind::KeywordArgument
            && n.field(SynField::Name).is_some_and(|k| k.text() == name)
    })
}

/// Extracts the terminal identifier name of an `identifier` or `attribute` expression.
pub(crate) fn leaf_name(node: PyNode<'_>) -> Option<&str> {
    match node.kind() {
        SynKind::Identifier => Some(node.text()),
        SynKind::Attribute => Some(node.field(SynField::Attribute)?.text()),
        _ => None,
    }
}

/// Extracts the leaf symbol name of a `call` node's callee.
pub(crate) fn callee_leaf(call: PyNode<'_>) -> Option<&str> {
    leaf_name(call.field(SynField::Function)?)
}

/// Whether `node` is an identifier with text `name`.
pub(crate) fn is_identifier_named(node: PyNode<'_>, name: &str) -> bool {
    node.kind() == SynKind::Identifier && node.text() == name
}

/// The statement of a block or module holding `node`.
pub(crate) fn statement_around(node: PyNode<'_>) -> Option<PyNode<'_>> {
    StmtEditor::around(node).map(StmtEditor::statement)
}

/// Deletes `statement`'s full line, or replaces it with `pass` if it is the sole statement in a
/// block.
pub(crate) fn delete_statement_or_pass(statement: PyNode<'_>) -> Option<Edit> {
    let parent = statement.parent()?;
    if parent.kind() == SynKind::Block {
        let count = parent
            .named_children()
            .filter(|child| child.kind() != SynKind::Comment)
            .count();
        if count <= 1 {
            return Some(replace(statement.range(), "pass"));
        }
    }
    delete_full_line(statement)
}

/// Deletes the full source line containing `node` when nothing else shares the line except a
/// comment.
pub(crate) fn delete_full_line(node: PyNode<'_>) -> Option<Edit> {
    let source = node.source();
    let range = node.range();
    let start = line_start(source, range.start);
    if !source[start..range.start]
        .bytes()
        .all(|byte| byte == b' ' || byte == b'\t')
    {
        return None;
    }
    let rest = &source[range.end..];
    if let Some(newline) = rest.find('\n') {
        let tail = &rest[..newline];
        if !tail.trim().is_empty() && !tail.trim_start().starts_with('#') {
            return None;
        }
        return Some(delete(start..range.end + newline + 1));
    }
    if !rest.trim().is_empty() && !rest.trim_start().starts_with('#') {
        return None;
    }
    let delete_start = start.saturating_sub(1);
    Some(delete(delete_start..source.len()))
}

/// Returns the end byte offset of `node`'s line when trailing text is blank or a comment.
fn line_end_after(node: PyNode<'_>) -> Option<usize> {
    let source = node.source();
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

/// Computes the byte range deleting the entire line(s) occupied by `stmt`.
pub(crate) fn full_stmt_removal_range(stmt: PyNode<'_>) -> Option<Range<usize>> {
    let source = stmt.source();
    let start = line_start(source, stmt.range().start);
    if !source[start..stmt.range().start]
        .bytes()
        .all(|byte| matches!(byte, b' ' | b'\t'))
    {
        return None;
    }
    let line_end = line_end_after(stmt)?;
    let end = if source.as_bytes().get(line_end) == Some(&b'\r')
        && source.as_bytes().get(line_end + 1) == Some(&b'\n')
    {
        line_end + 2
    } else if source.as_bytes().get(line_end) == Some(&b'\n') {
        line_end + 1
    } else {
        line_end
    };
    Some(start..end)
}

/// Returns whether `node` lies inside an expression that evaluates conditionally or repeatedly
/// inside `stmt`.
pub(crate) fn inside_deferred_expr(node: PyNode<'_>, stmt: PyNode<'_>) -> bool {
    node.ancestors()
        .take_while(|ancestor| ancestor.range() != stmt.range())
        .any(|ancestor| {
            matches!(
                ancestor.kind(),
                SynKind::Lambda
                    | SynKind::ListComprehension
                    | SynKind::DictionaryComprehension
                    | SynKind::SetComprehension
                    | SynKind::GeneratorExpression
                    | SynKind::ConditionalExpression
                    | SynKind::BooleanOperator
            )
        })
}

/// Extracts `(left, right)` from an `expression_statement` wrapping an `assignment`.
pub(crate) fn split_assign_stmt(stmt: PyNode<'_>) -> Option<(PyNode<'_>, PyNode<'_>)> {
    if stmt.kind() != SynKind::ExpressionStatement {
        return None;
    }
    let assign = stmt.named_children().next()?;
    if assign.kind() != SynKind::Assignment {
        return None;
    }
    Some((
        assign.field(SynField::Left)?,
        assign.field(SynField::Right)?,
    ))
}

/// Finds the nearest earlier plain assignment `name = ...` visible before `statement` in the same
/// scope.
pub(crate) fn find_binding_in_scope<'t>(
    statement: PyNode<'t>,
    name: &str,
) -> Option<(PyNode<'t>, PyNode<'t>)> {
    let mut current = statement;
    loop {
        for earlier in current.prev_all() {
            if !earlier.is_named() || earlier.kind() == SynKind::Comment {
                continue;
            }
            if earlier.kind() == SynKind::ExpressionStatement {
                let matched_assign = earlier.named_children().next().filter(|assign| {
                    assign.kind() == SynKind::Assignment
                        && assign
                            .field(SynField::Left)
                            .is_some_and(|left| is_identifier_named(left, name))
                });
                if let Some(assign) = matched_assign {
                    return Some((earlier, assign));
                }
            }
            if earlier
                .dfs()
                .any(|node| is_identifier_named(node, name) && is_bound(node))
            {
                return None;
            }
        }
        let parent_block = current.parent()?;
        let owner = parent_block.parent()?;
        if matches!(
            owner.kind(),
            SynKind::FunctionDefinition | SynKind::ClassDefinition | SynKind::Module
        ) {
            return None;
        }
        current = statement_around(owner)?;
    }
}

/// Checks whether a statement initializes `var` to an empty list (`[]` or `list()`).
pub(crate) fn is_empty_list_init(stmt: PyNode<'_>, var: &str) -> bool {
    let Some((left, right)) = split_assign_stmt(stmt) else {
        return false;
    };
    if !is_identifier_named(left, var) {
        return false;
    }
    (right.kind() == SynKind::List && right.named_children().next().is_none())
        || right.text() == "list()"
}

/// Returns the immediately preceding non-comment named sibling statement.
pub(crate) fn prev_stmt(node: PyNode<'_>) -> Option<PyNode<'_>> {
    node.prev_all()
        .find(|n| n.is_named() && n.kind() != SynKind::Comment)
}

/// Returns non-comment statements inside a `block` node.
pub(crate) fn block_stmts(block: PyNode<'_>) -> Vec<PyNode<'_>> {
    non_comment_children(block)
}

/// Extracts `(start_expr, count_expr)` from a step-1 `range(...)` call.
pub(crate) fn parse_step1_range(call: PyNode<'_>) -> Option<(String, String)> {
    if call.kind() != SynKind::Call || leaf_name(call.field(SynField::Function)?)? != "range" {
        return None;
    }
    let (pos, kwargs) = split_call_args(call)?;
    if !kwargs.is_empty() {
        return None;
    }
    match pos.as_slice() {
        [stop] => Some(("0".to_owned(), stop.text().to_owned())),
        [start, stop] => Some((start.text().to_owned(), range_span_expr(*start, *stop))),
        [start, stop, stride] if stride.kind() == SynKind::Integer && stride.text() == "1" => {
            Some((start.text().to_owned(), range_span_expr(*start, *stop)))
        }
        _ => None,
    }
}

fn range_span_expr(start: PyNode<'_>, stop: PyNode<'_>) -> String {
    let s = stop.text();
    let a = start.text();
    let a_simple = matches!(start.kind(), SynKind::Identifier | SynKind::Integer);
    let s_simple = matches!(
        stop.kind(),
        SynKind::Identifier | SynKind::Integer | SynKind::Call
    );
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
pub(crate) fn parse_append_call(call: PyNode<'_>) -> Option<(&str, PyNode<'_>)> {
    if call.kind() != SynKind::Call {
        return None;
    }
    let func = call.field(SynField::Function)?;
    if func.kind() != SynKind::Attribute || func.field(SynField::Attribute)?.text() != "append" {
        return None;
    }
    let obj = func.field(SynField::Object)?;
    if obj.kind() != SynKind::Identifier {
        return None;
    }
    let (pos, kwargs) = split_call_args(call)?;
    if pos.len() != 1 || !kwargs.is_empty() {
        return None;
    }
    Some((obj.text(), pos[0]))
}

/// Copies `source[range]` with `edits` (sorted in source order) applied inside it.
pub(crate) fn replace_ranges(
    source: &str,
    range: Range<usize>,
    edits: &[(Range<usize>, String)],
) -> String {
    let mut text = source[range.clone()].to_owned();
    for (part, replacement) in edits.iter().rev() {
        text.replace_range(
            part.start - range.start..part.end - range.start,
            replacement,
        );
    }
    text
}

/// Checks whether `ident` stands in a non-variable position such as an attribute, keyword name,
/// or non-bound module path segment in an import.
pub(crate) fn is_non_var_identifier(ident: PyNode<'_>) -> bool {
    if is_label(ident) {
        return true;
    }
    let Some(parent) = ident.parent() else {
        return false;
    };
    parent.kind() == SynKind::DottedName
        && parent.parent().is_some_and(|grand| {
            matches!(
                grand.kind(),
                SynKind::AliasedImport | SynKind::ImportStatement | SynKind::ImportFromStatement
            )
        })
        && !is_bound(ident)
}

/// The module or member an import binds to this identifier, including `from` imports.
pub(crate) fn import_binding(bound: PyNode<'_>) -> Option<String> {
    let item = bound.parent()?;
    let (name, import, aliased) = match item.kind() {
        SynKind::AliasedImport if bound.is_field(SynField::Alias) => {
            (item.field(SynField::Name)?, item.parent()?, true)
        }
        SynKind::DottedName if item.child(0) == Some(bound) => (item, item.parent()?, false),
        _ => return None,
    };
    match import.kind() {
        SynKind::ImportStatement => Some(if aliased {
            name.text().to_owned()
        } else {
            bound.text().to_owned()
        }),
        SynKind::ImportFromStatement if !name.is_field(SynField::ModuleName) => Some(format!(
            "{}.{}",
            import.field(SynField::ModuleName)?.text(),
            name.text()
        )),
        _ => None,
    }
}

/// Bindings visible to the surrounding scope, excluding the bodies of nested definitions.
fn scope_binds(node: PyNode<'_>, name: &str) -> bool {
    if matches!(
        node.kind(),
        SynKind::FunctionDefinition | SynKind::ClassDefinition
    ) {
        return node
            .field(SynField::Name)
            .is_some_and(|bound| bound.text() == name)
            || node
                .named_children()
                .filter(|child| child.kind() != SynKind::Block)
                .any(|child| scope_binds(child, name));
    }
    (is_identifier_named(node, name) && is_bound(node))
        || node.named_children().any(|child| scope_binds(child, name))
}

/// Whether an alias still comes from this import at a reference.
pub(crate) fn imported_at(usage: PyNode<'_>, alias: PyNode<'_>) -> bool {
    let name = usage.text();
    let Some(mut statement) = statement_around(usage) else {
        return false;
    };
    loop {
        if scope_binds(statement, name) {
            return false;
        }
        if let Some(binder) = statement
            .prev_all()
            .find(|earlier| earlier.is_named() && scope_binds(*earlier, name))
        {
            return matches!(
                binder.kind(),
                SynKind::ImportStatement | SynKind::ImportFromStatement
            ) && binder
                .dfs()
                .filter(|node| is_identifier_named(*node, name) && is_bound(*node))
                .last()
                .is_some_and(|bound| {
                    import_binding(bound)
                        .zip(import_binding(alias))
                        .is_some_and(|(actual, expected)| actual == expected)
                });
        }
        let Some(owner) = statement.parent().and_then(PyNode::parent) else {
            return false;
        };
        if owner.kind() == SynKind::FunctionDefinition
            && (owner.field(SynField::Parameters).is_some_and(|params| {
                params
                    .dfs()
                    .any(|node| is_identifier_named(node, name) && is_parameter_name(node))
            }) || owner
                .field(SynField::Body)
                .is_some_and(|body| scope_binds(body, name)))
        {
            return false;
        }
        let Some(outer) = statement_around(owner) else {
            return false;
        };
        if statement
            .ancestors()
            .any(|node| node.kind() == SynKind::FunctionDefinition)
            && outer
                .next_all()
                .any(|later| later.is_named() && scope_binds(later, name))
        {
            return false;
        }
        statement = outer;
    }
}

fn exported_in_dunder_all(module: PyNode<'_>, name: &str) -> bool {
    module.named_children().any(|stmt| {
        stmt.kind() == SynKind::ExpressionStatement
            && stmt.named_children().next().is_some_and(|assign| {
                assign.kind() == SynKind::Assignment
                    && assign
                        .field(SynField::Left)
                        .is_some_and(|left| is_identifier_named(left, "__all__"))
                    && assign.field(SynField::Right).is_some_and(|rhs| {
                        rhs.dfs()
                            .any(|node| python_string_literal(node).as_deref() == Some(name))
                    })
            })
    })
}

fn has_name_collision(scope: PyNode<'_>, target_name: &str, alias_range: &Range<usize>) -> bool {
    scope.dfs().any(|occ| {
        if !is_identifier_named(occ, target_name) || is_non_var_identifier(occ) {
            return false;
        }
        let range = occ.range();
        range.start < alias_range.start || range.end > alias_range.end
    })
}

/// Renames an import alias binding and every non-shadowed reference to it within its scope.
pub(crate) fn rename_import_alias(
    import_stmt: PyNode<'_>,
    alias_node: PyNode<'_>,
    target_name: &str,
    alias_range: Range<usize>,
    alias_replacement: &str,
) -> Option<Vec<Edit>> {
    let parent = import_stmt.parent()?;
    let scope = if parent.kind() == SynKind::Module {
        parent
    } else if parent.kind() == SynKind::Block
        && let Some(owner) = parent.parent()
        && owner.kind() == SynKind::FunctionDefinition
    {
        owner
    } else {
        return None;
    };
    if scope
        .dfs()
        .any(|node| node.kind() == SynKind::WildcardImport)
        || !accepts_new_names(scope)
    {
        return None;
    }
    let old_name = alias_node.text();
    let scope_range = scope.range();
    if (scope.kind() == SynKind::Module && exported_in_dunder_all(scope, old_name))
        || has_name_collision(scope, target_name, &alias_range)
    {
        return None;
    }
    let mut edits = vec![replace(alias_range, alias_replacement)];
    for occ in scope.dfs() {
        if !is_identifier_named(occ, old_name) {
            continue;
        }
        let range = occ.range();
        if range == alias_node.range() || is_non_var_identifier(occ) {
            continue;
        }
        if imported_at(occ, alias_node) {
            edits.push(replace(range, target_name));
            continue;
        }
        let in_nested_scope = occ
            .ancestors()
            .take_while(|anc| anc.range() != scope_range)
            .any(|anc| {
                matches!(
                    anc.kind(),
                    SynKind::FunctionDefinition
                        | SynKind::ClassDefinition
                        | SynKind::Lambda
                        | SynKind::ListComprehension
                        | SynKind::DictionaryComprehension
                        | SynKind::SetComprehension
                        | SynKind::GeneratorExpression
                )
            });
        if !in_nested_scope {
            return None;
        }
    }
    validate_edits(edits)
}
