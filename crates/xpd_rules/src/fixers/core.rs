//! Python expression binding, loop expansion, and structural changes across statements.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::sync::LazyLock;

use xpd_fix::Edit;
use xpd_fix::edit::{delete, insert, line_indent, line_start, replace, splice};
use xpd_fix::scope::{
    accepts_new_names, enclosing_definition, enclosing_scope, first_statement, in_comprehension,
    indent_of,
};
use xpd_lint::Regex;
use xpd_python::authoring::{fresh_name, references_to};
use xpd_python::query::{is_bound, is_docstring, is_parameter_name, python_string_literal};
use xpd_python::{PyNode, SynField, SynKind};

use super::common::{
    import_binding, inside_deferred_expr, is_identifier_named, non_comment_children,
    replace_ranges, validate_edits,
};
use super::native::{
    SHADOWED_BUILTINS, expression_word, identifier_word, is_valid_python_identifier,
};
use crate::bloat::{RepeatedGroup, repeated_groups};

#[derive(Clone, Copy)]
enum Expansion {
    Bind,
    SingleLoop,
    NestedLoop,
    MergeDicts,
}

/// Binds a comprehension or multi-line call to a local before its enclosing statement.
pub fn bind_argument(expr: PyNode<'_>) -> Option<Vec<Edit>> {
    Expansion::Bind.statement(expr)
}

/// Expands a comprehension into a loop.
pub fn single_loop(expr: PyNode<'_>) -> Option<Vec<Edit>> {
    Expansion::SingleLoop.statement(expr)
}

/// Expands a comprehension with several clauses into nested loops.
pub fn nested_loop(expr: PyNode<'_>) -> Option<Vec<Edit>> {
    Expansion::NestedLoop.statement(expr)
}

/// Builds each dictionary in a comprehension with a series of updates.
pub fn merge_dicts(expr: PyNode<'_>) -> Option<Vec<Edit>> {
    Expansion::MergeDicts.statement(expr)
}

fn enclosing_statement(
    expr: PyNode<'_>,
    allow_lambda: bool,
) -> Option<(PyNode<'_>, PyNode<'_>, &str)> {
    let statement = expr.ancestors().find(|node| {
        matches!(
            node.kind(),
            SynKind::ReturnStatement | SynKind::ExpressionStatement
        )
    })?;
    if in_comprehension(expr, statement)
        || expr.dfs().any(|node| {
            matches!(
                node.kind(),
                SynKind::NamedExpression | SynKind::Comment | SynKind::TokenAsync | SynKind::Await
            ) || (!allow_lambda && node.kind() == SynKind::Lambda)
        })
    {
        return None;
    }
    let parent = statement.parent()?;
    let indent = indent_of(statement)?;
    let scope = match parent.kind() {
        SynKind::Block if !indent.is_empty() => {
            enclosing_definition(parent).filter(|def| def.kind() == SynKind::FunctionDefinition)?
        }
        SynKind::Module => parent,
        _ => return None,
    };
    accepts_new_names(scope).then_some((statement, scope, indent))
}

impl Expansion {
    fn statement(self, expr: PyNode<'_>) -> Option<Vec<Edit>> {
        let source = expr.source();
        if matches!(self, Self::SingleLoop | Self::NestedLoop)
            && let Some(rep) = expand_for_iterable(self, expr, source)
        {
            return Some(vec![rep]);
        }
        let (statement, scope, indent) = enclosing_statement(expr, matches!(self, Self::Bind))?;
        let loops = matches!(self, Self::SingleLoop | Self::NestedLoop | Self::MergeDicts);
        if loops && scope.kind() == SynKind::Module {
            return None;
        }
        let returned = statement.named_children().next()?;
        let assignment = (returned.kind() == SynKind::Assignment).then_some(returned);
        let value = match assignment {
            Some(assign) => assign.field(SynField::Right)?,
            None => returned,
        };
        let mut lines = Vec::new();
        let direct = expr.range() == value.range();
        let direct_target = assignment
            .filter(|_| direct && loops)
            .and_then(|assignment| accumulator_target(assignment, statement, scope));
        let collected = match &direct_target {
            Some(target) => target.text().to_owned(),
            None => result_name(expr)?,
        };
        let mut replacements = Vec::new();
        if !direct {
            bind_call_arguments(expr, value, statement, &collected, &mut replacements)?;
        } else if statement.kind() == SynKind::ExpressionStatement && assignment.is_none() {
            return None;
        }
        let text = match self {
            Self::Bind if !direct => {
                let raw = expr.text();
                let rebased = rebase_multiline_indent(raw, source, expr.range().start, indent);
                let rhs =
                    if expr.kind() == SynKind::GeneratorExpression && !rebased.starts_with('(') {
                        format!("({rebased})")
                    } else {
                        rebased
                    };
                lines.push(format!("{collected} = {rhs}"));
                lines.push(replace_ranges(source, statement.range(), &replacements));
                lines.join(&format!("\n{indent}"))
            }
            Self::SingleLoop | Self::NestedLoop | Self::MergeDicts => {
                if !is_supported_loop_expr(self, expr) {
                    return None;
                }
                let result = collected.as_str();
                let init = match expr.kind() {
                    SynKind::DictionaryComprehension => "{}",
                    SynKind::SetComprehension => "set()",
                    _ => "[]",
                };
                if direct_target.is_some() {
                    lines.push(replace_ranges(
                        source,
                        statement.range(),
                        &[(expr.range(), init.to_owned())],
                    ));
                } else {
                    lines.push(format!("{result} = {init}"));
                }
                lines.extend(inline_loop(expr, source, scope, result, self, indent)?);
                if direct_target.is_none() {
                    if direct {
                        replacements.push((expr.range(), collected));
                    }
                    lines.push(replace_ranges(source, statement.range(), &replacements));
                }
                lines.join(&format!("\n{indent}"))
            }
            Self::Bind => return None,
        };
        Some(vec![replace(statement.range(), text)])
    }
}

fn is_supported_loop_expr(spec: Expansion, expr: PyNode<'_>) -> bool {
    match spec {
        Expansion::MergeDicts => matches!(
            expr.kind(),
            SynKind::ListComprehension | SynKind::DictionaryComprehension
        ),
        _ => {
            matches!(
                expr.kind(),
                SynKind::ListComprehension
                    | SynKind::DictionaryComprehension
                    | SynKind::SetComprehension
            ) || (expr.kind() == SynKind::GeneratorExpression && is_eager_generator_consumer(expr))
        }
    }
}

fn is_eager_generator_consumer(expr: PyNode<'_>) -> bool {
    let outer = match expr.parent() {
        Some(p) if p.kind() == SynKind::ParenthesizedExpression => p,
        _ => expr,
    };
    let call = match outer.parent() {
        Some(p)
            if p.kind() == SynKind::Call
                && p.field(SynField::Arguments)
                    .is_some_and(|a| a.range() == outer.range()) =>
        {
            p
        }
        Some(args)
            if args.kind() == SynKind::ArgumentList && args.named_children().count() == 1 =>
        {
            match args.parent().filter(|p| p.kind() == SynKind::Call) {
                Some(c) => c,
                None => return false,
            }
        }
        _ => return false,
    };
    let Some(func) = call.field(SynField::Function) else {
        return false;
    };
    let leaf = match func.kind() {
        SynKind::Identifier => func.text(),
        SynKind::Attribute => match func.field(SynField::Attribute) {
            Some(attr) => attr.text(),
            None => return false,
        },
        _ => return false,
    };
    matches!(
        leaf,
        "extend"
            | "update"
            | "list"
            | "tuple"
            | "set"
            | "frozenset"
            | "sorted"
            | "sum"
            | "min"
            | "max"
            | "all"
            | "any"
            | "join"
            | "Counter"
            | "from_iterable"
            | "enumerate"
            | "reversed"
    )
}

fn expand_for_iterable(spec: Expansion, expr: PyNode<'_>, source: &str) -> Option<Edit> {
    if !matches!(
        expr.kind(),
        SynKind::ListComprehension | SynKind::SetComprehension | SynKind::GeneratorExpression
    ) {
        return None;
    }
    let outer = match expr.parent() {
        Some(p) if p.kind() == SynKind::ParenthesizedExpression => p,
        _ => expr,
    };
    let for_stmt = outer
        .parent()
        .filter(|p| p.kind() == SynKind::ForStatement)?;
    if for_stmt.field(SynField::Right)?.range() != outer.range() {
        return None;
    }
    let parent = for_stmt
        .parent()
        .filter(|parent| parent.kind() == SynKind::Block)?;
    let scope = enclosing_definition(parent)?;
    if scope.kind() != SynKind::FunctionDefinition {
        return None;
    }
    if !accepts_new_names(scope) {
        return None;
    }
    if expr.dfs().any(|node| {
        matches!(
            node.kind(),
            SynKind::Lambda
                | SynKind::NamedExpression
                | SynKind::Comment
                | SynKind::TokenAsync
                | SynKind::Await
        )
    }) {
        return None;
    }
    let indent = indent_of(for_stmt)?;
    let collected = result_name(expr)?;
    let init = if expr.kind() == SynKind::SetComprehension {
        "set()"
    } else {
        "[]"
    };
    let mut lines = vec![format!("{collected} = {init}")];
    lines.extend(inline_loop(expr, source, scope, &collected, spec, indent)?);
    let header_prefix = &source[for_stmt.range().start..outer.range().start];
    lines.push(format!("{header_prefix}{collected}"));
    Some(replace(
        for_stmt.range().start..outer.range().end,
        lines.join(&format!("\n{indent}")),
    ))
}

fn can_hoist_eager(expr: PyNode<'_>, value: PyNode<'_>) -> bool {
    if matches!(
        value.kind(),
        SynKind::BooleanOperator | SynKind::ConditionalExpression
    ) {
        return false;
    }
    let all_eager = expr
        .ancestors()
        .take_while(|a| a.range() != value.range())
        .all(|a| {
            matches!(
                a.kind(),
                SynKind::Call
                    | SynKind::ArgumentList
                    | SynKind::KeywordArgument
                    | SynKind::Attribute
                    | SynKind::ParenthesizedExpression
                    | SynKind::Tuple
                    | SynKind::List
                    | SynKind::Dictionary
                    | SynKind::Pair
                    | SynKind::BinaryOperator
                    | SynKind::UnaryOperator
                    | SynKind::Subscript
                    | SynKind::Slice
            )
        });
    if !all_eager {
        return false;
    }
    !value.dfs().any(|n| {
        n.kind() == SynKind::Call
            && n.range().end <= expr.range().start
            && !expr.ancestors().any(|a| a.range() == n.range())
    })
}

fn direct_call_matches(value: PyNode<'_>, call: PyNode<'_>) -> Option<bool> {
    let mut receiver = value;
    while receiver.kind() == SynKind::Attribute {
        receiver = receiver.field(SynField::Object)?;
    }
    Some(receiver.range() == call.range())
}

/// Whether evaluating `node` can run code, which could change what a name or attribute read
/// before or after it gives.
fn runs_code(node: PyNode<'_>) -> bool {
    node.dfs().any(|inner| {
        matches!(
            inner.kind(),
            SynKind::Call
                | SynKind::Await
                | SynKind::NamedExpression
                | SynKind::Yield
                | SynKind::Lambda
        )
    })
}

/// Whether `name` is bound in the function around `statement` only to a list, dict or set it
/// builds itself. Built-in containers have read-only methods, so `name.append` is the same
/// bound method before and after any code runs.
fn builtin_container_local(name: &str, statement: PyNode<'_>) -> bool {
    let Some(def) =
        enclosing_definition(statement).filter(|def| def.kind() == SynKind::FunctionDefinition)
    else {
        return false;
    };
    if def.field(SynField::Parameters).is_some_and(|parameters| {
        parameters
            .dfs()
            .any(|inner| is_identifier_named(inner, name))
    }) {
        return false;
    }
    let mut bound = false;
    for node in def.field(SynField::Body).into_iter().flat_map(PyNode::dfs) {
        if !is_identifier_named(node, name) {
            continue;
        }
        let Some(parent) = node.parent() else {
            return false;
        };
        let assigned = parent.kind() == SynKind::Assignment
            && parent
                .field(SynField::Left)
                .is_some_and(|left| left.range() == node.range());
        if assigned {
            let built = parent.field(SynField::Right).is_some_and(|right| {
                matches!(
                    right.kind(),
                    SynKind::List
                        | SynKind::Dictionary
                        | SynKind::Set
                        | SynKind::ListComprehension
                        | SynKind::DictionaryComprehension
                        | SynKind::SetComprehension
                )
            });
            if !built {
                return false;
            }
            bound = true;
        } else if matches!(
            parent.kind(),
            SynKind::ForStatement
                | SynKind::ForInClause
                | SynKind::WithItem
                | SynKind::AsPattern
                | SynKind::AugmentedAssignment
        ) && parent
            .field(SynField::Left)
            .is_some_and(|left| left.range() == node.range())
        {
            return false;
        }
    }
    bound
}

/// Whether the callee of the call that `expr` is passed to can be read after `expr` runs
/// instead of before, as Python does: a plain name that `expr` does not rebind, a method of a
/// string literal or of a list, dict or set the function builds, or any attribute when `expr`
/// runs no code. A rewrite that would have to bind the callee to a placeholder declines.
fn callee_order_free(callable: PyNode<'_>, expr: PyNode<'_>, statement: PyNode<'_>) -> bool {
    match callable.kind() {
        SynKind::Identifier => {
            let name = callable.text();
            !expr.dfs().any(|n| {
                n.kind() == SynKind::NamedExpression
                    && n.field(SynField::Name).is_some_and(|id| id.text() == name)
            })
        }
        SynKind::Attribute => {
            let Some(object) = callable.field(SynField::Object) else {
                return false;
            };
            python_string_literal(object).is_some()
                || (object.kind() == SynKind::Identifier
                    && builtin_container_local(object.text(), statement))
                || (!runs_code(expr)
                    && object.dfs().all(|inner| {
                        matches!(
                            inner.kind(),
                            SynKind::Identifier | SynKind::Attribute | SynKind::TokenDot
                        )
                    }))
        }
        _ => false,
    }
}

fn is_simple_prior_arg(prior: PyNode<'_>, expr: PyNode<'_>) -> bool {
    python_string_literal(prior).is_some()
        || matches!(
            prior.kind(),
            SynKind::Integer
                | SynKind::Float
                | SynKind::True
                | SynKind::False
                | SynKind::NoneLiteral
        )
        || (prior.kind() == SynKind::Identifier && callee_order_free(prior, expr, prior))
        || (!runs_code(prior) && !runs_code(expr))
}

fn bind_call_arguments(
    expr: PyNode<'_>,
    value: PyNode<'_>,
    statement: PyNode<'_>,
    collected: &str,
    replacements: &mut Vec<(std::ops::Range<usize>, String)>,
) -> Option<()> {
    let argument = match expr.parent()? {
        keyword if keyword.kind() == SynKind::KeywordArgument => keyword,
        _ => expr,
    };
    let parent = argument.parent()?;
    if parent.kind() == SynKind::Call
        && expr.kind() == SynKind::GeneratorExpression
        && parent
            .field(SynField::Arguments)
            .is_some_and(|a| a.range() == expr.range())
    {
        if direct_call_matches(value, parent)? {
            let callable = parent.field(SynField::Function)?;
            if callable.text().contains(char::is_whitespace)
                || !callee_order_free(callable, expr, statement)
            {
                return None;
            }
        } else if !can_hoist_eager(expr, value) {
            return None;
        }
        replacements.push((expr.range(), format!("({collected})")));
        return Some(());
    }
    let args = parent;
    let call = args.parent()?;
    if args.kind() != SynKind::ArgumentList
        || call.kind() != SynKind::Call
        || args.named_children().any(|arg| {
            matches!(
                arg.kind(),
                SynKind::ListSplat | SynKind::DictionarySplat | SynKind::Comment
            )
        })
    {
        return None;
    }
    if !direct_call_matches(value, call)? {
        if !can_hoist_eager(expr, value) {
            return None;
        }
        if args.named_children().count() == 1
            && argument.range() == expr.range()
            && expr.kind() == SynKind::GeneratorExpression
        {
            replacements.push((args.range(), format!("({collected})")));
        } else {
            replacements.push((expr.range(), collected.to_owned()));
        }
        return Some(());
    }
    let callable = call.field(SynField::Function)?;
    if callable.text().contains(char::is_whitespace)
        || !callee_order_free(callable, expr, statement)
    {
        return None;
    }
    for earlier in args
        .named_children()
        .take_while(|node| node.range() != argument.range())
    {
        if (statement.kind() == SynKind::ReturnStatement && expr.kind() != SynKind::Call)
            || matches!(
                earlier.kind(),
                SynKind::DictionarySplat | SynKind::ListSplat | SynKind::Comment
            )
        {
            return None;
        }
        let prior = if earlier.kind() == SynKind::KeywordArgument {
            earlier.field(SynField::Value)?
        } else {
            earlier
        };
        if !is_simple_prior_arg(prior, expr) {
            return None;
        }
    }
    if args.named_children().count() == 1 && argument.range() == expr.range() {
        replacements.push((args.range(), format!("({collected})")));
    } else {
        replacements.push((expr.range(), collected.to_owned()));
    }
    Some(())
}

/// Names the local that a rewrite binds to `expr`, a comprehension or a call, after what it
/// holds: the keyword or dict key it is passed under (`f(names=[...])` -> `names`), the plural
/// of its item (`[row.name for row in rows]` -> `names`), `{value}_by_{key}` for a dict, or the
/// callee of a call (`build(rows)` -> `build_result`). `None` when the expression names nothing
/// or the name is taken, so the rewrite declines rather than write a placeholder.
fn result_name(expr: PyNode<'_>) -> Option<String> {
    let free = |name: String| {
        (is_valid_python_identifier(&name)
            && !SHADOWED_BUILTINS.contains(&name.as_str())
            && references_to(expr, &name).next().is_none())
        .then_some(name)
    };
    let outer = match expr.parent() {
        Some(parent) if parent.kind() == SynKind::ParenthesizedExpression => parent,
        _ => expr,
    };
    if let Some(parent) = outer.parent()
        && parent
            .field(SynField::Value)
            .is_some_and(|value| value.range() == outer.range())
    {
        let given = match parent.kind() {
            SynKind::KeywordArgument => parent
                .field(SynField::Name)
                .map(|name| name.text().to_owned()),
            SynKind::Pair => parent
                .field(SynField::Key)
                .and_then(python_string_literal)
                .and_then(|key| identifier_word(&key)),
            _ => None,
        };
        if let Some(name) = given.and_then(free) {
            return Some(name);
        }
    }
    let name = match expr.kind() {
        SynKind::Call => {
            let callee = expression_word(expr.field(SynField::Function)?)?;
            callee
                .strip_prefix("get_")
                .map_or_else(|| format!("{callee}_result"), str::to_owned)
        }
        SynKind::DictionaryComprehension => {
            let body = expr.field(SynField::Body)?;
            format!(
                "{}_by_{}",
                item_word(body.field(SynField::Value)?)?,
                item_word(body.field(SynField::Key)?)?
            )
        }
        _ => plural(&item_word(expr.field(SynField::Body)?)?)?,
    };
    free(name)
}

/// The noun that one item of a comprehension names: `row` for `row`, `row.strip()` or
/// `row["name"]` before `.strip()`, `name` for `row.name` and `row["name"]`.
fn item_word(node: PyNode<'_>) -> Option<String> {
    let word = match node.kind() {
        SynKind::Identifier => identifier_word(node.text())?,
        SynKind::Attribute => identifier_word(node.field(SynField::Attribute)?.text())?,
        SynKind::Subscript => {
            identifier_word(&python_string_literal(node.field(SynField::Subscript)?)?)?
        }
        SynKind::Call => {
            let function = node.field(SynField::Function)?;
            if function.kind() != SynKind::Attribute {
                return None;
            }
            return item_word(function.field(SynField::Object)?);
        }
        SynKind::ParenthesizedExpression => return item_word(node.named_children().next()?),
        _ => return None,
    };
    (word.len() > 1 && !SHADOWED_BUILTINS.contains(&word.as_str())).then_some(word)
}

/// The plural of a singular noun, or `None` for a word that may be plural already.
fn plural(word: &str) -> Option<String> {
    if word.ends_with('s') {
        return None;
    }
    if ["x", "z", "ch", "sh"].iter().any(|end| word.ends_with(end)) {
        return Some(format!("{word}es"));
    }
    if let Some(stem) = word.strip_suffix('y')
        && !stem.ends_with(['a', 'e', 'i', 'o', 'u'])
    {
        return Some(format!("{stem}ies"));
    }
    Some(format!("{word}s"))
}

/// Rebases continuation lines of a multi-line expression from the indentation of the line
/// containing `origin_start` onto `target_indent`, preserving nested relative indentation.
fn rebase_multiline_indent(
    text: &str,
    source: &str,
    origin_start: usize,
    target_indent: &str,
) -> String {
    if !text.contains('\n') {
        return text.to_owned();
    }
    let orig_indent = line_indent(source, origin_start).len();
    let mut lines = text.lines();
    let Some(first) = lines.next() else {
        return text.to_owned();
    };
    let mut out = String::with_capacity(text.len());
    out.push_str(first);
    for line in lines {
        out.push('\n');
        let trimmed = line.trim_start();
        if trimmed.is_empty() {
            continue;
        }
        let lead = line.len() - trimmed.len();
        let extra = lead.saturating_sub(orig_indent);
        out.push_str(target_indent);
        for _ in 0..extra {
            out.push(' ');
        }
        out.push_str(trimmed);
    }
    out
}

fn format_if_clause(
    clause: PyNode<'_>,
    source: &str,
    indent: &str,
    depth: usize,
) -> Option<String> {
    let text = clause.text();
    if !text.contains('\n') {
        return Some(format!("{text}:"));
    }
    let cond = text.strip_prefix("if")?.trim();
    let pad_str = "    ".repeat(depth);
    let target_indent = format!("{indent}{pad_str}    ");
    let body = rebase_multiline_indent(cond, source, clause.range().start, &target_indent);
    Some(format!("if (\n{target_indent}{body}\n{indent}{pad_str}):"))
}

fn flattened_group<'t>(expr: PyNode<'t>, body: PyNode<'t>) -> Option<PyNode<'t>> {
    let inner = expr.named_children().last()?;
    if expr.kind() != SynKind::ListComprehension
        || body.kind() != SynKind::Identifier
        || inner.kind() != SynKind::ForInClause
        || inner.field(SynField::Left)?.text() != body.text()
    {
        return None;
    }
    inner
        .field(SynField::Right)
        .filter(|n| n.kind() == SynKind::Identifier)
}

/// Whether a dict comprehension's `key` and `value` can be evaluated in either order. The
/// comprehension evaluates the key first and `result[key] = value` the value first, so neither
/// may run code while the other reads something that code could change.
fn key_value_order_free(key: PyNode<'_>, value: PyNode<'_>) -> bool {
    let has =
        |node: PyNode<'_>, kinds: &[SynKind]| node.dfs().any(|inner| kinds.contains(&inner.kind()));
    let runs = |node: PyNode<'_>| {
        has(
            node,
            &[SynKind::Call, SynKind::Await, SynKind::NamedExpression],
        )
    };
    let reads =
        |node: PyNode<'_>| runs(node) || has(node, &[SynKind::Subscript, SynKind::Attribute]);
    !((runs(key) && reads(value)) || (runs(value) && reads(key)))
}

/// The text of `node` for a statement of the loop body at `indent` and `pad`, in parentheses
/// when it spans lines without brackets of its own.
fn loop_expression(node: PyNode<'_>, indent: &str, pad: &str) -> String {
    let text = node.text().to_owned();
    if text.contains('\n')
        && !matches!(
            node.kind(),
            SynKind::Call
                | SynKind::Tuple
                | SynKind::List
                | SynKind::Dictionary
                | SynKind::ParenthesizedExpression
        )
    {
        let continuation = format!("\n{indent}{pad}    ");
        let expression = text
            .lines()
            .map(str::trim_start)
            .collect::<Vec<_>>()
            .join(&continuation);
        format!("({continuation}{expression}\n{indent}{pad})")
    } else {
        text
    }
}

/// The lines of the loop that builds `result` from the comprehension `expr`.
fn inline_loop(
    expr: PyNode<'_>,
    source: &str,
    scope: PyNode<'_>,
    result: &str,
    rewrite: Expansion,
    indent: &str,
) -> Option<Vec<String>> {
    let body = expr.field(SynField::Body)?;
    if body.text().starts_with('*')
        || (expr.kind() == SynKind::DictionaryComprehension && body.kind() != SynKind::Pair)
    {
        return None;
    }
    if expr
        .dfs()
        .any(|n| n.kind() == SynKind::String && n.text().contains('\n'))
    {
        return None;
    }
    if expr.dfs().skip(1).any(|n| n.kind() == SynKind::Yield) {
        return None;
    }
    let mut lines = Vec::new();
    let mut clauses = 0;
    let mut depth = 0;
    for clause in expr.named_children().skip(1) {
        let line = match clause.kind() {
            SynKind::ForInClause => {
                clauses += 1;
                let target_indent = format!("{indent}{}", "    ".repeat(depth));
                let (line, opens) =
                    for_header(expr, clause, scope, source, clauses, &target_indent)?;
                lines.push(format!("{}{line}", "    ".repeat(depth)));
                depth += usize::from(opens);
                continue;
            }
            SynKind::IfClause => format_if_clause(clause, source, indent, depth)?,
            _ => return None,
        };
        lines.push(format!("{}{line}", "    ".repeat(depth)));
        depth += 1;
    }
    let loops = lines
        .iter()
        .filter(|line| line.trim_start().starts_with("for "))
        .count();
    if loops == 0 || (matches!(rewrite, Expansion::NestedLoop) && clauses == 1) {
        return None;
    }
    if loops > 1
        && depth == lines.len()
        && let Some(group) = flattened_group(expr, body)
    {
        let iterable = group.text();
        let pad = "    ".repeat(lines.len() - 1);
        *lines.last_mut()? = format!("{pad}{result}.extend({iterable})");
        return Some(lines);
    }
    let pad = "    ".repeat(depth);
    let expression = |n: PyNode<'_>| loop_expression(n, indent, &pad);
    if body.kind() == SynKind::Pair {
        let key = body.field(SynField::Key)?;
        let value = body.field(SynField::Value)?;
        if !key_value_order_free(key, value) {
            return None;
        }
        let key = expression(key);
        let value = if matches!(rewrite, Expansion::MergeDicts) {
            let merged = fresh_name(expr, "merged");
            lines.extend(merge_item(value, &merged, &pad, expression)?);
            merged
        } else {
            expression(value)
        };
        lines.push(format!("{pad}{result}[{key}] = {value}"));
    } else {
        let item = if matches!(rewrite, Expansion::MergeDicts) {
            let item = fresh_name(expr, "merged_item");
            lines.extend(merge_item(body, &item, &pad, expression)?);
            item
        } else {
            expression(body)
        };
        let method = if expr.kind() == SynKind::SetComprehension {
            "add"
        } else {
            "append"
        };
        lines.push(format!("{pad}{result}.{method}({item})"));
    }
    Some(lines)
}

fn accumulator_target<'t>(
    assignment: PyNode<'t>,
    statement: PyNode<'_>,
    scope: PyNode<'_>,
) -> Option<PyNode<'t>> {
    let target = assignment.field(SynField::Left)?;
    if target.kind() != SynKind::Identifier
        || statement
            .ancestors()
            .take_while(|node| node.range() != scope.range())
            .any(|node| matches!(node.kind(), SynKind::TryStatement | SynKind::WithStatement))
    {
        return None;
    }
    let used = scope
        .dfs()
        .filter(|node| node.range() != target.range() && is_identifier_named(*node, target.text()))
        .any(|node| {
            node.range().start < statement.range().end
                || node
                    .ancestors()
                    .take_while(|parent| parent.range() != scope.range())
                    .any(|parent| {
                        matches!(
                            parent.kind(),
                            SynKind::FunctionDefinition
                                | SynKind::Lambda
                                | SynKind::GeneratorExpression
                        )
                    })
        });
    (!used).then_some(target)
}

/// Whether the identifier `node`, outside `expr`, names a loop variable of another
/// comprehension, which binds it in its own scope so the expanded loop cannot change it.
fn comprehension_local(node: PyNode<'_>, name: &str, expr: PyNode<'_>) -> bool {
    node.ancestors()
        .take_while(|above| above.range() != expr.range())
        .filter(|above| {
            matches!(
                above.kind(),
                SynKind::ListComprehension
                    | SynKind::DictionaryComprehension
                    | SynKind::SetComprehension
                    | SynKind::GeneratorExpression
            )
        })
        .any(|comprehension| {
            let clauses: Vec<_> = comprehension
                .named_children()
                .filter(|clause| clause.kind() == SynKind::ForInClause)
                .collect();
            let in_first_iterable = clauses
                .first()
                .and_then(|clause| clause.field(SynField::Right))
                .is_some_and(|iterable| iterable.holds(node));
            !in_first_iterable
                && clauses.iter().any(|clause| {
                    clause.field(SynField::Left).is_some_and(|left| {
                        left.dfs().any(|bound| is_identifier_named(bound, name))
                    })
                })
        })
}

/// The header of the loop for one `for` clause, and whether it opens a block. A clause over a
/// one-item list, `for k, v in [line.split("=", 1)]`, only binds names, so it becomes the
/// assignment `k, v = line.split("=", 1)`. `None` when a loop variable would overwrite a name
/// the function uses elsewhere, since a renamed copy such as `name_2` says nothing.
fn for_header(
    expr: PyNode<'_>,
    clause: PyNode<'_>,
    scope: PyNode<'_>,
    source: &str,
    clauses: usize,
    target_indent: &str,
) -> Option<(String, bool)> {
    let left = clause.field(SynField::Left)?;
    let right = clause.field(SynField::Right)?;
    if !matches!(
        left.kind(),
        SynKind::Identifier | SynKind::PatternList | SynKind::TuplePattern
    ) || left.dfs().filter(|node| node.is_named()).any(|n| {
        !matches!(
            n.kind(),
            SynKind::Identifier | SynKind::PatternList | SynKind::TuplePattern
        )
    }) {
        return None;
    }
    for name in left.dfs().filter(|n| n.kind() == SynKind::Identifier) {
        let original = name.text();
        if clauses > 1
            && expr
                .named_children()
                .skip(1)
                .take_while(|prev| prev.range().start <= clause.range().start)
                .any(|prev| {
                    prev.dfs()
                        .any(|n| is_identifier_named(n, original) && !left.holds(n))
                })
        {
            return None;
        }
        let collision = scope.dfs().any(|n| {
            is_identifier_named(n, original)
                && (!expr.holds(n) || right.holds(n))
                && !comprehension_local(n, original, expr)
        });
        if collision {
            return None;
        }
    }
    let target = left.text();
    let mut items = right.named_children();
    if matches!(right.kind(), SynKind::List | SynKind::Tuple)
        && let (Some(item), None) = (items.next(), items.next())
        && !matches!(
            item.kind(),
            SynKind::ListSplat | SynKind::DictionarySplat | SynKind::Comment
        )
        && !item.text().contains('\n')
    {
        return Some((format!("{target} = {}", item.text()), false));
    }
    let raw_iterable = right.text();
    let mut iterable =
        rebase_multiline_indent(raw_iterable, source, clause.range().start, target_indent);
    if iterable.contains('\n')
        && !matches!(
            right.kind(),
            SynKind::Call
                | SynKind::Tuple
                | SynKind::List
                | SynKind::Dictionary
                | SynKind::Set
                | SynKind::ParenthesizedExpression
        )
    {
        iterable = format!("({iterable})");
    }
    Some((format!("for {target} in {iterable}:"), true))
}

/// Adds the items of the last unpacked comprehension after initializing a dictionary.
pub fn unpack_dict(expr: PyNode<'_>) -> Option<Vec<Edit>> {
    let source = expr.source();
    let dict = expr.parent()?;
    let (stmt, scope, indent) = enclosing_statement(dict, false)?;
    if dict.kind() != SynKind::Dictionary
        || scope.kind() == SynKind::Module
        || dict.named_children().last()?.range() != expr.range()
    {
        return None;
    }
    let assignment = stmt
        .named_children()
        .next()
        .filter(|node| node.kind() == SynKind::Assignment)?;
    if assignment.field(SynField::Right)? != dict {
        return None;
    }
    let target = accumulator_target(assignment, stmt, scope)?;
    let comp = expr.named_children().next()?;
    let result = target.text();
    let prefix = &source[dict.range().start + 1..expr.range().start];
    let mut lines = vec![replace_ranges(
        source,
        stmt.range(),
        &[(
            dict.range(),
            format!("{{{}}}", prefix.trim().trim_end_matches(',')),
        )],
    )];
    lines.extend(inline_loop(
        comp,
        source,
        scope,
        result,
        Expansion::SingleLoop,
        indent,
    )?);
    Some(vec![replace(
        stmt.range(),
        lines.join(&format!("\n{indent}")),
    )])
}

fn merge_item(
    dict: PyNode<'_>,
    merged: &str,
    pad: &str,
    expression: impl Fn(PyNode<'_>) -> String,
) -> Option<Vec<String>> {
    if dict.kind() != SynKind::Dictionary {
        return None;
    }
    let mut lines = vec![format!("{pad}{merged} = {{}}")];
    for entry in dict.named_children() {
        let update = match entry.kind() {
            SynKind::DictionarySplat => expression(entry.named_children().next()?),
            SynKind::Pair => format!("{{{}}}", expression(entry)),
            _ => return None,
        };
        lines.push(format!("{pad}{merged}.update({update})"));
    }
    Some(lines)
}
fn insert_before(node: PyNode<'_>, text: &str) -> Option<Edit> {
    Some(insert(
        node.range().start,
        format!("{text}\n{}", indent_of(node)?),
    ))
}

/// Appends in the loop and reverses the completed list once.
pub fn front_insert(call: PyNode<'_>) -> Option<Vec<Edit>> {
    let source = call.source();
    let attr = call.field(SynField::Function)?;
    let list = attr.field(SynField::Object)?;
    let method = attr.field(SynField::Attribute)?;
    let statement = call.parent()?;
    let body = statement.parent()?;
    let loop_node = body.parent()?;
    let previous = loop_node.prev()?;
    if previous.kind() != SynKind::ExpressionStatement {
        return None;
    }
    let init = previous.named_children().next()?;
    let scope = enclosing_scope(loop_node);
    if !accepts_new_names(scope) {
        return None;
    }
    if !matches!(scope.kind(), SynKind::FunctionDefinition | SynKind::Module)
        || scope.dfs().any(|n| {
            matches!(
                n.kind(),
                SynKind::NonlocalStatement | SynKind::GlobalStatement
            )
        })
    {
        return None;
    }
    let name = list.text();
    let initial = init.field(SynField::Right)?;
    let empty = initial.kind() == SynKind::List && initial.named_children().next().is_none()
        || initial.text() == "list()"
            && !scope
                .dfs()
                .any(|n| is_identifier_named(n, "list") && (is_bound(n) || is_parameter_name(n)));
    if statement.kind() != SynKind::ExpressionStatement
        || body.kind() != SynKind::Block
        || !matches!(
            loop_node.kind(),
            SynKind::ForStatement | SynKind::WhileStatement
        )
        || init.kind() != SynKind::Assignment
        || init.field(SynField::Left)?.text() != name
        || !empty
        || loop_node
            .dfs()
            .filter(|n| is_identifier_named(*n, name))
            .count()
            != 1
        || loop_node.dfs().any(|n| {
            matches!(
                n.kind(),
                SynKind::ReturnStatement
                    | SynKind::Yield
                    | SynKind::RaiseStatement
                    | SynKind::TryStatement
                    | SynKind::FunctionDefinition
                    | SynKind::ElseClause
                    | SynKind::Await
            )
        })
        || loop_node
            .ancestors()
            .any(|n| matches!(n.kind(), SynKind::TryStatement | SynKind::WithStatement))
    {
        return None;
    }
    let indent = indent_of(loop_node)?;
    let args = call.field(SynField::Arguments)?;
    if args.dfs().any(|n| n.kind() == SynKind::Comment) {
        return None;
    }
    let value = args.named_children().nth(1)?;
    let after = loop_node.range().end;
    let tail = source[after..].split('\n').next()?;
    if !tail.trim().is_empty() && !tail.trim_start().starts_with('#') {
        return None;
    }
    let offset = after + tail.len();
    validate_edits(vec![
        replace(
            method.range().start..args.range().end,
            format!("append({})", value.text()),
        ),
        insert(offset, format!("\n{indent}{name}.reverse()")),
    ])
}

/// Moves construction of a default array into the function body.
pub fn array_default(param: PyNode<'_>) -> Option<Vec<Edit>> {
    let function = param.parent()?.parent()?;
    if function.kind() != SynKind::FunctionDefinition {
        return None;
    }
    if !accepts_new_names(function) {
        return None;
    }
    let insert = first_statement(function)?;
    let name = param.field(SynField::Name)?.text();
    let value = param.field(SynField::Value)?;
    let alias = value.field(SynField::Function)?.field(SynField::Object)?;
    if value
        .field(SynField::Arguments)?
        .dfs()
        .filter(|node| node.is_named())
        .any(|n| {
            !matches!(
                n.kind(),
                SynKind::ArgumentList
                    | SynKind::Integer
                    | SynKind::Float
                    | SynKind::True
                    | SynKind::False
                    | SynKind::NoneLiteral
                    | SynKind::List
                    | SynKind::Tuple
                    | SynKind::String
                    | SynKind::StringStart
                    | SynKind::StringContent
                    | SynKind::StringEnd
            )
        })
        || function
            .dfs()
            .any(|n| is_identifier_named(n, alias.text()) && (is_bound(n) || is_parameter_name(n)))
        || param.dfs().any(|n| n.kind() == SynKind::Comment)
    {
        return None;
    }
    let parent_indent = indent_of(function)?;
    let indent = indent_of(insert)?;
    let step = indent.strip_prefix(parent_indent)?;
    if step.is_empty() {
        return None;
    }
    let binding = if let Some(ty) = param.field(SynField::Type) {
        let ty = ty.text();
        if ty.contains(['\n', '"', '\'']) {
            return None;
        }
        format!("{name}: {ty} | None = None")
    } else {
        format!("{name}=None")
    };
    validate_edits(vec![
        replace(param.range(), binding),
        insert_before(
            insert,
            &format!(
                "if {name} is None:\n{indent}{step}{name} = {}",
                value.text()
            ),
        )?,
    ])
}

/// Replaces a leading deprecation warning with a decorator.
pub fn deprecated(call: PyNode<'_>) -> Option<Vec<Edit>> {
    let source = call.source();
    let function = enclosing_definition(call)?;
    let statement = call.parent()?;
    if !accepts_new_names(function) {
        return None;
    }
    let at = first_statement(function)?;
    let args = non_comment_children(call.field(SynField::Arguments)?);
    let mut pos_args = Vec::new();
    let mut kw_category = None;
    for arg in args {
        if arg.kind() == SynKind::KeywordArgument {
            let kw_name = arg.field(SynField::Name)?.text();
            if kw_name == "category" {
                kw_category = arg.field(SynField::Value);
            } else if kw_name != "stacklevel" {
                return None;
            }
        } else {
            pos_args.push(arg);
        }
    }
    let message = *pos_args.first()?;
    let category = match (pos_args.get(1).copied(), kw_category) {
        (Some(cat), None) if pos_args.len() == 2 => cat,
        (None, Some(cat)) if pos_args.len() == 1 => cat,
        _ => return None,
    };
    if call.field(SynField::Function)?.text() != "warnings.warn"
        || category.text() != "DeprecationWarning"
        || python_string_literal(message).is_none()
        || message.text().contains('\n')
        || function.kind() != SynKind::FunctionDefinition
        || function.parent()?.kind() == SynKind::DecoratedDefinition
        || at.range() != statement.range()
        || statement.next().is_none()
        || call.root().dfs().any(|n| {
            is_identifier_named(n, "warnings")
                && (is_bound(n) || is_parameter_name(n))
                && import_binding(n).as_deref() != Some("warnings")
        })
        || !call
            .root()
            .named_children()
            .any(|n| n.text() == "import warnings" && n.range().end < function.range().start)
    {
        return None;
    }
    let start = statement.range().start - indent_of(statement)?.len();
    let end = statement.range().end;
    let newline = source[end..].find('\n')?;
    let trailing = source[end..end + newline].trim();
    if !trailing.is_empty() && !trailing.starts_with('#') {
        return None;
    }
    validate_edits(vec![
        insert_before(
            function,
            &format!("@warnings.deprecated({})", message.text()),
        )?,
        delete(start..end + newline + 1),
    ])
}

fn base_fields(class: PyNode<'_>) -> Option<BTreeSet<String>> {
    let base_name = class
        .field(SynField::Superclasses)?
        .named_children()
        .next()?
        .text();
    let module = class.parent()?;
    if module.kind() != SynKind::Module {
        return None;
    }
    let mut bases = module.named_children().filter(|n| {
        n.kind() == SynKind::ClassDefinition
            && n.field(SynField::Name)
                .is_some_and(|name| name.text() == base_name)
    });
    let base = bases.next()?;
    if bases.next().is_some()
        || base.range().start >= class.range().start
        || base
            .field(SynField::Superclasses)
            .is_some_and(|n| n.text() != "(object)")
    {
        return None;
    }
    let body = base.field(SynField::Body)?;
    let assignment = body
        .named_children()
        .filter_map(|n| n.named_children().next())
        .find(|n| {
            n.kind() == SynKind::Assignment
                && n.field(SynField::Left)
                    .is_some_and(|left| left.text() == "__slots__")
        })?;
    let value = assignment.field(SynField::Right)?;
    if value.kind() == SynKind::String {
        return Some(BTreeSet::from([python_string_literal(value)?]));
    }
    if !matches!(value.kind(), SynKind::Tuple | SynKind::List) {
        return None;
    }
    value.named_children().map(python_string_literal).collect()
}

/// Adds slots for the fields assigned by a subclass.
pub fn slots(class: PyNode<'_>) -> Option<Vec<Edit>> {
    if !accepts_new_names(class) {
        return None;
    }
    let body = class.field(SynField::Body)?;
    let at = first_statement(class)?;
    let inherited = base_fields(class)?;
    let mut fields = BTreeSet::new();
    if body.dfs().any(|n| {
        n.kind() == SynKind::ClassDefinition
            || n.kind() == SynKind::Identifier
                && matches!(
                    n.text(),
                    "setattr" | "__setattr__" | "__delattr__" | "__dict__" | "__weakref__"
                )
    }) {
        return None;
    }
    for method in body
        .named_children()
        .filter(|n| n.kind() != SynKind::Comment)
    {
        if matches!(method.kind(), SynKind::PassStatement)
            || method.kind() == SynKind::ExpressionStatement
                && method
                    .named_children()
                    .next()
                    .is_some_and(|n| n.kind() == SynKind::String)
        {
            continue;
        }
        if method.kind() != SynKind::FunctionDefinition
            || method
                .field(SynField::Parameters)?
                .named_children()
                .next()?
                .text()
                != "self"
        {
            return None;
        }
        for node in method.field(SynField::Body)?.dfs() {
            if node.kind() == SynKind::FunctionDefinition {
                return None;
            }
            if is_identifier_named(node, "self") && node.parent()?.kind() != SynKind::Attribute {
                return None;
            }
            if node.kind() == SynKind::Attribute && node.field(SynField::Object)?.text() == "self" {
                let parent = node.parent()?;
                if matches!(
                    parent.kind(),
                    SynKind::PatternList
                        | SynKind::TuplePattern
                        | SynKind::ListPattern
                        | SynKind::AsPatternTarget
                        | SynKind::DeleteStatement
                ) {
                    return None;
                }
                if !parent
                    .field(SynField::Left)
                    .is_some_and(|left| left.range() == node.range())
                {
                    continue;
                }
                if parent.kind() != SynKind::Assignment {
                    return None;
                }
                let field = node.field(SynField::Attribute)?.text();
                if field.starts_with("__")
                    || body.named_children().any(|n| {
                        n.field(SynField::Name)
                            .is_some_and(|name| name.text() == field)
                    })
                {
                    return None;
                }
                if inherited.contains(field) {
                    continue;
                }
                fields.insert(format!("'{field}'"));
            }
        }
    }
    let comma = if fields.len() == 1 { "," } else { "" };
    validate_edits(vec![insert_before(
        at,
        &format!(
            "__slots__ = ({}{comma})",
            fields.into_iter().collect::<Vec<_>>().join(", ")
        ),
    )?])
}

#[derive(Clone, Copy)]
enum Sort {
    Smallest,
    Largest,
    Ranks,
}

/// Selects the lowest indices with `argpartition` and sorts just those indices.
pub fn smallest(node: PyNode<'_>) -> Option<Vec<Edit>> {
    sort(Sort::Smallest, node)
}

/// Selects the highest indices and preserves the original slice order.
pub fn largest(node: PyNode<'_>) -> Option<Vec<Edit>> {
    sort(Sort::Largest, node)
}

/// Inverts a one-dimensional sort permutation to compute ranks.
pub fn ranks(node: PyNode<'_>) -> Option<Vec<Edit>> {
    sort(Sort::Ranks, node)
}

fn sort(spec: Sort, matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let (stmt, _, indent) = enclosing_statement(matched, false)?;
    if inside_deferred_expr(matched, stmt) {
        return None;
    }
    let source = matched.source();
    let mut call = matched;
    let mut count = None;
    while call.kind() == SynKind::Subscript {
        let slice = call.field(SynField::Subscript)?;
        if slice.kind() != SynKind::Slice {
            return None;
        }
        if slice
            .children()
            .filter(|n| n.kind() == SynKind::TokenColon)
            .count()
            == 1
        {
            count = Some(
                slice
                    .dfs()
                    .find(|node| node.kind() == SynKind::Integer)?
                    .text()
                    .parse::<usize>()
                    .ok()?,
            );
        }
        call = call.field(SynField::Value)?;
    }
    let np = call
        .field(SynField::Function)?
        .field(SynField::Object)?
        .text();
    let mut x = call.field(SynField::Arguments)?.named_children().next()?;
    if matches!(spec, Sort::Ranks) {
        x = x.field(SynField::Arguments)?.named_children().next()?;
    }
    if x.kind() != SynKind::Identifier {
        return None;
    }
    let x = x.text();
    let (prefix, value) = if matches!(spec, Sort::Ranks) {
        let order = fresh_name(matched, "order");
        let ranks = fresh_name(matched, "ranks");
        (
            format!(
                "{order} = {np}.argsort({x})\n{indent}if {order}.ndim == 1:\n{indent}    {ranks} = {np}.empty_like({order})\n{indent}    {ranks}[{order}] = {np}.arange({order}.size)\n{indent}else:\n{indent}    {ranks} = {np}.argsort({order})"
            ),
            ranks,
        )
    } else {
        let k = count?;
        let idx = fresh_name(matched, "idx");
        let values = fresh_name(matched, "values");
        let smallest = matches!(spec, Sort::Smallest);
        let (kth, slice) = if smallest {
            (k.checked_sub(1)?.to_string(), format!(":{k}"))
        } else {
            (format!("-{k}"), format!("-{k}:"))
        };
        let suffix = &source[call.range().end..matched.range().end];
        let reverse = if suffix
            .split_whitespace()
            .collect::<String>()
            .contains("[::-1]")
        {
            "[::-1]"
        } else {
            ""
        };
        (
            format!(
                "{values} = {np}.asarray({x})\n{indent}if {values}.ndim == 1 and {values}.size > {k}:\n{indent}    {idx} = {np}.argpartition({values}, {kth})[{slice}]\n{indent}    {idx} = {idx}[{np}.argsort({values}[{idx}])]{reverse}\n{indent}else:\n{indent}    {idx} = {np}.argsort({values})\n{indent}    {idx} = {idx}{suffix}"
            ),
            idx,
        )
    };
    validate_edits(vec![
        insert(stmt.range().start, format!("{prefix}\n{indent}")),
        replace(matched.range(), value),
    ])
}

/// Builds an unsafe loop-collapse fix for repeated string-only varying statement blocks.
pub fn repeated_block_fix(func: PyNode<'_>) -> Option<Vec<Edit>> {
    repeated_groups(func)
        .find_map(|(stmts, group)| collapse_repeated_group(&stmts, &group, func.source()))
        .map(|edit| vec![edit])
}

fn collapse_repeated_group(
    stmts: &[PyNode<'_>],
    group: &RepeatedGroup,
    source: &str,
) -> Option<Edit> {
    for pair in group.used_starts.windows(2) {
        if pair[0] + group.group_size != pair[1] {
            return None;
        }
    }
    let first_start = *group.used_starts.first()?;
    let last_end_idx = group.used_starts.last()? + group.group_size;
    let first_stmt = stmts.get(first_start)?;
    let last_stmt = stmts.get(last_end_idx.checked_sub(1)?)?;
    let first_part = group.parts.first()?;
    let template_start = first_stmt.range().start;
    let template_end = stmts.get(first_start + group.group_size - 1)?.range().end;
    let template_raw = &source[template_start..template_end];
    let line_start = line_start(source, template_start);
    let indent = &source[line_start..template_start];
    if indent.bytes().any(|b| b != b' ' && b != b'\t') {
        return None;
    }
    let parts_tuple = group
        .parts
        .iter()
        .map(|p| format!("{p:?}"))
        .collect::<Vec<_>>()
        .join(", ");
    let quoted_double = format!("\"{first_part}\"");
    let quoted_single = format!("'{first_part}'");
    if template_raw.contains(&quoted_double) || template_raw.contains(&quoted_single) {
        let body_replaced = template_raw
            .replace(&quoted_double, "part")
            .replace(&quoted_single, "part");
        if !body_replaced.contains(first_part) {
            return Some(format_loop_replacement(
                template_start,
                last_stmt.range().end,
                &body_replaced,
                indent,
                &parts_tuple,
            ));
        }
    }
    if let Some(body_replaced) = rewrite_string_affix_block(
        &stmts[first_start..first_start + group.group_size],
        template_start,
        template_end,
        first_part,
        source,
    ) {
        return Some(format_loop_replacement(
            template_start,
            last_stmt.range().end,
            &body_replaced,
            indent,
            &parts_tuple,
        ));
    }
    collapse_assign_echo_group(
        stmts,
        first_start,
        last_end_idx,
        group,
        indent,
        &parts_tuple,
    )
}

fn format_loop_replacement(
    start: usize,
    end: usize,
    body_replaced: &str,
    indent: &str,
    parts_tuple: &str,
) -> Edit {
    let mut loop_body = String::new();
    for (idx, line) in body_replaced.lines().enumerate() {
        let trimmed = if idx == 0 {
            line
        } else {
            line.strip_prefix(indent).unwrap_or(line)
        };
        if !trimmed.is_empty() {
            loop_body.push_str(indent);
            loop_body.push_str("    ");
            loop_body.push_str(trimmed);
        }
        loop_body.push('\n');
    }
    let loop_code = format!(
        "for part in ({parts_tuple}):\n{}",
        loop_body.trim_end_matches('\n')
    );
    replace(start..end, loop_code)
}

fn rewrite_string_affix_block(
    group_stmts: &[PyNode<'_>],
    template_start: usize,
    template_end: usize,
    first_part: &str,
    source: &str,
) -> Option<String> {
    let raw = &source[template_start..template_end];
    let mut edits = Vec::new();
    for stmt in group_stmts {
        for child in stmt.dfs() {
            if child.kind() != SynKind::String {
                continue;
            }
            let txt = child.text();
            if !txt.contains(first_part) || txt.contains(['{', '}']) {
                continue;
            }
            let quote = if txt.starts_with('"') {
                "\""
            } else if txt.starts_with('\'') {
                "'"
            } else {
                return None;
            };
            let inner = txt.strip_prefix(quote)?.strip_suffix(quote)?;
            let repl = if inner == first_part {
                "part".to_owned()
            } else {
                format!("f{quote}{}{quote}", inner.replace(first_part, "{part}"))
            };
            let r = child.range();
            edits.push(replace(
                r.start - template_start..r.end - template_start,
                repl,
            ));
        }
    }
    let out = splice(raw, &validate_edits(edits)?);
    (!out.contains(first_part)).then_some(out)
}

fn collapse_assign_echo_group(
    stmts: &[PyNode<'_>],
    first_start: usize,
    last_end_idx: usize,
    group: &RepeatedGroup,
    indent: &str,
    parts_tuple: &str,
) -> Option<Edit> {
    let first_part = group.parts.first()?;
    let prefix = format!("{first_part}_");
    let mut suffixes = Vec::with_capacity(group.group_size);
    let mut rhs_nodes = Vec::with_capacity(group.group_size);
    for stmt in &stmts[first_start..first_start + group.group_size] {
        if stmt.kind() != SynKind::ExpressionStatement {
            return None;
        }
        let assign = stmt
            .named_children()
            .next()
            .filter(|n| n.kind() == SynKind::Assignment)?;
        let lhs = assign
            .field(SynField::Left)
            .filter(|l| l.kind() == SynKind::Identifier)?;
        let lhs_name = lhs.text();
        let suffix = lhs_name.strip_prefix(&prefix)?;
        if suffix.is_empty() {
            return None;
        }
        suffixes.push(suffix.to_owned());
        rhs_nodes.push(assign.field(SynField::Right)?);
    }
    let ret_stmt = stmts.get(last_end_idx)?;
    if ret_stmt.kind() != SynKind::ReturnStatement {
        return None;
    }
    let call = ret_stmt
        .named_children()
        .next()
        .filter(|n| n.kind() == SynKind::Call)?;
    let func = call
        .field(SynField::Function)
        .filter(|f| f.kind() == SynKind::Attribute)?;
    if func.field(SynField::Attribute)?.text() != "assign" {
        return None;
    }
    let base_expr = func.field(SynField::Object)?.text();
    let args = call.field(SynField::Arguments)?;
    let mut expected_vars = BTreeSet::new();
    for part in &group.parts {
        for suffix in &suffixes {
            expected_vars.insert(format!("{part}_{suffix}"));
        }
    }
    let mut seen_vars = BTreeSet::new();
    for arg in args.named_children() {
        if arg.kind() == SynKind::Comment {
            continue;
        }
        if arg.kind() != SynKind::KeywordArgument {
            return None;
        }
        let k = arg.field(SynField::Name)?.text();
        let v = arg.field(SynField::Value)?;
        if v.kind() != SynKind::Identifier || v.text() != k {
            return None;
        }
        seen_vars.insert(k.to_owned());
    }
    if seen_vars != expected_vars {
        return None;
    }
    let local_names: BTreeSet<String> = suffixes
        .iter()
        .map(|s| format!("{first_part}_{s}"))
        .collect();
    let mut lines = vec![
        "derived = {}".to_owned(),
        format!("{indent}for part in ({parts_tuple}):"),
    ];
    for (suffix, rhs) in suffixes.iter().zip(&rhs_nodes) {
        let rewritten = rewrite_prefix_expr(*rhs, &prefix, &local_names)?;
        lines.push(format!(
            "{indent}    derived[f\"{{part}}_{suffix}\"] = {rewritten}"
        ));
    }
    lines.push(format!("{indent}return {base_expr}.assign(**derived)"));
    let template_start = stmts.get(first_start)?.range().start;
    Some(replace(
        template_start..ret_stmt.range().end,
        lines.join("\n"),
    ))
}

fn rewrite_prefix_expr(
    node: PyNode<'_>,
    prefix: &str,
    local_names: &BTreeSet<String>,
) -> Option<String> {
    let base = node.range().start;
    let raw = node.text();
    let mut edits = Vec::new();
    for child in node.dfs() {
        if child.kind() == SynKind::String {
            let txt = child.text();
            if txt.contains(prefix) {
                if txt.contains(['{', '}']) {
                    return None;
                }
                let quote = if txt.starts_with('"') {
                    "\""
                } else if txt.starts_with('\'') {
                    "'"
                } else {
                    return None;
                };
                let inner = txt.strip_prefix(quote)?.strip_suffix(quote)?;
                let replaced = inner.replace(prefix, "{part}_");
                let r = child.range();
                edits.push(replace(
                    r.start - base..r.end - base,
                    format!("f{quote}{replaced}{quote}"),
                ));
            }
        } else if child.kind() == SynKind::Identifier && local_names.contains(child.text()) {
            let suffix = child.text().strip_prefix(prefix)?;
            let r = child.range();
            edits.push(replace(
                r.start - base..r.end - base,
                format!("derived[f\"{{part}}_{suffix}\"]"),
            ));
        }
    }
    if edits.is_empty() {
        return (!raw.contains(prefix)).then(|| raw.to_owned());
    }
    let out = splice(raw, &validate_edits(edits)?);
    (!out.contains(prefix)).then_some(out)
}

/// The start of a `NumPy`-style references section, shared with the diagnostic.
pub static HEADING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?m)^[ \t]*References[ \t]*\r?\n[ \t]*-{3,}").expect("References heading")
});

/// Inline citations recognized by the diagnostic and its fix.
pub static CITATION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"et al\.|\b[A-Z][\w'’-]+(?:,? (?:&|and) [A-Z][\w'’-]+)*,? \(?(?:19|20)\d{2}[a-z]?\b",
    )
    .expect("citation")
});
static AUTHOR_PREFIX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:\b[A-Z][\w'’-]+(?:,? (?:&|and) [A-Z][\w'’-]+)*,?\s+)$").expect("author prefix")
});
static YEAR_SUFFIX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:,?\s*\((?:19|20)\d{2}[a-z]?\)|,?\s*(?:19|20)\d{2}[a-z]?|\))")
        .expect("year suffix")
});
static REF_NUMBER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\.\.\s*\[(\d+)\]").expect("reference number"));

/// Moves inline citations in a triple-quoted docstring into a `NumPy`-style `References` section.
pub fn docstring_citation_fix(node: PyNode<'_>) -> Option<Vec<Edit>> {
    let source = node.source();
    if node.kind() != SynKind::String || !is_docstring(node.parent()?) {
        return None;
    }
    let raw = node.text();
    let quote_pos = raw.find(['"', '\''])?;
    let prefix = &raw[..quote_pos];
    if prefix
        .bytes()
        .any(|b| matches!(b.to_ascii_lowercase(), b'b' | b'f' | b't'))
    {
        return None;
    }
    let rest = &raw[quote_pos..];
    let quote = if rest.starts_with("\"\"\"") && rest.ends_with("\"\"\"") && rest.len() >= 6 {
        "\"\"\""
    } else if rest.starts_with("'''") && rest.ends_with("'''") && rest.len() >= 6 {
        "'''"
    } else {
        return None;
    };
    let raw_body = &rest[3..rest.len() - 3];
    let heading_pos = HEADING.find(raw_body).map(|m| m.start());
    let search_part = &raw_body[..heading_pos.unwrap_or(raw_body.len())];
    let mut spans: Vec<(usize, usize)> = Vec::new();
    for m in CITATION.find_iter(search_part) {
        let mut s = m.start();
        let mut e = m.end();
        if &search_part[s..e] == "et al."
            && let Some(prev) = AUTHOR_PREFIX.find(&search_part[..s])
        {
            s = prev.start();
        }
        if let Some(next) = YEAR_SUFFIX.find(&search_part[e..]) {
            e += next.end();
        }
        if let Some(last) = spans.last_mut()
            && s <= last.1
        {
            last.1 = last.1.max(e);
        } else {
            spans.push((s, e));
        }
    }
    if spans.is_empty() {
        return None;
    }
    let next_start = heading_pos.map_or(0, |h| {
        REF_NUMBER
            .captures_iter(&raw_body[h..])
            .filter_map(|c| raw_body[h..][c.get_group(1)?.range()].parse::<usize>().ok())
            .max()
            .unwrap_or(0)
    }) + 1;
    let mut rewritten = String::with_capacity(search_part.len());
    let mut entries = Vec::with_capacity(spans.len());
    let mut cursor = 0usize;
    for (offset, (s, e)) in spans.into_iter().enumerate() {
        let idx = next_start + offset;
        rewritten.push_str(&search_part[cursor..s]);
        let _ = write!(rewritten, "[{idx}]_");
        entries.push((idx, search_part[s..e].trim().to_owned()));
        cursor = e;
    }
    rewritten.push_str(&search_part[cursor..]);
    if CITATION.is_match(&rewritten) {
        return None;
    }
    let line_start = line_start(source, node.range().start);
    let prefix_ws = &source[line_start..node.range().start];
    let indent = if prefix_ws.bytes().all(|b| b == b' ' || b == b'\t') {
        prefix_ws
    } else {
        ""
    };
    let mut new_body = String::new();
    if let Some(h) = heading_pos {
        new_body.push_str(&rewritten);
        new_body.push_str(raw_body[h..].trim_end());
    } else {
        new_body.push_str(rewritten.trim_end());
        let _ = write!(new_body, "\n\n{indent}References\n{indent}----------");
    }
    for (idx, cite) in entries {
        let _ = write!(new_body, "\n{indent}.. [{idx}] {cite}");
    }
    let _ = write!(new_body, "\n{indent}");
    Some(vec![replace(
        node.range(),
        format!("{prefix}{quote}{new_body}{quote}"),
    )])
}

#[cfg(test)]
mod tests {
    use super::*;
    use xpd_python::SyntaxView;

    fn apply(source: &str, kind: SynKind, fix: fn(PyNode<'_>) -> Option<Vec<Edit>>) -> String {
        let view = SyntaxView::parse(source);
        let node = view
            .root(source)
            .dfs()
            .find(|node| node.kind() == kind)
            .expect("matched node");
        let edits = fix(node).expect("expected fix");
        let fixed = splice(source, &edits);
        assert!(xpd_python::parses_python(&fixed), "{fixed}");
        fixed
    }

    #[test]
    fn repeated_block_fix_collapses_string_affixes_and_assign_echoes() {
        let affix_src = "\
def build(df, out):
    out['alpha_mean'] = df['alpha_val'].mean()
    out['alpha_std'] = df['alpha_val'].std()
    out['beta_mean'] = df['beta_val'].mean()
    out['beta_std'] = df['beta_val'].std()
    out['gamma_mean'] = df['gamma_val'].mean()
    out['gamma_std'] = df['gamma_val'].std()
";
        let affix_fixed = apply(affix_src, SynKind::FunctionDefinition, repeated_block_fix);
        assert!(
            affix_fixed.contains("for part in (\"alpha\", \"beta\", \"gamma\"):"),
            "{affix_fixed}"
        );
        assert!(
            affix_fixed.contains("out[f'{part}_mean'] = df[f'{part}_val'].mean()"),
            "{affix_fixed}"
        );

        let echo_src = "\
def build(df):
    alpha_mean = df['alpha_val'].mean()
    alpha_std = df['alpha_val'].std() + alpha_mean
    beta_mean = df['beta_val'].mean()
    beta_std = df['beta_val'].std() + beta_mean
    gamma_mean = df['gamma_val'].mean()
    gamma_std = df['gamma_val'].std() + gamma_mean
    return df.assign(
        alpha_mean=alpha_mean,
        alpha_std=alpha_std,
        beta_mean=beta_mean,
        beta_std=beta_std,
        gamma_mean=gamma_mean,
        gamma_std=gamma_std,
    )
";
        let echo_fixed = apply(echo_src, SynKind::FunctionDefinition, repeated_block_fix);
        assert!(echo_fixed.contains("derived = {}"), "{echo_fixed}");
        assert!(
            echo_fixed.contains(
                "derived[f\"{part}_std\"] = df[f'{part}_val'].std() + derived[f\"{part}_mean\"]"
            ),
            "{echo_fixed}"
        );
        assert!(
            echo_fixed.contains("return df.assign(**derived)"),
            "{echo_fixed}"
        );
    }

    #[test]
    fn binds_keywords_and_preserves_loop_targets() {
        let source = "def show(rows):\n    render(1, names=[row.name for row in rows])\n";
        assert_eq!(
            apply(source, SynKind::ListComprehension, bind_argument),
            "def show(rows):\n    names = [row.name for row in rows]\n    render(1, names=names)\n"
        );
        let source = "def show(rows):\n    names = [\n        row.name for row in rows\n    ]\n    return names\n";
        assert_eq!(
            apply(source, SynKind::ListComprehension, single_loop),
            "def show(rows):\n    names = []\n    for row in rows:\n        names.append(row.name)\n    return names\n"
        );
    }

    #[test]
    fn dictionary_updates_keep_the_order_of_entries() {
        let source = "def combine(rows):\n    items = [{**row, 'id': 1} for row in rows]\n";
        assert_eq!(
            apply(source, SynKind::ListComprehension, merge_dicts),
            "def combine(rows):\n    items = []\n    for row in rows:\n        merged_item = {}\n        merged_item.update(row)\n        merged_item.update({'id': 1})\n        items.append(merged_item)\n"
        );
        let source = "def combine(rows):\n    items = {'first': 0, **{row.key: row.value for row in rows}}\n";
        assert_eq!(
            apply(source, SynKind::DictionarySplat, unpack_dict),
            "def combine(rows):\n    items = {'first': 0}\n    for row in rows:\n        items[row.key] = row.value\n"
        );
    }

    #[test]
    fn reversed_slices_use_the_count_from_the_selection() {
        for suffix in ["[::-1][:7]", "[-7:][::-1]"] {
            let source = format!("def f(x, idx):\n    return numpy.argsort(x){suffix}\n");
            let fixed = apply(&source, SynKind::Subscript, largest);
            assert!(fixed.contains("idx_2 = numpy.argpartition(values, -7)[-7:]"));
            assert!(fixed.contains("idx_2 = idx_2[numpy.argsort(values[idx_2])][::-1]"));
            assert!(fixed.contains(&format!("idx_2 = idx_2{suffix}")));
        }
    }

    #[test]
    fn citations_continue_existing_numbering_and_leave_references_alone() {
        let source = "def f():\n    \"\"\"See Smith et al. (2022) and Jones (2023).\n\n    References\n    ----------\n    .. [4] Shaw (2018)\n    \"\"\"\n";
        let fixed = apply(source, SynKind::String, docstring_citation_fix);
        assert_eq!(
            fixed,
            "def f():\n    \"\"\"See [5]_ and [6]_.\n\n    References\n    ----------\n    .. [4] Shaw (2018)\n    .. [5] Smith et al. (2022)\n    .. [6] Jones (2023)\n    \"\"\"\n"
        );
        let view = SyntaxView::parse(&fixed);
        let doc = view
            .root(&fixed)
            .dfs()
            .find(|node| node.kind() == SynKind::String)
            .unwrap();
        assert!(docstring_citation_fix(doc).is_none());
    }
}
