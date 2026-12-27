//! Structural Python autofixes for `NumPy`, Polars, and `SciPy` rules.

use std::collections::BTreeSet;
use std::ops::Range;

use xpd_fix::Edit;
use xpd_fix::build::{CallEditor, Render};
use xpd_fix::edit::{delete, insert, range_of, replace, text_of};
use xpd_fix::scope::{accepts_new_names, enclosing_scope, indent_of};
use xpd_python::authoring::fresh_name;
use xpd_python::query::{imports_of, is_bound, is_label, is_parameter_name, python_string_literal};
use xpd_python::{PyNode, SynField, SynKind};

use super::common::{
    SplitArgs, find_kw, full_stmt_removal_range, is_identifier_named, leaf_name,
    non_comment_children, rename_import_alias, replace_ranges, split_assign_stmt, split_call_args,
    statement_around, validate_edits,
};

fn call_args(call: PyNode<'_>) -> Option<SplitArgs<'_>> {
    if call
        .field(SynField::Arguments)?
        .named_children()
        .any(|arg| arg.kind() == SynKind::Comment)
    {
        return None;
    }
    split_call_args(call)
}

fn split_callee(callee: PyNode<'_>) -> Option<(Option<&str>, &str)> {
    let receiver = callee.field(SynField::Object).map(PyNode::text);
    Some((receiver, leaf_name(callee)?))
}

fn module_alias<'t>(node: PyNode<'t>, target: &str) -> Option<&'t str> {
    node.root()
        .dfs()
        .filter(|n| n.kind() == SynKind::ImportStatement)
        .flat_map(imports_of)
        .find_map(|(name, module)| (module == target).then_some(name))
}

fn is_identifier_use(node: PyNode<'_>, name: &str) -> bool {
    is_identifier_named(node, name) && !is_label(node)
}

fn count_identifier_uses(root: PyNode<'_>, name: &str) -> usize {
    root.dfs().filter(|n| is_identifier_use(*n, name)).count()
}

fn dedup_edits(mut edits: Vec<Edit>) -> Option<Vec<Edit>> {
    edits.sort_by_key(|edit| {
        let range = range_of(edit);
        (range.start, range.end)
    });
    edits.dedup();
    if edits
        .windows(2)
        .any(|pair| range_of(&pair[0]) == range_of(&pair[1]))
    {
        return None;
    }
    validate_edits(edits)
}

fn format_pos_and_kwargs(pos: &[PyNode<'_>], kw: &[(&str, PyNode<'_>)]) -> String {
    let mut args = String::new();
    for arg in pos {
        args.push_str(", ");
        args.push_str(arg.text());
    }
    for (name, value) in kw {
        args.push_str(", ");
        args.push_str(name);
        args.push('=');
        args.push_str(value.text());
    }
    args
}

fn loop_line_end(node: PyNode<'_>) -> Option<usize> {
    let source = node.source();
    let end = full_stmt_removal_range(node)?.end;
    Some(end - usize::from(source[..end].ends_with('\n')))
}

fn single_body_stmt(body: PyNode<'_>) -> Option<PyNode<'_>> {
    let mut stmts = body
        .named_children()
        .filter(|n| n.kind() != SynKind::Comment);
    let first = stmts.next()?;
    if stmts.next().is_some() {
        return None;
    }
    Some(first)
}

/// Returns whether `loop_node` contains any control-flow escape or nested scope that blocks vectorization.
fn loop_has_control_escape(loop_node: PyNode<'_>) -> bool {
    loop_node.dfs().any(|n| {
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
}

/// Checks whether `s` is a valid ASCII Python identifier and not a reserved keyword.
fn is_valid_py_ident(s: &str) -> bool {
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

/// Rewrites a string literal's file extension when it ends with one of `exts`.
fn replace_literal_ext(node: PyNode<'_>, exts: &[&str], new_ext: &str) -> Option<String> {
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

/// Rewrites `import numpy as X` to `import numpy as np` and updates non-shadowed references.
pub fn normalize_numpy_alias(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    if matched.kind() != SynKind::AliasedImport {
        return None;
    }
    let import_stmt = matched.parent()?;
    if import_stmt.kind() != SynKind::ImportStatement {
        return None;
    }
    let name_node = matched.field(SynField::Name)?;
    let alias_node = matched.field(SynField::Alias)?;
    if name_node.text() != "numpy" || alias_node.text() == "np" {
        return None;
    }
    rename_import_alias(import_stmt, alias_node, "np", alias_node.range(), "np")
}

/// Drops an unknown entry from a `scipy.optimize.minimize` options dictionary or `dict` call.
pub fn scipy_drop_unknown_option(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let container = matched.parent()?;
    let items = non_comment_children(container);
    let idx = items.iter().position(|item| *item == matched)?;
    let edit = match (matched.kind(), container.kind()) {
        (SynKind::KeywordArgument, SynKind::ArgumentList) => {
            CallEditor::new(container.parent()?)?.remove(idx, idx)?
        }
        (SynKind::Pair, SynKind::Dictionary) => delete_pair(container, &items, idx)?,
        _ => return None,
    };
    validate_edits(vec![edit])
}

fn delete_pair(dict: PyNode<'_>, items: &[PyNode<'_>], idx: usize) -> Option<Edit> {
    let source = dict.source();
    let pair = items[idx].range();
    let close = dict.range().end.checked_sub(1)?;
    let range = if items.len() == 1 {
        dict.range().start + 1..close
    } else if let Some(next) = items.get(idx + 1) {
        pair.start..next.range().start
    } else {
        let prev = items[idx - 1].range().end;
        let comma = prev + source[prev..pair.start].find(',')?;
        let tail = &source[pair.end..close];
        let trailing = tail.find(',').filter(|i| !tail[..*i].contains('#'));
        let keep_comma = dict.text().contains('\n') && tail.contains(',');
        comma + usize::from(keep_comma)..trailing.map_or(pair.end, |i| pair.end + i + 1)
    };
    (!source[range.clone()].contains('#')).then(|| delete(range))
}

fn has_import_from(root: PyNode<'_>, module: &str, symbol: &str) -> bool {
    root.named_children().any(|stmt| {
        stmt.kind() == SynKind::ImportFromStatement
            && stmt
                .field(SynField::ModuleName)
                .is_some_and(|m| m.text() == module)
            && stmt
                .field_children(SynField::Name)
                .any(|item| match item.kind() {
                    SynKind::DottedName => item.text() == symbol,
                    SynKind::AliasedImport => item
                        .field(SynField::Alias)
                        .is_some_and(|a| a.text() == symbol),
                    _ => false,
                })
    })
}

fn qualify_symbol(
    root: PyNode<'_>,
    prefix: Option<&str>,
    module: &str,
    symbol: &str,
    edits: &mut Vec<Edit>,
) -> Option<String> {
    if let Some(p) = prefix {
        return Some(format!("{p}.{symbol}"));
    }
    if has_import_from(root, module, symbol) {
        return Some(symbol.to_owned());
    }
    if root
        .dfs()
        .any(|n| is_identifier_named(n, symbol) && (is_bound(n) || is_parameter_name(n)))
    {
        return None;
    }
    let source = root.source();
    for stmt in root.named_children() {
        if stmt.kind() == SynKind::ImportFromStatement
            && stmt
                .field(SynField::ModuleName)
                .is_some_and(|m| m.text() == module)
            && !stmt.children().any(|c| c.kind() == SynKind::WildcardImport)
            && !stmt.dfs().any(|c| c.kind() == SynKind::Comment)
            && !stmt.text().contains('\n')
        {
            let Some(last) = stmt.field_children(SynField::Name).last() else {
                continue;
            };
            let pos = last.range().end;
            edits.push(insert(pos, format!(", {symbol}")));
            return Some(symbol.to_owned());
        }
    }
    let last_import = root
        .named_children()
        .filter(|n| {
            matches!(
                n.kind(),
                SynKind::ImportStatement | SynKind::ImportFromStatement
            )
        })
        .last();
    let offset = last_import.as_ref().map_or(0, |n| {
        let end = n.range().end;
        source
            .get(end..)
            .and_then(|s| s.find('\n'))
            .map_or(end, |off| end + off + 1)
    });
    let prefix = if last_import
        .as_ref()
        .is_some_and(|n| offset == n.range().end)
    {
        "\n"
    } else {
        ""
    };
    edits.push(insert(
        offset,
        format!("{prefix}from {module} import {symbol}\n"),
    ));
    Some(symbol.to_owned())
}

fn parse_range_call(node: PyNode<'_>) -> Option<Vec<PyNode<'_>>> {
    if node.kind() != SynKind::Call {
        return None;
    }
    let func = node.field(SynField::Function)?;
    if func.text() != "range" {
        return None;
    }
    let (pos, kw) = call_args(node)?;
    if !kw.is_empty() || pos.is_empty() || pos.len() > 3 {
        return None;
    }
    Some(pos)
}

fn text_with_edits(node: PyNode<'_>, mut edits: Vec<(Range<usize>, String)>) -> Option<String> {
    edits.sort_by_key(|(r, _)| (r.start, r.end));
    if edits.windows(2).any(|pair| pair[0].0.end > pair[1].0.start) {
        return None;
    }
    Some(replace_ranges(node.source(), node.range(), &edits))
}

fn extract_loop_var_and_iter(loop_node: PyNode<'_>) -> Option<(&str, PyNode<'_>)> {
    let (left, right) = if loop_node.kind() == SynKind::ForStatement {
        (
            loop_node.field(SynField::Left)?,
            loop_node.field(SynField::Right)?,
        )
    } else {
        let mut clauses = loop_node
            .named_children()
            .filter(|n| matches!(n.kind(), SynKind::ForInClause | SynKind::IfClause));
        let clause = clauses.next()?;
        if clause.kind() != SynKind::ForInClause || clauses.next().is_some() {
            return None;
        }
        (
            clause.field(SynField::Left)?,
            clause.field(SynField::Right)?,
        )
    };
    if left.kind() == SynKind::Identifier {
        return Some((left.text(), right));
    }
    if matches!(left.kind(), SynKind::PatternList | SynKind::TuplePattern)
        && right.kind() == SynKind::Call
        && right
            .field(SynField::Function)
            .is_some_and(|f| f.text() == "enumerate")
    {
        let mut vars = left.named_children();
        let first = vars.next()?;
        let second = vars.next()?;
        if vars.next().is_some() || first.kind() != SynKind::Identifier || second.text() != "_" {
            return None;
        }
        return Some((first.text(), right));
    }
    None
}

fn rewrite_loop_container(
    loop_node: PyNode<'_>,
    inner_expr: PyNode<'_>,
    idx_var: &str,
    vectorized: &str,
) -> Option<Edit> {
    if loop_node.kind() == SynKind::ListComprehension {
        let body = loop_node.field(SynField::Body)?;
        if body.range() != inner_expr.range() {
            return None;
        }
        return Some(replace(loop_node.range(), format!("{vectorized}.tolist()")));
    }
    if loop_node.kind() != SynKind::ForStatement {
        return None;
    }
    let stmt = single_body_stmt(loop_node.field(SynField::Body)?)?;
    if stmt.kind() != SynKind::ExpressionStatement {
        return None;
    }
    let expr = stmt.named_children().next()?;
    if expr.kind() == SynKind::Assignment {
        let lhs = expr.field(SynField::Left)?;
        let rhs = expr.field(SynField::Right)?;
        if rhs.range() != inner_expr.range() || lhs.kind() != SynKind::Subscript {
            return None;
        }
        if lhs.field(SynField::Subscript)?.text() != idx_var {
            return None;
        }
        let target = lhs.field(SynField::Value)?.text();
        return Some(replace(
            loop_node.range(),
            format!("{target}[:] = {vectorized}"),
        ));
    }
    if expr.kind() == SynKind::Call {
        let (Some(obj), method) = split_callee(expr.field(SynField::Function)?)? else {
            return None;
        };
        if method != "append" {
            return None;
        }
        let (pos, kw) = call_args(expr)?;
        if !kw.is_empty() || pos.len() != 1 || pos.first()?.range() != inner_expr.range() {
            return None;
        }
        return Some(replace(
            loop_node.range(),
            format!("{obj}.extend({vectorized}.tolist())"),
        ));
    }
    None
}

/// Vectorizes `sum(mat[i, idx[i]].item() for i in range(n))` and its non-`.item()` form into
/// `mat[np.arange(n), idx[:n]].sum().item()` or `.sum()`.
pub fn numpy_indexed_sum_loop(call: PyNode<'_>) -> Option<Vec<Edit>> {
    if call.kind() != SynKind::Call || call.field(SynField::Function)?.text() != "sum" {
        return None;
    }
    let generator = generator_argument(call)?;
    let (var, iter) = extract_loop_var_and_iter(generator)?;
    let range = parse_range_call(iter)?;
    let [n] = range.as_slice() else { return None };
    let body = generator.field(SynField::Body)?;
    let (subscript, suffix) = if body.kind() == SynKind::Call {
        let func = body.field(SynField::Function)?;
        let (pos, kw) = call_args(body)?;
        if func.field(SynField::Attribute)?.text() != "item" || !pos.is_empty() || !kw.is_empty() {
            return None;
        }
        (func.field(SynField::Object)?, ".sum().item()")
    } else {
        (body, ".sum()")
    };
    let mut subs = subscript.field_children(SynField::Subscript);
    let row = subs.next()?;
    let col = subs.next()?;
    if subs.next().is_some() || !is_identifier_named(row, var) || col.kind() != SynKind::Subscript {
        return None;
    }
    let mut indices = col.field_children(SynField::Subscript);
    if !is_identifier_named(indices.next()?, var) || indices.next().is_some() {
        return None;
    }
    let mat = subscript.field(SynField::Value)?;
    let idx = col.field(SynField::Value)?;
    if [mat, idx, *n]
        .into_iter()
        .any(|node| count_identifier_uses(node, var) != 0)
    {
        return None;
    }
    let np = module_alias(call, "numpy")?;
    let mat_expr = Render::new().operand(mat).finish();
    let idx_expr = Render::new().operand(idx).finish();
    let n_text = n.text();
    let text = format!("{mat_expr}[{np}.arange({n_text}), {idx_expr}[:{n_text}]]{suffix}");
    validate_edits(vec![replace(call.range(), text)])
}

fn generator_argument(call: PyNode<'_>) -> Option<PyNode<'_>> {
    let args = call.field(SynField::Arguments)?;
    if args.kind() == SynKind::GeneratorExpression {
        return Some(args);
    }
    let (pos, kw) = call_args(call)?;
    (kw.is_empty() && pos.len() == 1 && pos[0].kind() == SynKind::GeneratorExpression)
        .then(|| pos[0])
}

/// Replaces a row or column loop with a reduction along the corresponding array axis.
pub fn numpy_axis_reduce_loop(call: PyNode<'_>) -> Option<Vec<Edit>> {
    if call.kind() != SynKind::Call {
        return None;
    }
    let func = call.field(SynField::Function)?;
    let func_text = func.text();
    let loop_node = call.ancestors().find(|a| {
        matches!(
            a.kind(),
            SynKind::ForStatement
                | SynKind::ListComprehension
                | SynKind::DictionaryComprehension
                | SynKind::GeneratorExpression
        )
    })?;
    let (idx_var, iter_expr) = extract_loop_var_and_iter(loop_node)?;
    if func_text == "np.linalg.norm" || func_text == "numpy.linalg.norm" {
        return axis_reduce_norm(call, loop_node, idx_var, iter_expr);
    }
    if func_text == "np.corrcoef" || func_text == "numpy.corrcoef" {
        return axis_reduce_corrcoef(call, loop_node, idx_var, iter_expr);
    }
    if func
        .field(SynField::Attribute)
        .is_some_and(|attr| attr.text() == "sum")
        && call
            .field(SynField::Arguments)
            .is_some_and(|a| a.text().contains("axis"))
    {
        return None;
    }
    axis_reduce_column(call, loop_node, idx_var, iter_expr)
}

fn rewrite_call_with_keyword(
    call: PyNode<'_>,
    name: &str,
    value: &str,
    mut edits: Vec<(Range<usize>, String)>,
) -> Option<String> {
    let keyword = CallEditor::new(call)?.add_keyword(name, value)?;
    edits.push((range_of(&keyword), text_of(&keyword).to_owned()));
    text_with_edits(call, edits)
}

fn axis_reduce_column(
    call: PyNode<'_>,
    loop_node: PyNode<'_>,
    idx_var: &str,
    iter_expr: PyNode<'_>,
) -> Option<Vec<Edit>> {
    let mut sub_edits = Vec::new();
    let mut array_name = None;
    for node in call.dfs() {
        if node.kind() != SynKind::Subscript {
            continue;
        }
        let val = node.field(SynField::Value)?;
        let subs: Vec<PyNode<'_>> = node.field_children(SynField::Subscript).collect();
        if subs.len() == 2
            && subs[0].kind() == SynKind::Slice
            && subs[0].text() == ":"
            && subs[1].text() == idx_var
        {
            if array_name
                .replace(val.text())
                .is_some_and(|prev| prev != val.text())
            {
                return None;
            }
            sub_edits.push((node.range(), val.text().to_owned()));
        }
    }
    let arr = array_name?;
    if !is_column_range(iter_expr, arr) {
        return None;
    }
    if count_identifier_uses(call, idx_var) != sub_edits.len() {
        return None;
    }
    let adjusted = rewrite_call_with_keyword(call, "axis", "0", sub_edits)?;
    let repl = rewrite_loop_container(loop_node, call, idx_var, &adjusted)?;
    validate_edits(vec![repl])
}

fn is_column_range(iter_expr: PyNode<'_>, arr: &str) -> bool {
    parse_range_call(iter_expr)
        .is_some_and(|pos| pos.len() == 1 && pos[0].text() == format!("{arr}.shape[1]"))
}

fn axis_reduce_corrcoef(
    call: PyNode<'_>,
    loop_node: PyNode<'_>,
    idx_var: &str,
    iter_expr: PyNode<'_>,
) -> Option<Vec<Edit>> {
    let (pos, kw) = call_args(call)?;
    if !kw.is_empty() || pos.len() != 2 {
        return None;
    }
    let first = pos[0];
    let subs: Vec<PyNode<'_>> = first.field_children(SynField::Subscript).collect();
    if first.kind() != SynKind::Subscript
        || subs.len() != 2
        || subs[0].text() != ":"
        || subs[1].text() != idx_var
    {
        return None;
    }
    let arr = first.field(SynField::Value)?.text();
    let y = pos[1].text();
    if !is_column_range(iter_expr, arr) || count_identifier_uses(pos[1], idx_var) > 0 {
        return None;
    }
    let outer = call.parent()?;
    if outer.kind() != SynKind::Subscript {
        return None;
    }
    let outer_subs: Vec<PyNode<'_>> = outer.field_children(SynField::Subscript).collect();
    if outer_subs.len() != 2 {
        return None;
    }
    let pair = (outer_subs[0].text(), outer_subs[1].text());
    if !((pair.0 == "0" && pair.1 == "1") || (pair.0 == "1" && pair.1 == "0")) {
        return None;
    }
    let func_text = call.field(SynField::Function)?.text();
    let vec_expr = format!("{func_text}({arr}, {y}, rowvar=False)[-1, :-1]");
    let repl = rewrite_loop_container(loop_node, outer, idx_var, &vec_expr)?;
    validate_edits(vec![repl])
}

fn axis_reduce_norm(
    call: PyNode<'_>,
    loop_node: PyNode<'_>,
    idx_var: &str,
    iter_expr: PyNode<'_>,
) -> Option<Vec<Edit>> {
    let (pos, kw) = call_args(call)?;
    if pos.is_empty() || find_kw(&kw, "axis").is_some() {
        return None;
    }
    let first_arg = pos[0];
    let mut sub_edits = Vec::new();
    let mut arr_name = None;
    for node in first_arg.dfs() {
        if node.kind() != SynKind::Subscript {
            continue;
        }
        let subs: Vec<PyNode<'_>> = node.field_children(SynField::Subscript).collect();
        if subs.len() == 1 && subs[0].text() == idx_var {
            let val = node.field(SynField::Value)?.text();
            if arr_name.replace(val).is_some_and(|prev| prev != val) {
                return None;
            }
            sub_edits.push((node.range(), val.to_owned()));
        }
    }
    let arr = arr_name?;
    let range_args = parse_range_call(iter_expr)?;
    if range_args.len() != 1 {
        return None;
    }
    let bound = range_args[0].text();
    if bound != format!("len({arr})") && bound != format!("{arr}.shape[0]") {
        return None;
    }
    if count_identifier_uses(call, idx_var) != sub_edits.len() {
        return None;
    }
    let adjusted = rewrite_call_with_keyword(call, "axis", "1", sub_edits)?;
    let repl = rewrite_loop_container(loop_node, call, idx_var, &adjusted)?;
    validate_edits(vec![repl])
}

/// Rewrites matching reads and writes in the same scope to use the `.npy` format.
pub fn numpy_file_roundtrip(read_call: PyNode<'_>) -> Option<Vec<Edit>> {
    if read_call.kind() != SynKind::Call {
        return None;
    }
    let (Some(np_alias), read_fn) = split_callee(read_call.field(SynField::Function)?)? else {
        return None;
    };
    if !matches!(np_alias, "np" | "numpy") {
        return None;
    }
    let is_text = matches!(read_fn, "loadtxt" | "genfromtxt");
    let is_raw = read_fn == "fromfile";
    if !is_text && !is_raw {
        return None;
    }
    let format = if is_text {
        RoundtripFormat::Text
    } else {
        RoundtripFormat::Binary
    };
    let file_text = valid_roundtrip_read_file(read_call, format)?;
    let scope = enclosing_scope(read_call);
    if !accepts_new_names(scope) {
        return None;
    }
    let mut edits = Vec::new();
    let mut found_write = false;
    let mut first_read_start: Option<usize> = None;
    for node in scope.dfs() {
        if node.kind() != SynKind::Call {
            continue;
        }
        let Some((Some(obj), attr)) = node.field(SynField::Function).and_then(split_callee) else {
            continue;
        };
        let Some((pos, kw)) = call_args(node) else {
            continue;
        };
        if is_text && matches!(obj, "np" | "numpy") && attr == "savetxt" {
            if pos.len() == 2 && kw.is_empty() && pos[0].text() == file_text {
                found_write = true;
                let file_arg = rename_ext_expr(pos[0], ".npy", &mut edits, scope)?;
                edits.push(replace(
                    node.range(),
                    format!("{obj}.save({file_arg}, {})", pos[1].text()),
                ));
            }
        } else if is_raw
            && attr == "tofile"
            && pos.len() == 1
            && kw.is_empty()
            && pos[0].text() == file_text
        {
            found_write = true;
            let file_arg = rename_ext_expr(pos[0], ".npy", &mut edits, scope)?;
            edits.push(replace(
                node.range(),
                format!("{np_alias}.save({file_arg}, {obj})"),
            ));
        } else if ((is_text && matches!(attr, "loadtxt" | "genfromtxt"))
            || (is_raw && attr == "fromfile"))
            && matches!(obj, "np" | "numpy")
            && pos.first().is_some_and(|p| p.text() == file_text)
        {
            valid_roundtrip_read_file(node, format)?;
            first_read_start.get_or_insert(node.range().start);
            let file_arg = rename_ext_inline(pos[0], ".npy");
            edits.push(replace(node.range(), format!("{obj}.load({file_arg})")));
        }
    }
    if !found_write || first_read_start != Some(read_call.range().start) {
        return None;
    }
    dedup_edits(edits)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RoundtripFormat {
    Text,
    Binary,
}

fn valid_roundtrip_read_file(call: PyNode<'_>, format: RoundtripFormat) -> Option<String> {
    let (pos, kw) = call_args(call)?;
    let file_node = pos.first().copied()?;
    if format == RoundtripFormat::Text && (!kw.is_empty() || pos.len() != 1) {
        return None;
    }
    if format == RoundtripFormat::Binary
        && (pos.len() != 1 || kw.iter().any(|(k, _)| *k != "dtype"))
    {
        return None;
    }
    Some(file_node.text().to_owned())
}

fn rename_ext_inline(file_node: PyNode<'_>, new_ext: &str) -> String {
    if let Some(renamed) =
        replace_literal_ext(file_node, &[".txt", ".bin", ".dat", ".csv"], new_ext)
    {
        return renamed;
    }
    file_node.text().to_owned()
}

fn rename_ext_expr(
    file_node: PyNode<'_>,
    new_ext: &str,
    edits: &mut Vec<Edit>,
    scope: PyNode<'_>,
) -> Option<String> {
    if let Some(renamed) =
        replace_literal_ext(file_node, &[".txt", ".bin", ".dat", ".csv"], new_ext)
    {
        return Some(renamed);
    }
    let before = edits.len();
    if file_node.kind() == SynKind::Identifier {
        let var = file_node.text();
        for node in scope.dfs() {
            if node.kind() != SynKind::Assignment {
                continue;
            }
            if node.field(SynField::Left).is_some_and(|l| l.text() == var)
                && let Some(rhs) = node.field(SynField::Right)
            {
                for lit in rhs.dfs() {
                    if let Some(renamed) =
                        replace_literal_ext(lit, &[".txt", ".bin", ".dat", ".csv"], new_ext)
                    {
                        edits.push(replace(lit.range(), renamed));
                    }
                }
            }
        }
    }
    (edits.len() > before).then(|| file_node.text().to_owned())
}

/// Collects array pieces in a list and combines them once after the loop.
pub fn numpy_growth_in_loop(assign: PyNode<'_>) -> Option<Vec<Edit>> {
    if assign.kind() != SynKind::Assignment {
        return None;
    }
    let out_text = assign.field(SynField::Left)?.text();
    let call = assign.field(SynField::Right)?;
    let (Some(np_alias), op) = split_callee(call.field(SynField::Function)?)? else {
        return None;
    };
    if !matches!(np_alias, "np" | "numpy") || op == "stack" {
        return None;
    }
    let stmt = assign
        .parent()
        .filter(|p| p.kind() == SynKind::ExpressionStatement)?;
    let loop_node = stmt
        .ancestors()
        .find(|a| matches!(a.kind(), SynKind::ForStatement | SynKind::WhileStatement))?;
    if loop_has_control_escape(loop_node) {
        return None;
    }
    let indent = indent_of(loop_node)?;
    let after_loop = loop_line_end(loop_node)?;
    let (after_loop, newline) = if loop_node.source()[..after_loop].ends_with('\r') {
        (after_loop - 1, "\r\n")
    } else {
        (after_loop, "\n")
    };
    let (pos, kw) = call_args(call)?;
    let parts = fresh_name(assign, "parts");
    let (init_line, push_stmt, combine_op, extra_kw) =
        build_numpy_growth_parts(np_alias, op, out_text, &parts, &pos, &kw)?;
    validate_edits(vec![
        insert(
            loop_node.range().start,
            format!("{init_line}{newline}{indent}"),
        ),
        replace(assign.range(), push_stmt),
        insert(
            after_loop,
            format!("{newline}{indent}{out_text} = {np_alias}.{combine_op}({parts}{extra_kw})"),
        ),
    ])
}

fn build_numpy_growth_parts<'a>(
    np_alias: &str,
    op: &'a str,
    out_text: &str,
    parts: &str,
    pos: &[PyNode<'_>],
    kw: &[(&str, PyNode<'_>)],
) -> Option<(String, String, &'a str, String)> {
    if op == "append" {
        if pos.len() != 2 || pos[0].text() != out_text {
            return None;
        }
        let piece = pos[1].text();
        if find_kw(kw, "axis").is_some() {
            return Some((
                format!("{parts} = [{out_text}]"),
                format!("{parts}.append({piece})"),
                "concatenate",
                format_pos_and_kwargs(&[], kw),
            ));
        }
        return Some((
            format!("{parts} = [{np_alias}.ravel({out_text})]"),
            format!("{parts}.append({np_alias}.ravel({piece}))"),
            "concatenate",
            String::new(),
        ));
    }
    let seq = pos.first().copied()?;
    if !matches!(seq.kind(), SynKind::List | SynKind::Tuple) {
        return None;
    }
    let items: Vec<PyNode<'_>> = seq.named_children().collect();
    if items.len() < 2
        || items[0].text() != out_text
        || items.iter().any(|item| item.kind() == SynKind::ListSplat)
    {
        return None;
    }
    let push = if items.len() == 2 {
        format!("{parts}.append({})", items[1].text())
    } else {
        let rest: Vec<String> = items[1..].iter().map(|n| n.text().to_owned()).collect();
        format!("{parts}.extend([{}])", rest.join(", "))
    };
    Some((
        format!("{parts} = [{out_text}]"),
        push,
        op,
        format_pos_and_kwargs(&pos[1..], kw),
    ))
}

/// Broadcasts the label range against the data to compute all masks at once.
pub fn numpy_mask_per_label(comp: PyNode<'_>) -> Option<Vec<Edit>> {
    if comp.kind() != SynKind::ListComprehension {
        return None;
    }
    let args = comp
        .parent()
        .filter(|p| p.kind() == SynKind::ArgumentList)?;
    let outer_call = args.parent().filter(|p| p.kind() == SynKind::Call)?;
    let (pos, kw) = call_args(outer_call)?;
    if !kw.is_empty() || pos.len() != 1 || pos[0].range() != comp.range() {
        return None;
    }
    let (Some(np_alias), _) = split_callee(outer_call.field(SynField::Function)?)? else {
        return None;
    };
    let (label_var, iter_expr) = extract_loop_var_and_iter(comp)?;
    let range_args = parse_range_call(iter_expr)?;
    let arange = format!("{}[:, None]", range_to_arange(&range_args, np_alias));
    let body = comp.field(SynField::Body)?;
    let mut cmp_edits = Vec::new();
    for node in body.dfs() {
        if node.kind() != SynKind::ComparisonOperator {
            continue;
        }
        let parts: Vec<PyNode<'_>> = node.named_children().collect();
        if parts.len() != 2 {
            continue;
        }
        let op = comp.source()[parts[0].range().end..parts[1].range().start].trim();
        if op != "==" {
            continue;
        }
        if parts[1].text() == label_var {
            cmp_edits.push((node.range(), format!("{} == {arange}", parts[0].text())));
        } else if parts[0].text() == label_var {
            cmp_edits.push((node.range(), format!("{} == {arange}", parts[1].text())));
        }
    }
    if cmp_edits.is_empty() || count_identifier_uses(body, label_var) != cmp_edits.len() {
        return None;
    }
    let replaced = text_with_edits(body, cmp_edits)?;
    validate_edits(vec![replace(outer_call.range(), replaced)])
}

/// Replaces repeated scalar draws with a single draw using `size`.
pub fn numpy_random_draw_loop(loop_node: PyNode<'_>) -> Option<Vec<Edit>> {
    if loop_node.kind() != SynKind::ForStatement {
        return None;
    }
    if loop_node.field(SynField::Left)?.text() != "_" {
        return None;
    }
    let range_args = parse_range_call(loop_node.field(SynField::Right)?)?;
    if range_args.len() != 1 {
        return None;
    }
    let count = range_args[0].text();
    let stmt = single_body_stmt(loop_node.field(SynField::Body)?)?;
    if stmt.kind() != SynKind::ExpressionStatement {
        return None;
    }
    let append_call = stmt
        .named_children()
        .next()
        .filter(|n| n.kind() == SynKind::Call)?;
    let (Some(out_var), append_name) = split_callee(append_call.field(SynField::Function)?)? else {
        return None;
    };
    if append_name != "append" {
        return None;
    }
    let (app_pos, app_kw) = call_args(append_call)?;
    if !app_kw.is_empty() || app_pos.len() != 1 {
        return None;
    }
    let draw_call = app_pos[0];
    if draw_call.kind() != SynKind::Call {
        return None;
    }
    let (Some(_rng), draw_name) = split_callee(draw_call.field(SynField::Function)?)? else {
        return None;
    };
    let max_pos = match draw_name {
        "random" | "standard_normal" => 0,
        "exponential" | "poisson" | "choice" => 1,
        "uniform" | "normal" | "integers" | "lognormal" | "gamma" | "beta" | "binomial" => 2,
        _ => return None,
    };
    let (draw_pos, draw_kw) = call_args(draw_call)?;
    if draw_pos.len() > max_pos || find_kw(&draw_kw, "size").is_some() {
        return None;
    }
    if draw_name == "choice"
        && find_kw(&draw_kw, "replace").is_some_and(|v| v.kind() != SynKind::True)
    {
        return None;
    }
    let sized = rewrite_call_with_keyword(draw_call, "size", count, Vec::new())?;
    validate_edits(vec![replace(
        loop_node.range(),
        format!("{out_var}.extend({sized}.tolist())"),
    )])
}

/// Moves generator creation before the outermost loop in the same scope.
pub fn numpy_rng_in_loop(call: PyNode<'_>) -> Option<Vec<Edit>> {
    if call.kind() != SynKind::Call {
        return None;
    }
    let scope = enclosing_scope(call);
    if !accepts_new_names(scope) {
        return None;
    }
    let outermost_loop = call
        .ancestors()
        .take_while(|a| a.range() != scope.range())
        .filter(|a| {
            matches!(
                a.kind(),
                SynKind::ForStatement
                    | SynKind::WhileStatement
                    | SynKind::ListComprehension
                    | SynKind::SetComprehension
                    | SynKind::DictionaryComprehension
                    | SynKind::GeneratorExpression
            )
        })
        .last()?;
    let hoist_stmt = statement_around(outermost_loop)?;
    let indent = indent_of(hoist_stmt)?;
    if let Some(assign) = call.parent().filter(|p| p.kind() == SynKind::Assignment)
        && assign
            .field(SynField::Right)
            .is_some_and(|r| r.range() == call.range())
        && let Some(lhs) = assign
            .field(SynField::Left)
            .filter(|l| l.kind() == SynKind::Identifier)
        && let Some(assign_stmt) = assign
            .parent()
            .filter(|p| p.kind() == SynKind::ExpressionStatement)
        && let Some(block) = assign_stmt.parent().filter(|p| p.kind() == SynKind::Block)
        && block
            .named_children()
            .filter(|c| c.kind() != SynKind::Comment)
            .count()
            >= 2
    {
        let var = lhs.text();
        let bound_in_loop = outermost_loop
            .dfs()
            .filter(|n| is_identifier_named(*n, var) && is_bound(*n))
            .count();
        if bound_in_loop == 1 {
            return validate_edits(vec![
                insert(
                    hoist_stmt.range().start,
                    format!("{}\n{indent}", assign.text()),
                ),
                delete(full_stmt_removal_range(assign_stmt)?),
            ]);
        }
    }
    let var = fresh_name(call, "rng");
    validate_edits(vec![
        insert(
            hoist_stmt.range().start,
            format!("{var} = {}\n{indent}", call.text()),
        ),
        replace(call.range(), var),
    ])
}

/// Rewrites scalar element assignments as array or slice assignments.
pub fn numpy_element_loop(loop_node: PyNode<'_>) -> Option<Vec<Edit>> {
    if loop_node.field(SynField::Alternative).is_some()
        || loop_node.dfs().any(|node| {
            matches!(
                node.kind(),
                SynKind::ConditionalExpression
                    | SynKind::BooleanOperator
                    | SynKind::NotOperator
                    | SynKind::ElseClause
            ) || (node.kind() == SynKind::Call
                && node
                    .field(SynField::Function)
                    .is_some_and(|f| f.text() == "math.log")
                && call_args(node).is_none_or(|(pos, kw)| pos.len() != 1 || !kw.is_empty()))
        })
    {
        return None;
    }
    let np_alias = module_alias(loop_node, "numpy").unwrap_or("np");
    match loop_node.kind() {
        SynKind::WhileStatement => element_while_loop(loop_node, np_alias),
        SynKind::ForStatement => {
            let right = loop_node.field(SynField::Right)?;
            if right.kind() == SynKind::Call
                && let Some((Some(obj), attr)) =
                    right.field(SynField::Function).and_then(split_callee)
                && matches!(obj, "np" | "numpy")
            {
                if attr == "nditer" {
                    return element_nditer_loop(loop_node, right, np_alias);
                }
                if attr == "ndenumerate" {
                    return element_ndenumerate_loop(loop_node, right, np_alias);
                }
            }
            element_for_loop(loop_node, np_alias)
        }
        _ => None,
    }
}

fn element_for_loop(loop_node: PyNode<'_>, np_alias: &str) -> Option<Vec<Edit>> {
    let left = loop_node
        .field(SynField::Left)
        .filter(|l| l.kind() == SynKind::Identifier)?;
    let idx_var = left.text();
    let range_args = parse_range_call(loop_node.field(SynField::Right)?)?;
    let slice_str = range_to_slice(&range_args)?;
    let arange_expr = range_to_arange(&range_args, np_alias);
    let stmt = single_body_stmt(loop_node.field(SynField::Body)?)?;
    let (lhs, rhs) = split_assign_stmt(stmt)?;
    let lhs_vec = vectorize_lhs_subscript(lhs, idx_var, &slice_str)?;
    let rhs_vec = vectorize_element_expr(rhs, idx_var, &slice_str, &arange_expr, np_alias)?;
    validate_edits(vec![replace(
        loop_node.range(),
        format!("{lhs_vec} = {rhs_vec}"),
    )])
}

fn element_while_loop(loop_node: PyNode<'_>, np_alias: &str) -> Option<Vec<Edit>> {
    let cond = loop_node.field(SynField::Condition)?;
    if cond.kind() != SynKind::ComparisonOperator {
        return None;
    }
    let parts: Vec<PyNode<'_>> = cond.named_children().collect();
    if parts.len() != 2 || parts[0].kind() != SynKind::Identifier {
        return None;
    }
    if loop_node.source()[parts[0].range().end..parts[1].range().start].trim() != "<" {
        return None;
    }
    let idx_var = parts[0].text();
    let end_expr = parts[1].text();
    let body_node = loop_node.field(SynField::Body)?;
    let mut body_stmts = body_node
        .named_children()
        .filter(|n| n.kind() != SynKind::Comment);
    let first = body_stmts.next()?;
    let second = body_stmts.next()?;
    if body_stmts.next().is_some() || second.text() != format!("{idx_var} += 1") {
        return None;
    }
    let (initial, start) = split_assign_stmt(loop_node.prev()?)?;
    if initial.text() != idx_var {
        return None;
    }
    let start_text = start.text();
    let (slice_str, arange_expr) = if start_text == "0" {
        (
            format!(":{end_expr}"),
            format!("{np_alias}.arange({end_expr})"),
        )
    } else {
        (
            format!("{start_text}:{end_expr}"),
            format!("{np_alias}.arange({start_text}, {end_expr})"),
        )
    };
    let (lhs, rhs) = split_assign_stmt(first)?;
    let lhs_vec = vectorize_lhs_subscript(lhs, idx_var, &slice_str)?;
    let rhs_vec = vectorize_element_expr(rhs, idx_var, &slice_str, &arange_expr, np_alias)?;
    validate_edits(vec![replace(
        loop_node.range(),
        format!("{lhs_vec} = {rhs_vec}"),
    )])
}

fn element_nditer_loop(
    loop_node: PyNode<'_>,
    right: PyNode<'_>,
    np_alias: &str,
) -> Option<Vec<Edit>> {
    let iter_var = loop_node
        .field(SynField::Left)
        .filter(|l| l.kind() == SynKind::Identifier)?
        .text();
    let (pos, _) = call_args(right)?;
    if pos.len() != 1 {
        return None;
    }
    let arr_text = pos[0].text();
    let stmt = single_body_stmt(loop_node.field(SynField::Body)?)?;
    let (lhs, rhs) = split_assign_stmt(stmt)?;
    if lhs.text() != format!("{iter_var}[...]") && lhs.text() != format!("{iter_var}[()]") {
        return None;
    }

    let rhs_vec = substitute_scalar_var(rhs, iter_var, arr_text, np_alias)?;
    validate_edits(vec![replace(
        loop_node.range(),
        format!("{arr_text}[...] = {rhs_vec}"),
    )])
}

fn element_ndenumerate_loop(
    loop_node: PyNode<'_>,
    right: PyNode<'_>,
    np_alias: &str,
) -> Option<Vec<Edit>> {
    let left = loop_node.field(SynField::Left)?;
    if !matches!(left.kind(), SynKind::PatternList | SynKind::TuplePattern) {
        return None;
    }
    let vars: Vec<PyNode<'_>> = left.named_children().collect();
    if vars.len() != 2
        || vars[0].kind() != SynKind::Identifier
        || vars[1].kind() != SynKind::Identifier
    {
        return None;
    }
    let (idx_var, val_var) = (vars[0].text(), vars[1].text());
    let (pos, kw) = call_args(right)?;
    if pos.len() != 1 || !kw.is_empty() {
        return None;
    }
    if !matches!(
        pos[0].kind(),
        SynKind::Identifier | SynKind::Attribute | SynKind::Subscript
    ) {
        return None;
    }
    let src_text = pos[0].text();
    let stmt = single_body_stmt(loop_node.field(SynField::Body)?)?;
    let (lhs, rhs) = split_assign_stmt(stmt)?;
    if lhs.kind() != SynKind::Subscript || lhs.field(SynField::Subscript)?.text() != idx_var {
        return None;
    }
    let dst_text = lhs.field(SynField::Value)?.text();

    if count_identifier_uses(rhs, idx_var) > 0 {
        return None;
    }
    let rhs_vec = substitute_scalar_var(rhs, val_var, src_text, np_alias)?;
    validate_edits(vec![replace(
        loop_node.range(),
        format!("{dst_text}[...] = {rhs_vec}"),
    )])
}

fn range_to_slice(args: &[PyNode<'_>]) -> Option<String> {
    if args.iter().any(|arg| arg.kind() == SynKind::UnaryOperator)
        || args
            .get(2)
            .is_some_and(|step| step.kind() != SynKind::Integer || step.text() == "0")
    {
        return None;
    }
    match args {
        [stop] => Some(format!(":{}", stop.text())),
        [start, stop] => Some(format!("{}:{}", start.text(), stop.text())),
        [start, stop, stride] => Some(format!(
            "{}:{}:{}",
            start.text(),
            stop.text(),
            stride.text()
        )),
        _ => None,
    }
}

fn range_to_arange(args: &[PyNode<'_>], np_alias: &str) -> String {
    Render::new()
        .text(np_alias)
        .text(".arange(")
        .join(args.iter().copied(), ", ")
        .text(")")
        .finish()
}

fn vectorize_lhs_subscript(lhs: PyNode<'_>, idx_var: &str, slice_str: &str) -> Option<String> {
    if lhs.kind() != SynKind::Subscript {
        return None;
    }
    let subs: Vec<PyNode<'_>> = lhs.field_children(SynField::Subscript).collect();
    let mut edits = Vec::new();
    for sub in subs {
        if sub.kind() == SynKind::Identifier && sub.text() == idx_var {
            edits.push((sub.range(), slice_str.to_owned()));
        } else if count_identifier_uses(sub, idx_var) > 0 {
            return None;
        }
    }
    if edits.len() != 1 {
        return None;
    }
    text_with_edits(lhs, edits)
}

fn map_math_to_numpy(func_text: &str, np_alias: &str) -> Option<String> {
    if func_text == "abs" {
        return Some(format!("{np_alias}.abs"));
    }
    let rest = func_text.strip_prefix("math.")?;
    let mapped = match rest {
        "asin" => "arcsin",
        "acos" => "arccos",
        "atan" => "arctan",
        "atan2" => "arctan2",
        "asinh" => "arcsinh",
        "acosh" => "arccosh",
        "atanh" => "arctanh",
        "pow" => "power",
        other => other,
    };
    Some(format!("{np_alias}.{mapped}"))
}

fn vectorize_element_expr(
    rhs: PyNode<'_>,
    idx_var: &str,
    slice_str: &str,
    arange_expr: &str,
    np_alias: &str,
) -> Option<String> {
    let mut edits: Vec<(Range<usize>, String)> = Vec::new();
    let mut covered: Vec<Range<usize>> = Vec::new();
    for node in rhs.dfs() {
        if covered
            .iter()
            .any(|r| r.start <= node.range().start && node.range().end <= r.end)
        {
            continue;
        }
        if node.kind() == SynKind::Call {
            let fn_node = node.field(SynField::Function)?;
            let fn_text = fn_node.text();
            if matches!(fn_text, "min" | "max") {
                return None;
            }
            if let Some(mapped) = map_math_to_numpy(fn_text, np_alias) {
                edits.push((fn_node.range(), mapped));
            }
            continue;
        }
        if node.kind() == SynKind::Subscript {
            let subs: Vec<PyNode<'_>> = node.field_children(SynField::Subscript).collect();
            if subs.len() == 1 && subs[0].kind() == SynKind::Identifier && subs[0].text() == idx_var
            {
                let val = node.field(SynField::Value)?.text();
                edits.push((node.range(), format!("{val}[{slice_str}]")));
                covered.push(node.range());
                continue;
            }
            if count_identifier_uses(node, idx_var) > 0 {
                return None;
            }
        }
        if is_identifier_use(node, idx_var) {
            edits.push((node.range(), arange_expr.to_owned()));
            covered.push(node.range());
        }
    }
    text_with_edits(rhs, edits)
}

fn substitute_scalar_var(
    rhs: PyNode<'_>,
    var: &str,
    replacement: &str,
    np_alias: &str,
) -> Option<String> {
    let mut edits: Vec<(Range<usize>, String)> = Vec::new();
    for node in rhs.dfs() {
        if node.kind() == SynKind::Call {
            let fn_node = node.field(SynField::Function)?;
            let fn_text = fn_node.text();
            if matches!(fn_text, "min" | "max") {
                return None;
            }
            if let Some(mapped) = map_math_to_numpy(fn_text, np_alias) {
                edits.push((fn_node.range(), mapped));
            }
        } else if is_identifier_use(node, var) {
            edits.push((node.range(), replacement.to_owned()));
        }
    }
    if edits.is_empty() {
        return None;
    }
    text_with_edits(rhs, edits)
}

/// Replaces a recurrence with a cumulative operation, retaining the initial value.
pub fn numpy_recurrence_loop(loop_node: PyNode<'_>) -> Option<Vec<Edit>> {
    if loop_node.kind() != SynKind::ForStatement {
        return None;
    }
    let idx_var = loop_node
        .field(SynField::Left)
        .filter(|l| l.kind() == SynKind::Identifier)?
        .text();
    let range_args = parse_range_call(loop_node.field(SynField::Right)?)?;
    if range_args.len() != 2 || range_args[0].text() != "1" {
        return None;
    }
    let stop = range_args[1].text();
    let stmt = single_body_stmt(loop_node.field(SynField::Body)?)?;
    let (lhs, rhs) = split_assign_stmt(stmt)?;
    if lhs.kind() != SynKind::Subscript || lhs.field(SynField::Subscript)?.text() != idx_var {
        return None;
    }
    let out_name = lhs.field(SynField::Value)?.text();

    let prev_pattern = format!("{out_name}[{idx_var} - 1]");
    let np_alias = module_alias(loop_node, "numpy").unwrap_or("np");
    let (kind, other_node) = classify_recurrence_rhs(rhs, &prev_pattern)?;
    let src_slice = recurrence_source_slice(other_node, idx_var, stop)?;
    let expr = match kind {
        RecurrenceOp::Sum => format!("{out_name}[0] + {np_alias}.cumsum({src_slice})"),
        RecurrenceOp::Prod => format!("{out_name}[0] * {np_alias}.cumprod({src_slice})"),
        RecurrenceOp::Max => {
            format!("{np_alias}.maximum({out_name}[0], {np_alias}.maximum.accumulate({src_slice}))")
        }
        RecurrenceOp::Min => {
            format!("{np_alias}.minimum({out_name}[0], {np_alias}.minimum.accumulate({src_slice}))")
        }
    };
    validate_edits(vec![replace(
        loop_node.range(),
        format!("{out_name}[1:{stop}] = {expr}"),
    )])
}

#[derive(Clone, Copy)]
enum RecurrenceOp {
    Sum,
    Prod,
    Max,
    Min,
}

fn classify_recurrence_rhs<'t>(
    rhs: PyNode<'t>,
    prev_pat: &str,
) -> Option<(RecurrenceOp, PyNode<'t>)> {
    if rhs.kind() == SynKind::BinaryOperator {
        let left = rhs.field(SynField::Left)?;
        let right = rhs.field(SynField::Right)?;
        let op = rhs.source()[left.range().end..right.range().start].trim();
        let kind = match op {
            "+" => RecurrenceOp::Sum,
            "*" => RecurrenceOp::Prod,
            _ => return None,
        };
        if normalize_ws(left.text()) == prev_pat {
            return Some((kind, right));
        }
        if normalize_ws(right.text()) == prev_pat {
            return Some((kind, left));
        }
        return None;
    }
    if rhs.kind() == SynKind::Call {
        let fn_text = rhs.field(SynField::Function)?.text();
        let kind = match fn_text {
            "max" | "np.maximum" | "numpy.maximum" => RecurrenceOp::Max,
            "min" | "np.minimum" | "numpy.minimum" => RecurrenceOp::Min,
            _ => return None,
        };
        let (pos, kw) = call_args(rhs)?;
        if !kw.is_empty() || pos.len() != 2 {
            return None;
        }
        if normalize_ws(pos[0].text()) == prev_pat {
            return Some((kind, pos[1]));
        }
        if normalize_ws(pos[1].text()) == prev_pat {
            return Some((kind, pos[0]));
        }
    }
    None
}

fn recurrence_source_slice(node: PyNode<'_>, idx_var: &str, stop: &str) -> Option<String> {
    if node.kind() != SynKind::Subscript {
        return None;
    }
    let val = node.field(SynField::Value)?.text();
    let sub = node.field(SynField::Subscript)?;
    let sub_norm = normalize_ws(sub.text());
    if sub_norm == idx_var {
        return Some(format!("{val}[1:{stop}]"));
    }
    if sub_norm == format!("{idx_var} - 1") {
        if let Some(stem) = stop.strip_suffix(" + 1") {
            return Some(format!("{val}[:{stem}]"));
        }
        return Some(format!("{val}[:{stop} - 1]"));
    }
    None
}

fn normalize_ws(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Collects lazy frames together with `collect_all`.
pub fn polars_collect_in_loop(call: PyNode<'_>) -> Option<Vec<Edit>> {
    if call.kind() != SynKind::Call {
        return None;
    }
    let (Some(lf_expr), method) = split_callee(call.field(SynField::Function)?)? else {
        return None;
    };
    if method != "collect" {
        return None;
    }
    let (pos, kw) = call_args(call)?;
    if !pos.is_empty() {
        return None;
    }
    let pl_alias = module_alias(call, "polars").unwrap_or("pl");
    let kw_suffix = format_pos_and_kwargs(&[], &kw);
    let loop_node = call
        .ancestors()
        .find(|a| matches!(a.kind(), SynKind::ForStatement | SynKind::ListComprehension))?;
    if loop_node.kind() == SynKind::ListComprehension {
        let body = loop_node.field(SynField::Body)?;
        if body.range() != call.range() {
            return None;
        }
        let end = loop_node.range().end.checked_sub(1)?;
        let clauses = &call.source()[body.range().end..end];
        return validate_edits(vec![replace(
            loop_node.range(),
            format!("{pl_alias}.collect_all([{lf_expr}{clauses}]{kw_suffix})"),
        )]);
    }
    let stmt = single_body_stmt(loop_node.field(SynField::Body)?)?;
    if stmt.kind() != SynKind::ExpressionStatement {
        return None;
    }
    let inner = stmt.named_children().next()?;
    let left = loop_node.field(SynField::Left)?.text();
    let right = loop_node.field(SynField::Right)?.text();
    if inner.range() == call.range() {
        return validate_edits(vec![replace(
            loop_node.range(),
            format!("{pl_alias}.collect_all([{lf_expr} for {left} in {right}]{kw_suffix})"),
        )]);
    }
    if inner.kind() == SynKind::Call
        && let Some((Some(out), attr)) = inner.field(SynField::Function).and_then(split_callee)
        && attr == "append"
    {
        let (app_pos, app_kw) = call_args(inner)?;
        if app_kw.is_empty() && app_pos.len() == 1 && app_pos[0].range() == call.range() {
            return validate_edits(vec![replace(
                loop_node.range(),
                format!(
                    "{out}.extend({pl_alias}.collect_all([{lf_expr} for {left} in {right}]{kw_suffix}))"
                ),
            )]);
        }
    }
    None
}

/// Accumulates frames and concatenates them once after the loop.
pub fn polars_concat_in_loop(assign: PyNode<'_>) -> Option<Vec<Edit>> {
    if assign.kind() != SynKind::Assignment {
        return None;
    }
    let out_text = assign.field(SynField::Left)?.text();
    let call = assign
        .field(SynField::Right)
        .filter(|r| r.kind() == SynKind::Call)?;
    let fn_text = call.field(SynField::Function)?.text();
    let (pos, kw) = call_args(call)?;
    let seq = pos
        .first()
        .filter(|n| matches!(n.kind(), SynKind::List | SynKind::Tuple))?;
    let items: Vec<PyNode<'_>> = seq.named_children().collect();
    if items.len() != 2 || items[0].text() != out_text {
        return None;
    }
    let piece = items[1].text();
    let stmt = assign
        .parent()
        .filter(|p| p.kind() == SynKind::ExpressionStatement)?;
    let loop_node = stmt
        .ancestors()
        .find(|a| matches!(a.kind(), SynKind::ForStatement | SynKind::WhileStatement))?;
    if loop_has_control_escape(loop_node) || count_identifier_uses(loop_node, out_text) != 2 {
        return None;
    }
    let indent = indent_of(loop_node)?;
    let after_loop = loop_line_end(loop_node)?;
    let frames = fresh_name(assign, "frames");
    let extra = format_pos_and_kwargs(&pos[1..], &kw);
    validate_edits(vec![
        insert(
            loop_node.range().start,
            format!("{frames} = [{out_text}]\n{indent}"),
        ),
        replace(assign.range(), format!("{frames}.append({piece})")),
        insert(
            after_loop,
            format!("\n{indent}{out_text} = {fn_text}({frames}{extra})"),
        ),
    ])
}

/// Replaces a join on matching group keys with window expressions.
pub fn polars_groupby_join_over(join_call: PyNode<'_>) -> Option<Vec<Edit>> {
    if join_call.kind() != SynKind::Call {
        return None;
    }
    let (Some(df_text), join_attr) = split_callee(join_call.field(SynField::Function)?)? else {
        return None;
    };
    if join_attr != "join" {
        return None;
    }
    let (join_pos, join_kw) = call_args(join_call)?;
    if join_pos.len() > 3 {
        return None;
    }
    let agg_call = join_pos
        .first()
        .copied()
        .filter(|n| n.kind() == SynKind::Call)?;
    let how_arg = find_kw(&join_kw, "how").or_else(|| join_pos.get(2).copied());
    if let Some(how) = how_arg
        && !python_string_literal(how).is_some_and(|val| matches!(val.as_str(), "left" | "inner"))
    {
        return None;
    }
    if find_kw(&join_kw, "suffix").is_some()
        || find_kw(&join_kw, "left_on").is_some()
        || find_kw(&join_kw, "right_on").is_some()
    {
        return None;
    }
    let agg_fn = agg_call
        .field(SynField::Function)
        .filter(|f| f.kind() == SynKind::Attribute)?;
    if agg_fn.field(SynField::Attribute)?.text() != "agg" {
        return None;
    }
    let gb_call = agg_fn
        .field(SynField::Object)
        .filter(|o| o.kind() == SynKind::Call)?;
    let (Some(gb_df), gb_attr) = split_callee(gb_call.field(SynField::Function)?)? else {
        return None;
    };
    if gb_attr != "group_by" || gb_df != df_text {
        return None;
    }
    let (gb_pos, _gb_kw) = call_args(gb_call)?;
    if gb_pos.is_empty() {
        return None;
    }
    let on_node = find_kw(&join_kw, "on").or_else(|| join_pos.get(1).copied())?;
    let gb_keys = Render::new().join(gb_pos.iter().copied(), ", ").finish();
    if !join_keys_match(&gb_pos, on_node) {
        return None;
    }
    let (agg_pos, agg_kw) = call_args(agg_call)?;
    if agg_pos.is_empty() && agg_kw.is_empty() {
        return None;
    }
    let mut out_args = Vec::new();
    for expr in agg_pos {
        if expr.kind() != SynKind::Call || leaf_name(expr.field(SynField::Function)?)? != "alias" {
            return None;
        }
        out_args.push(apply_over_to_polars_expr(expr, &gb_keys));
    }
    for (k, v) in agg_kw {
        out_args.push(format!("{k}={}", apply_over_to_polars_expr(v, &gb_keys)));
    }
    validate_edits(vec![replace(
        join_call.range(),
        format!("{df_text}.with_columns({})", out_args.join(", ")),
    )])
}

fn polars_created_columns(args: PyNode<'_>) -> Option<Vec<String>> {
    let mut cols = Vec::new();
    for item in args
        .named_children()
        .filter(|c| c.kind() != SynKind::Comment)
    {
        if matches!(item.kind(), SynKind::ListSplat | SynKind::DictionarySplat) {
            return None;
        }
        if item.kind() == SynKind::KeywordArgument {
            cols.push(item.field(SynField::Name)?.text().to_owned());
            continue;
        }
        if item.kind() == SynKind::Call
            && let Some(func) = item
                .field(SynField::Function)
                .filter(|f| f.kind() == SynKind::Attribute)
            && func
                .field(SynField::Attribute)
                .is_some_and(|a| a.text() == "alias")
            && let Some((pos, _)) = call_args(item)
            && let Some(first) = pos.first().copied()
            && let Some(name) = python_string_literal(first)
        {
            cols.push(name);
            continue;
        }
        return None;
    }
    Some(cols)
}

fn polars_args_read_any(args: PyNode<'_>, created: &[String]) -> bool {
    for node in args.dfs() {
        if matches!(node.kind(), SynKind::ListSplat | SynKind::DictionarySplat) {
            return true;
        }
        if node.kind() == SynKind::Call
            && let Some(func) = node
                .field(SynField::Function)
                .filter(|f| f.kind() == SynKind::Attribute)
            && func
                .field(SynField::Attribute)
                .is_some_and(|a| matches!(a.text(), "all" | "exclude"))
        {
            return true;
        }
        if node.kind() == SynKind::Attribute
            && node.field(SynField::Object).and_then(leaf_name) == Some("col")
            && node
                .field(SynField::Attribute)
                .is_some_and(|attr| created.iter().any(|c| c == attr.text()))
        {
            return true;
        }
        if node.kind() == SynKind::String
            && let Some(val) = python_string_literal(node)
            && created.iter().any(|c| c == &val)
        {
            return true;
        }
        if node.kind() == SynKind::KeywordArgument
            && let Some(name) = node.field(SynField::Name)
            && created.iter().any(|c| c == name.text())
        {
            return true;
        }
    }
    false
}

/// Combines consecutive `with_columns` calls when the second does not read new columns.
pub fn polars_sequential_with_columns(outer: PyNode<'_>) -> Option<Vec<Edit>> {
    if outer.kind() != SynKind::Call {
        return None;
    }
    let outer_fn = outer
        .field(SynField::Function)
        .filter(|f| f.kind() == SynKind::Attribute)?;
    if outer_fn.field(SynField::Attribute)?.text() != "with_columns" {
        return None;
    }
    let inner = outer_fn
        .field(SynField::Object)
        .filter(|o| o.kind() == SynKind::Call)?;
    let inner_fn = inner
        .field(SynField::Function)
        .filter(|f| f.kind() == SynKind::Attribute)?;
    if inner_fn.field(SynField::Attribute)?.text() != "with_columns" {
        return None;
    }
    let receiver = inner_fn.field(SynField::Object)?;
    let inner_args = inner.field(SynField::Arguments)?;
    let outer_args = outer.field(SynField::Arguments)?;
    let created = polars_created_columns(inner_args)?;
    if polars_args_read_any(outer_args, &created) {
        return None;
    }
    let inner_has_kw = inner_args
        .named_children()
        .any(|c| c.kind() == SynKind::KeywordArgument);
    let outer_has_pos = outer_args
        .named_children()
        .any(|c| !matches!(c.kind(), SynKind::KeywordArgument | SynKind::Comment));
    if inner_has_kw && outer_has_pos {
        return None;
    }
    let one = outer
        .source()
        .get(inner_args.range().start + 1..inner_args.range().end.checked_sub(1)?)?
        .trim()
        .trim_end_matches(',');
    let two = outer
        .source()
        .get(outer_args.range().start + 1..outer_args.range().end.checked_sub(1)?)?
        .trim()
        .trim_end_matches(',');
    if one.is_empty() || two.is_empty() {
        return None;
    }
    validate_edits(vec![replace(
        outer.range(),
        format!("{}.with_columns({one}, {two})", receiver.text()),
    )])
}

fn join_keys_match(gb_pos: &[PyNode<'_>], on_node: PyNode<'_>) -> bool {
    if gb_pos.len() == 1 && gb_pos[0].text() == on_node.text() {
        return true;
    }
    if matches!(on_node.kind(), SynKind::List | SynKind::Tuple) {
        let on_items: Vec<String> = on_node
            .named_children()
            .map(|n| n.text().to_owned())
            .collect();
        let gb_items: Vec<String> = gb_pos.iter().map(|n| n.text().to_owned()).collect();
        return on_items == gb_items;
    }
    false
}

fn apply_over_to_polars_expr(expr: PyNode<'_>, gb_keys: &str) -> String {
    if expr.kind() == SynKind::Call
        && let Some(func) = expr
            .field(SynField::Function)
            .filter(|f| f.kind() == SynKind::Attribute)
        && func
            .field(SynField::Attribute)
            .is_some_and(|a| a.text() == "alias")
        && let Some(inner) = func.field(SynField::Object)
        && let Some(args) = expr.field(SynField::Arguments)
    {
        return format!("{}.over({gb_keys}).alias{}", inner.text(), args.text());
    }
    if matches!(
        expr.kind(),
        SynKind::Call | SynKind::Attribute | SynKind::Identifier
    ) {
        format!("{}.over({gb_keys})", expr.text())
    } else {
        format!("({}).over({gb_keys})", expr.text())
    }
}

/// Registers the frames referenced by a SQL query in an explicit `SQLContext`.
pub fn polars_sql_frame_globals(call: PyNode<'_>) -> Option<Vec<Edit>> {
    if call.kind() != SynKind::Call {
        return None;
    }
    let (pos, kw) = call_args(call)?;
    let query_node = pos.first().copied().or_else(|| find_kw(&kw, "query"))?;
    let sql_text = python_string_literal(query_node)?;
    if sql_text.contains("--") || sql_text.contains("/*") {
        return None;
    }
    let tables = extract_sql_table_names(&sql_text);
    if tables.is_empty() {
        return None;
    }
    let entries: Vec<String> = tables.iter().map(|t| format!("\"{t}\": {t}")).collect();
    let args_text = call.field(SynField::Arguments)?.text();
    let (prefix, _) = split_callee(call.field(SynField::Function)?)?;
    let mut edits = Vec::new();
    let ctx_expr = qualify_symbol(call.root(), prefix, "polars", "SQLContext", &mut edits)?;
    edits.push(replace(
        call.range(),
        format!(
            "{ctx_expr}(frames={{{}}}).execute{args_text}",
            entries.join(", ")
        ),
    ));
    validate_edits(edits)
}

fn extract_sql_table_names(sql: &str) -> Vec<String> {
    let tokens = tokenize_sql(sql);
    let mut ctes = BTreeSet::new();
    let mut i = 0;
    while i < tokens.len() {
        if tokens[i].eq_ignore_ascii_case("WITH") {
            let mut j = i + 1;
            while j + 1 < tokens.len() {
                if tokens[j + 1].eq_ignore_ascii_case("AS") && is_valid_py_ident(&tokens[j]) {
                    ctes.insert(tokens[j].to_ascii_lowercase());
                }
                if tokens[j].eq_ignore_ascii_case("SELECT") {
                    break;
                }
                j += 1;
            }
        }
        i += 1;
    }
    let mut seen = BTreeSet::new();
    let mut out = Vec::new();
    for pair in tokens.windows(2) {
        if (pair[0].eq_ignore_ascii_case("FROM") || pair[0].eq_ignore_ascii_case("JOIN"))
            && is_valid_py_ident(&pair[1])
            && !is_sql_keyword(&pair[1])
            && !ctes.contains(&pair[1].to_ascii_lowercase())
            && seen.insert(pair[1].clone())
        {
            out.push(pair[1].clone());
        }
    }
    out
}

fn tokenize_sql(sql: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_single = false;
    for ch in sql.chars() {
        if ch == '\'' {
            in_single = !in_single;
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            continue;
        }
        if in_single {
            continue;
        }
        if ch.is_ascii_alphanumeric() || ch == '_' {
            cur.push(ch);
        } else {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            if ch == '(' {
                out.push("(".to_owned());
            }
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn is_sql_keyword(s: &str) -> bool {
    matches!(
        s.to_ascii_uppercase().as_str(),
        "SELECT" | "WHERE" | "LATERAL" | "UNNEST" | "VALUES" | "TABLE"
    )
}

/// Sums a frame column directly instead of iterating over rows.
pub fn polars_row_iteration(sum_call: PyNode<'_>) -> Option<Vec<Edit>> {
    if sum_call.kind() != SynKind::Call {
        return None;
    }
    let gen_expr = generator_argument(sum_call)?;
    let (row_var, iter_call) = extract_loop_var_and_iter(gen_expr)?;
    if iter_call.kind() != SynKind::Call {
        return None;
    }
    let (Some(df_text), attr) = split_callee(iter_call.field(SynField::Function)?)? else {
        return None;
    };
    if attr != "iter_rows" {
        return None;
    }
    let (iter_pos, iter_kw) = call_args(iter_call)?;
    let named = iter_pos.first().is_some_and(|n| n.text() == "True")
        || find_kw(&iter_kw, "named").is_some_and(|n| n.text() == "True");
    let body = gen_expr.field(SynField::Body)?;
    if body.kind() != SynKind::Subscript || body.field(SynField::Value)?.text() != row_var {
        return None;
    }
    let sub = body.field(SynField::Subscript)?;
    let replacement = if named {
        python_string_literal(sub)?;
        format!("{df_text}[{}].sum()", sub.text())
    } else {
        if sub.kind() != SynKind::Integer {
            return None;
        }
        format!("{df_text}.to_series({}).sum()", sub.text())
    };
    validate_edits(vec![replace(sum_call.range(), replacement)])
}

/// Migrates interpolation calls and their spline consumers together.
pub fn scipy_legacy_interpolate(call: PyNode<'_>) -> Option<Vec<Edit>> {
    if call.kind() != SynKind::Call {
        return None;
    }
    let (prefix, func_name) = split_callee(call.field(SynField::Function)?)?;
    match func_name {
        "interp1d" => rewrite_interp1d(call, prefix),
        "UnivariateSpline" => rewrite_univariate_spline(call, prefix, "make_splrep"),
        "InterpolatedUnivariateSpline" => {
            rewrite_univariate_spline(call, prefix, "make_interp_spline")
        }
        "splev" | "splint" | "sproot" | "splder" | "splantider" => {
            rewrite_nested_spl_consumer(call, func_name, prefix)
        }
        "splrep" => rewrite_paired_splrep(call).or_else(|| rewrite_inline_splrep(call)),
        "Rbf" => rewrite_rbf(call, prefix),
        _ => None,
    }
}

fn rewrite_interp1d(call: PyNode<'_>, prefix: Option<&str>) -> Option<Vec<Edit>> {
    let (pos, kw) = call_args(call)?;
    if pos.len() < 2 || pos.len() > 3 {
        return None;
    }
    for (k, _) in &kw {
        if !matches!(*k, "kind" | "axis") {
            return None;
        }
    }
    let kind_node = pos.get(2).copied().or_else(|| find_kw(&kw, "kind"));
    let k_val = match kind_node {
        None => "1".to_owned(),
        Some(node) => {
            if let Some(s) = python_string_literal(node) {
                match s.as_str() {
                    "linear" | "slinear" => "1".to_owned(),
                    "quadratic" => "2".to_owned(),
                    "cubic" => "3".to_owned(),
                    _ => return None,
                }
            } else if node.kind() == SynKind::Integer
                && matches!(node.text(), "1" | "2" | "3" | "5")
            {
                node.text().to_owned()
            } else {
                return None;
            }
        }
    };
    let axis_val = find_kw(&kw, "axis").map_or("-1", PyNode::text);
    let mut edits = Vec::new();
    let root = call.root();
    let callee = qualify_symbol(
        root,
        prefix,
        "scipy.interpolate",
        "make_interp_spline",
        &mut edits,
    )?;
    edits.push(replace(
        call.range(),
        format!(
            "{callee}({}, {}, k={k_val}, axis={axis_val})",
            pos[0].text(),
            pos[1].text()
        ),
    ));
    validate_edits(edits)
}

fn rewrite_univariate_spline(
    call: PyNode<'_>,
    prefix: Option<&str>,
    target: &str,
) -> Option<Vec<Edit>> {
    let (pos, kw) = call_args(call)?;
    if pos.len() != 2 {
        return None;
    }
    let parent = call.parent()?;
    if parent.kind() != SynKind::Call || parent.field(SynField::Function)?.range() != call.range() {
        return None;
    }
    if target == "make_splrep" && find_kw(&kw, "s")?.kind() == SynKind::NoneLiteral {
        return None;
    }
    let allowed: &[&str] = if target == "make_splrep" {
        &["w", "k", "s"]
    } else {
        &["k"]
    };
    if kw.iter().any(|(k, _)| !allowed.contains(k)) {
        return None;
    }
    let mut edits = Vec::new();
    let callee = qualify_symbol(call.root(), prefix, "scipy.interpolate", target, &mut edits)?;
    let kw_str = format_pos_and_kwargs(&[], &kw);
    edits.push(replace(
        call.range(),
        format!("{callee}({}, {}{kw_str})", pos[0].text(), pos[1].text()),
    ));
    validate_edits(edits)
}

fn build_make_splrep_expr(splrep_call: PyNode<'_>, edits: &mut Vec<Edit>) -> Option<String> {
    let (prefix, name) = split_callee(splrep_call.field(SynField::Function)?)?;
    if name != "splrep" {
        return None;
    }
    let (pos, kw) = call_args(splrep_call)?;
    if pos.len() != 2 || kw.iter().any(|(k, _)| !matches!(*k, "w" | "k" | "s")) {
        return None;
    }
    let root = splrep_call.root();
    let callee = qualify_symbol(root, prefix, "scipy.interpolate", "make_splrep", edits)?;
    let kw_str = format_pos_and_kwargs(&[], &kw);
    Some(format!(
        "{callee}({}, {}{kw_str})",
        pos[0].text(),
        pos[1].text()
    ))
}

fn format_bspline_consumer(
    consumer: PyNode<'_>,
    func_name: &str,
    bspl_expr: &str,
    prefix: Option<&str>,
    edits: &mut Vec<Edit>,
) -> Option<String> {
    let (pos, kw) = call_args(consumer)?;
    match func_name {
        "splev" => {
            if pos.len() < 2 || pos.len() > 3 || kw.iter().any(|(k, _)| *k != "der") {
                return None;
            }
            let der = pos.get(2).copied().or_else(|| find_kw(&kw, "der"));
            match der {
                Some(d) => Some(format!("{bspl_expr}({}, nu={})", pos[0].text(), d.text())),
                None => Some(format!("{bspl_expr}({})", pos[0].text())),
            }
        }
        "splint" => {
            if pos.len() != 3 || !kw.is_empty() {
                return None;
            }
            Some(format!(
                "{bspl_expr}.integrate({}, {})",
                pos[0].text(),
                pos[1].text()
            ))
        }
        "sproot" => {
            if pos.len() != 1 || !kw.is_empty() {
                return None;
            }
            let root = consumer.root();
            let ppoly = qualify_symbol(root, prefix, "scipy.interpolate", "PPoly", edits)?;
            Some(format!("{ppoly}.from_spline({bspl_expr}).roots()"))
        }
        "splder" | "splantider" => {
            if pos.is_empty() || pos.len() > 2 || kw.iter().any(|(k, _)| *k != "n") {
                return None;
            }
            let method = if func_name == "splder" {
                "derivative"
            } else {
                "antiderivative"
            };
            let n_node = pos.get(1).copied().or_else(|| find_kw(&kw, "n"));
            match n_node {
                Some(n) => Some(format!("{bspl_expr}.{method}({})", n.text())),
                None => Some(format!("{bspl_expr}.{method}()")),
            }
        }
        _ => None,
    }
}

fn rewrite_nested_spl_consumer(
    call: PyNode<'_>,
    func_name: &str,
    prefix: Option<&str>,
) -> Option<Vec<Edit>> {
    let (pos, _) = call_args(call)?;
    let tck_idx = match func_name {
        "splev" => 1,
        "splint" => 2,
        "sproot" | "splder" | "splantider" => 0,
        _ => return None,
    };
    let tck_node = pos.get(tck_idx).copied()?;
    if tck_node.kind() != SynKind::Call {
        return None;
    }
    let mut edits = Vec::new();
    let bspl = build_make_splrep_expr(tck_node, &mut edits)?;
    let replaced = format_bspline_consumer(call, func_name, &bspl, prefix, &mut edits)?;
    edits.push(replace(call.range(), replaced));
    dedup_edits(edits)
}

fn rewrite_inline_splrep(call: PyNode<'_>) -> Option<Vec<Edit>> {
    let args_list = call
        .parent()
        .filter(|p| p.kind() == SynKind::ArgumentList)?;
    let outer = args_list.parent().filter(|p| p.kind() == SynKind::Call)?;
    let (c_prefix, c_name) = split_callee(outer.field(SynField::Function)?)?;
    if !matches!(
        c_name,
        "splev" | "splint" | "sproot" | "splder" | "splantider"
    ) {
        return None;
    }
    rewrite_nested_spl_consumer(outer, c_name, c_prefix)
}

fn rewrite_rbf(call: PyNode<'_>, prefix: Option<&str>) -> Option<Vec<Edit>> {
    let (pos, kw) = call_args(call)?;
    if pos.len() != 2 || !kw.is_empty() {
        return None;
    }
    let mut edits = Vec::new();
    let root = call.root();
    let rbf = qualify_symbol(
        root,
        prefix,
        "scipy.interpolate",
        "RBFInterpolator",
        &mut edits,
    )?;
    edits.push(replace(
        call.range(),
        format!("{rbf}({}[:, None], {})", pos[0].text(), pos[1].text()),
    ));
    validate_edits(edits)
}

fn rewrite_paired_splrep(call: PyNode<'_>) -> Option<Vec<Edit>> {
    let assign = call.parent().filter(|p| p.kind() == SynKind::Assignment)?;
    if assign.field(SynField::Right)?.range() != call.range() {
        return None;
    }
    let lhs = assign
        .field(SynField::Left)
        .filter(|l| l.kind() == SynKind::Identifier)?;
    let tck_var = lhs.text();
    let scope = enclosing_scope(call);
    if !accepts_new_names(scope) {
        return None;
    }
    let mut edits = Vec::new();
    let bspl_expr = build_make_splrep_expr(call, &mut edits)?;
    edits.push(replace(call.range(), bspl_expr));
    let mut consumer_count = 0usize;
    for node in scope.dfs() {
        if !is_identifier_use(node, tck_var) || node.range() == lhs.range() {
            continue;
        }
        if node.range().start < assign.range().end {
            return None;
        }
        let args_list = node
            .parent()
            .filter(|p| p.kind() == SynKind::ArgumentList)?;
        let consumer = args_list.parent().filter(|p| p.kind() == SynKind::Call)?;
        let (c_prefix, c_name) = split_callee(consumer.field(SynField::Function)?)?;
        let tck_idx = match c_name {
            "splev" => 1,
            "splint" => 2,
            "sproot" | "splder" | "splantider" => 0,
            _ => return None,
        };
        let (c_pos, _) = call_args(consumer)?;
        if c_pos.get(tck_idx).is_none_or(|n| n.range() != node.range()) {
            return None;
        }
        let replaced = format_bspline_consumer(consumer, c_name, tck_var, c_prefix, &mut edits)?;
        edits.push(replace(consumer.range(), replaced));
        consumer_count += 1;
    }
    if consumer_count == 0 {
        return None;
    }
    dedup_edits(edits)
}

/// Adapts the callback and time grid of `odeint` to `solve_ivp`.
pub fn scipy_legacy_odeint(call: PyNode<'_>) -> Option<Vec<Edit>> {
    if call.kind() != SynKind::Call {
        return None;
    }
    let (prefix, func_name) = split_callee(call.field(SynField::Function)?)?;
    if func_name != "odeint" {
        return None;
    }
    let (pos, kw) = call_args(call)?;
    if pos.len() != 3 {
        return None;
    }
    for (k, _) in &kw {
        if !matches!(*k, "args" | "tfirst" | "rtol" | "atol") {
            return None;
        }
    }
    if !matches!(pos[0].kind(), SynKind::Identifier | SynKind::Attribute) {
        return None;
    }
    let func_expr = pos[0].text();
    let y0_expr = pos[1].text();
    let t_expr = pos[2].text();
    let tfirst = find_kw(&kw, "tfirst").is_some_and(|n| n.text() == "True");
    let has_args = find_kw(&kw, "args").is_some();
    let fun_arg = if tfirst {
        func_expr.to_owned()
    } else if has_args {
        format!("lambda _t, _y, *_a: {func_expr}(_y, _t, *_a)")
    } else {
        format!("lambda _t, _y: {func_expr}(_y, _t)")
    };
    let np_alias = module_alias(call, "numpy").unwrap_or("np");
    let mut extra_kw = Vec::new();
    for (k, v) in &kw {
        if *k != "tfirst" {
            extra_kw.push(format!(", {k}={}", v.text()));
        }
    }
    let mut edits = Vec::new();
    let callee = qualify_symbol(
        call.root(),
        prefix,
        "scipy.integrate",
        "solve_ivp",
        &mut edits,
    )?;
    edits.push(replace(call.range(), format!(
            "{callee}({fun_arg}, ({t_expr}[0], {t_expr}[-1]), {np_alias}.atleast_1d({y0_expr}), t_eval={t_expr}{}).y.T",
            extra_kw.join("")
        )));
    validate_edits(edits)
}

/// Maps legacy optimizers to their modern solver and method.
pub fn scipy_legacy_optimize(call: PyNode<'_>) -> Option<Vec<Edit>> {
    if call.kind() != SynKind::Call {
        return None;
    }
    let (prefix, func_name) = split_callee(call.field(SynField::Function)?)?;
    let (target_fn, method) = match func_name {
        "fmin" => ("minimize", Some("Nelder-Mead")),
        "fmin_powell" => ("minimize", Some("Powell")),
        "fmin_cg" => ("minimize", Some("CG")),
        "fmin_bfgs" => ("minimize", Some("BFGS")),
        "fmin_l_bfgs_b" => ("minimize", Some("L-BFGS-B")),
        "fmin_ncg" => ("minimize", Some("Newton-CG")),
        "fmin_slsqp" => ("minimize", Some("SLSQP")),
        "fminbound" => ("minimize_scalar", Some("bounded")),
        "brent" => ("minimize_scalar", Some("brent")),
        "golden" => ("minimize_scalar", Some("golden")),
        "leastsq" => ("least_squares", None),
        "fsolve" => ("root", None),
        "broyden1" => ("root", Some("broyden1")),
        "broyden2" => ("root", Some("broyden2")),
        "newton_krylov" => ("root", Some("krylov")),
        "anderson" => ("root", Some("anderson")),
        "excitingmixing" => ("root", Some("excitingmixing")),
        "linearmixing" => ("root", Some("linearmixing")),
        "diagbroyden" => ("root", Some("diagbroyden")),
        _ => return None,
    };
    let (pos, kw) = call_args(call)?;
    if matches!(func_name, "leastsq" | "fmin_l_bfgs_b")
        && call.parent()?.kind() != SynKind::ExpressionStatement
    {
        return None;
    }
    if func_name == "fmin_l_bfgs_b"
        && find_kw(&kw, "approx_grad").is_none_or(|v| v.kind() != SynKind::True)
        && find_kw(&kw, "fprime").is_none_or(|v| v.kind() == SynKind::NoneLiteral)
    {
        return None;
    }
    let arg_str = build_optimize_args(func_name, target_fn, method, &pos, &kw)?;
    let mut edits = Vec::new();
    let callee = qualify_symbol(call.root(), prefix, "scipy.optimize", target_fn, &mut edits)?;
    edits.push(replace(call.range(), format!("{callee}({arg_str}).x")));
    validate_edits(edits)
}

fn build_optimize_args(
    func_name: &str,
    target_fn: &str,
    method: Option<&str>,
    pos: &[PyNode<'_>],
    kw: &[(&str, PyNode<'_>)],
) -> Option<String> {
    let mut parts = Vec::new();
    match target_fn {
        "minimize" => {
            if func_name == "fmin_ncg" {
                if pos.len() != 3 {
                    return None;
                }
                parts.push(pos[0].text().to_owned());
                parts.push(pos[1].text().to_owned());
                parts.push(format!("jac={}", pos[2].text()));
            } else {
                if pos.len() != 2 {
                    return None;
                }
                parts.push(pos[0].text().to_owned());
                parts.push(pos[1].text().to_owned());
            }
            for (k, v) in kw {
                match *k {
                    "args" | "tol" | "callback" => parts.push(format!("{k}={}", v.text())),
                    "fprime" => parts.push(format!("jac={}", v.text())),
                    "approx_grad" | "iprint" if func_name == "fmin_l_bfgs_b" => {}
                    _ => return None,
                }
            }
        }
        "least_squares" => {
            if pos.len() != 2 {
                return None;
            }
            parts.push(pos[0].text().to_owned());
            parts.push(pos[1].text().to_owned());
            for (k, v) in kw {
                match *k {
                    "args" => parts.push(format!("args={}", v.text())),
                    "Dfun" => parts.push(format!("jac={}", v.text())),
                    _ => return None,
                }
            }
        }
        "minimize_scalar" => {
            if func_name == "fminbound" {
                if pos.len() != 3 {
                    return None;
                }
                parts.push(pos[0].text().to_owned());
                parts.push(format!("bounds=({}, {})", pos[1].text(), pos[2].text()));
            } else {
                if pos.len() != 1 {
                    return None;
                }
                parts.push(pos[0].text().to_owned());
            }
            for (k, v) in kw {
                match *k {
                    "args" | "tol" => parts.push(format!("{k}={}", v.text())),
                    "brack" => parts.push(format!("bracket={}", v.text())),
                    _ => return None,
                }
            }
        }
        "root" => {
            if pos.len() != 2 {
                return None;
            }
            parts.push(pos[0].text().to_owned());
            parts.push(pos[1].text().to_owned());
            for (k, v) in kw {
                match *k {
                    "args" => parts.push(format!("args={}", v.text())),
                    "fprime" => parts.push(format!("jac={}", v.text())),
                    _ => return None,
                }
            }
        }
        _ => return None,
    }
    if let Some(m) = method {
        parts.push(format!("method=\"{m}\""));
    }
    Some(parts.join(", "))
}

/// Factors a loop-invariant matrix once and reuses the factorization.
pub fn scipy_solve_in_loop(call: PyNode<'_>) -> Option<Vec<Edit>> {
    if call.kind() != SynKind::Call {
        return None;
    }
    let (prefix, func_name) = split_callee(call.field(SynField::Function)?)?;
    if !matches!(func_name, "spsolve" | "solve") {
        return None;
    }
    let (pos, kw) = call_args(call)?;
    if pos.len() != 2 || !kw.is_empty() {
        return None;
    }
    let mat_text = pos[0].text();
    let rhs_text = pos[1].text();
    let scope = enclosing_scope(call);
    if !accepts_new_names(scope) {
        return None;
    }
    let loop_node = call
        .ancestors()
        .take_while(|a| a.range() != scope.range())
        .filter(|a| {
            matches!(
                a.kind(),
                SynKind::ForStatement
                    | SynKind::WhileStatement
                    | SynKind::ListComprehension
                    | SynKind::GeneratorExpression
            )
        })
        .last()?;
    if pos[0].kind() != SynKind::Identifier || count_identifier_uses(loop_node, mat_text) != 1 {
        return None;
    }
    let hoist_stmt = statement_around(loop_node)?;
    let indent = indent_of(hoist_stmt)?;
    let lu_var = fresh_name(call, "lu");
    let mut edits = Vec::new();
    if func_name == "spsolve" {
        let root = call.root();
        let splu_callee = qualify_symbol(root, prefix, "scipy.sparse.linalg", "splu", &mut edits)?;
        edits.push(insert(
            hoist_stmt.range().start,
            format!("{lu_var} = {splu_callee}({mat_text}.tocsc())\n{indent}"),
        ));
        edits.push(replace(call.range(), format!("{lu_var}.solve({rhs_text})")));
    } else {
        let mod_prefix = prefix?;
        edits.push(insert(
            hoist_stmt.range().start,
            format!("{lu_var} = {mod_prefix}.lu_factor({mat_text})\n{indent}"),
        ));
        edits.push(replace(
            call.range(),
            format!("{mod_prefix}.lu_solve({lu_var}, {rhs_text})"),
        ));
    }
    validate_edits(edits)
}

/// Computes statistics across columns with an axis argument or `corrwith`.
pub fn scipy_stats_in_column_loop(call: PyNode<'_>) -> Option<Vec<Edit>> {
    if call.kind() != SynKind::Call {
        return None;
    }
    let (_, func_name) = split_callee(call.field(SynField::Function)?)?;
    let loop_node = call.ancestors().find(|a| {
        matches!(
            a.kind(),
            SynKind::ForStatement
                | SynKind::ListComprehension
                | SynKind::DictionaryComprehension
                | SynKind::GeneratorExpression
        )
    })?;
    let (col_var, iter_expr) = extract_loop_var_and_iter(loop_node)?;
    let (outer_expr, field_suffix) = extract_stats_result_access(call);
    if matches!(func_name, "pearsonr" | "spearmanr" | "kendalltau") {
        return stats_corr_in_loop(
            call,
            func_name,
            outer_expr,
            field_suffix.as_deref(),
            loop_node,
            col_var,
            iter_expr,
        );
    }
    stats_axis_in_loop(
        call,
        outer_expr,
        field_suffix.as_deref(),
        loop_node,
        col_var,
        iter_expr,
    )
}

fn extract_stats_result_access(call: PyNode<'_>) -> (PyNode<'_>, Option<String>) {
    if let Some(parent) = call.parent() {
        if parent.kind() == SynKind::Attribute
            && parent
                .field(SynField::Object)
                .is_some_and(|o| o.range() == call.range())
            && let Some(attr) = parent.field(SynField::Attribute)
        {
            return (parent, Some(format!(".{}", attr.text())));
        }
        if parent.kind() == SynKind::Subscript
            && parent
                .field(SynField::Value)
                .is_some_and(|v| v.range() == call.range())
            && let Some(sub) = parent.field(SynField::Subscript)
        {
            return (parent, Some(format!("[{}]", sub.text())));
        }
    }
    (call, None)
}

fn stats_corr_in_loop(
    call: PyNode<'_>,
    func_name: &str,
    outer_expr: PyNode<'_>,
    field_suffix: Option<&str>,
    loop_node: PyNode<'_>,
    col_var: &str,
    iter_expr: PyNode<'_>,
) -> Option<Vec<Edit>> {
    let (pos, kw) = call_args(call)?;
    if !kw.is_empty() || pos.len() != 2 {
        return None;
    }
    let first = pos[0];
    let y_expr = pos[1];
    if count_identifier_uses(y_expr, col_var) > 0 || first.kind() != SynKind::Subscript {
        return None;
    }
    let subs: Vec<PyNode<'_>> = first.field_children(SynField::Subscript).collect();
    let container = first.field(SynField::Value)?.text();
    let is_stat = matches!(field_suffix, Some(".statistic" | "[0]" | ".correlation"));
    if subs.len() == 1 && subs[0].text() == col_var && is_stat {
        let method = match func_name {
            "pearsonr" => "pearson",
            "spearmanr" => "spearman",
            "kendalltau" => "kendall",
            _ => return None,
        };
        let iter_text = iter_expr.text();
        let series_expr = format!(
            "{container}[{iter_text}].corrwith({}, method=\"{method}\")",
            y_expr.text()
        );
        return wrap_stats_corrwith_loop(loop_node, outer_expr, col_var, &series_expr);
    }
    if subs.len() == 2
        && subs[0].text() == ":"
        && subs[1].text() == col_var
        && func_name == "pearsonr"
    {
        if !is_column_range(iter_expr, container) {
            return None;
        }
        let fn_text = call.field(SynField::Function)?.text();
        let suffix = field_suffix.unwrap_or("");
        let vec_expr = format!(
            "{fn_text}({container}, {}[:, None], axis=0){suffix}",
            y_expr.text()
        );
        let repl = rewrite_loop_container(loop_node, outer_expr, col_var, &vec_expr)?;
        return validate_edits(vec![repl]);
    }
    None
}

fn wrap_stats_corrwith_loop(
    loop_node: PyNode<'_>,
    outer_expr: PyNode<'_>,
    col_var: &str,
    series_expr: &str,
) -> Option<Vec<Edit>> {
    match loop_node.kind() {
        SynKind::DictionaryComprehension => {
            let body = loop_node.field(SynField::Body)?;
            if body.kind() != SynKind::Pair
                || body.field(SynField::Key)?.text() != col_var
                || body.field(SynField::Value)?.range() != outer_expr.range()
            {
                return None;
            }
            validate_edits(vec![replace(
                loop_node.range(),
                format!("{series_expr}.to_dict()"),
            )])
        }
        SynKind::ListComprehension => {
            if loop_node.field(SynField::Body)?.range() != outer_expr.range() {
                return None;
            }
            validate_edits(vec![replace(
                loop_node.range(),
                format!("{series_expr}.tolist()"),
            )])
        }
        SynKind::ForStatement => {
            let stmt = single_body_stmt(loop_node.field(SynField::Body)?)?;
            let (lhs, rhs) = split_assign_stmt(stmt)?;
            if rhs.range() != outer_expr.range()
                || lhs.kind() != SynKind::Subscript
                || lhs.field(SynField::Subscript)?.text() != col_var
            {
                return None;
            }
            let target = lhs.field(SynField::Value)?.text();
            validate_edits(vec![replace(
                loop_node.range(),
                format!("{target}.update({series_expr}.to_dict())"),
            )])
        }
        _ => None,
    }
}

fn stats_axis_in_loop(
    call: PyNode<'_>,
    outer_expr: PyNode<'_>,
    field_suffix: Option<&str>,
    loop_node: PyNode<'_>,
    col_var: &str,
    iter_expr: PyNode<'_>,
) -> Option<Vec<Edit>> {
    let (_, kw) = call_args(call)?;
    if find_kw(&kw, "axis").is_some() {
        return None;
    }
    let iter_text = iter_expr.text();
    let mut sub_edits = Vec::new();
    let mut is_col_names = false;
    for node in call.dfs() {
        if node.kind() != SynKind::Subscript {
            continue;
        }
        let subs: Vec<PyNode<'_>> = node.field_children(SynField::Subscript).collect();
        let val = node.field(SynField::Value)?.text();
        if subs.len() == 1 && subs[0].text() == col_var {
            is_col_names = true;
            sub_edits.push((node.range(), format!("{val}[{iter_text}]")));
        } else if subs.len() == 2 && subs[0].text() == ":" && subs[1].text() == col_var {
            if !is_column_range(iter_expr, val) {
                return None;
            }
            sub_edits.push((node.range(), val.to_owned()));
        }
    }
    if sub_edits.is_empty() || count_identifier_uses(call, col_var) != sub_edits.len() {
        return None;
    }
    let adjusted = rewrite_call_with_keyword(call, "axis", "0", sub_edits)?;
    let suffix = field_suffix.unwrap_or("");
    let vec_expr = format!("{adjusted}{suffix}");
    if loop_node.kind() == SynKind::DictionaryComprehension && is_col_names {
        let body = loop_node.field(SynField::Body)?;
        if body.kind() == SynKind::Pair
            && body.field(SynField::Key)?.text() == col_var
            && body.field(SynField::Value)?.range() == outer_expr.range()
        {
            return validate_edits(vec![replace(
                loop_node.range(),
                format!("dict(zip({iter_text}, {vec_expr}))"),
            )]);
        }
    }
    if loop_node.kind() == SynKind::ForStatement && is_col_names {
        let stmt = single_body_stmt(loop_node.field(SynField::Body)?)?;
        let (lhs, rhs) = split_assign_stmt(stmt)?;
        if rhs.range() == outer_expr.range()
            && lhs.kind() == SynKind::Subscript
            && lhs.field(SynField::Subscript)?.text() == col_var
        {
            let target = lhs.field(SynField::Value)?.text();
            return validate_edits(vec![replace(
                loop_node.range(),
                format!("{target}.update(dict(zip({iter_text}, {vec_expr})))"),
            )]);
        }
    }
    let repl = rewrite_loop_container(loop_node, outer_expr, col_var, &vec_expr)?;
    validate_edits(vec![repl])
}

/// Uses sorted slice starts to find the last value assigned at each position.
pub fn numpy_slice_fill_searchsorted(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    if matched.kind() != SynKind::ForStatement {
        return None;
    }
    let indent = indent_of(matched)?;
    let left = matched.field(SynField::Left)?;
    let right = matched
        .field(SynField::Right)
        .filter(|r| r.kind() == SynKind::Call)?;
    if leaf_name(right.field(SynField::Function)?) != Some("zip") {
        return None;
    }
    let left_vars: Vec<PyNode<'_>> = non_comment_children(left);
    let &[start_var, val_var] = left_vars.as_slice() else {
        return None;
    };
    let (zip_pos, _) = split_call_args(right)?;
    let &[starts_arg, vals_arg] = zip_pos.as_slice() else {
        return None;
    };
    let sequence = |node: PyNode<'_>| matches!(node.kind(), SynKind::Tuple | SynKind::List);
    if !sequence(starts_arg) || !sequence(vals_arg) {
        return None;
    }
    let starts = non_comment_children(starts_arg);
    let values = non_comment_children(vals_arg);
    if starts.len() != values.len() || values.iter().any(|v| v.kind() == SynKind::ListSplat) {
        return None;
    }
    let mut previous = 0;
    for start in starts {
        let offset = start.text().parse::<usize>().ok()?;
        if offset < previous {
            return None;
        }
        previous = offset;
    }
    let body = matched.field(SynField::Body)?;
    let body_stmts = non_comment_children(body);
    let &[stmt] = body_stmts.as_slice() else {
        return None;
    };
    let assign = stmt
        .named_children()
        .next()
        .filter(|n| n.kind() == SynKind::Assignment)?;
    let lhs = assign
        .field(SynField::Left)
        .filter(|l| l.kind() == SynKind::Subscript)?;
    let out_name = lhs.field(SynField::Value)?.text();
    let slice = lhs.field(SynField::Subscript)?;
    if slice.text() != format!("{}:", start_var.text()) {
        return None;
    }
    let np = module_alias(matched, "numpy").unwrap_or("np");
    let order = fresh_name(matched, "order");
    let starts_ord = fresh_name(matched, "starts_ord");
    let vals_ord = fresh_name(matched, "vals_ord");
    let idx = fresh_name(matched, "idx");
    let mask = fresh_name(matched, "mask");
    let rhs = assign.field(SynField::Right)?;
    let vals_expr = if rhs.kind() == SynKind::Identifier && rhs.text() == val_var.text() {
        format!("{np}.asarray({})", vals_arg.text())
    } else if rhs.kind() == SynKind::Subscript
        && rhs
            .field(SynField::Subscript)
            .is_some_and(|s| s.text() == val_var.text())
    {
        let arr = rhs.field(SynField::Value)?;
        format!(
            "{np}.asarray({})[{np}.asarray({})]",
            arr.text(),
            vals_arg.text()
        )
    } else {
        return None;
    };
    let starts_txt = starts_arg.text();
    let lines = [
        format!("{order} = {np}.argsort({starts_txt}, kind=\"stable\")"),
        format!("{indent}{starts_ord} = {np}.asarray({starts_txt})[{order}]"),
        format!("{indent}{vals_ord} = {vals_expr}[{order}]"),
        format!(
            "{indent}{idx} = {np}.searchsorted({starts_ord}, {np}.arange({out_name}.size), side=\"right\") - 1"
        ),
        format!("{indent}{mask} = {idx} >= 0"),
        format!("{indent}{out_name}[{mask}] = {vals_ord}[{idx}[{mask}]]"),
    ];
    validate_edits(vec![replace(matched.range(), lines.join("\n"))])
}

#[cfg(test)]
mod tests {
    use super::*;
    use xpd_fix::edit::splice;
    use xpd_python::SyntaxView;

    fn apply(
        source: &str,
        kind: SynKind,
        fixer: fn(PyNode<'_>) -> Option<Vec<Edit>>,
    ) -> Option<String> {
        let view = SyntaxView::parse(source);
        let node = view
            .root(source)
            .dfs()
            .find(|node| node.kind() == kind)
            .expect("matched node");
        let edits = fixer(node)?;
        Some(splice(source, &edits))
    }

    #[test]
    fn normalize_alias_skips_shadowed_references_and_rejects_collisions() {
        let src = "import numpy as npy\nnpy.zeros(1)\ndef f():\n    npy = other\n    return npy.zeros(2)\n";
        let expected =
            "import numpy as np\nnp.zeros(1)\ndef f():\n    npy = other\n    return npy.zeros(2)\n";
        assert_eq!(
            apply(src, SynKind::AliasedImport, normalize_numpy_alias).as_deref(),
            Some(expected)
        );
        let collision = "import numpy as npy\nnp = npy.zeros(1)\n";
        assert!(apply(collision, SynKind::AliasedImport, normalize_numpy_alias).is_none());
    }

    #[test]
    fn indexed_sum_preserves_scalar_conversion_and_checks_each_index() {
        for item in ["", ".item()"] {
            let src = format!("import numpy as xp\nsum(a[i, idx[i]]{item} for i in range(n))");
            let out = apply(&src, SynKind::Call, numpy_indexed_sum_loop).expect("vectorized sum");
            assert_eq!(
                out,
                format!("import numpy as xp\na[xp.arange(n), idx[:n]].sum(){item}")
            );
        }
        for expr in [
            "a[j, idx[i]] for i in range(n)",
            "a[i, idx[j]] for i in range(n)",
            "a[i, idx[i]] for i in range(i)",
            "a[i, idx[i][i]] for i in range(n)",
            "a[i, idx[i]] for i in range(n) if keep(i)",
        ] {
            let src = format!("import numpy as np\nsum({expr})");
            assert!(
                apply(&src, SynKind::Call, numpy_indexed_sum_loop).is_none(),
                "{expr}"
            );
        }
    }

    #[test]
    fn scipy_options_keep_other_entries_and_comments() {
        for (src, kind, expected) in [
            ("{'bad': 2, 'good': 1}", SynKind::Pair, Some("{'good': 1}")),
            (
                "dict(bad=2, good=1)",
                SynKind::KeywordArgument,
                Some("dict(good=1)"),
            ),
            ("{'bad': 2,  # why\n 'good': 1}", SynKind::Pair, None),
            (
                "dict(bad=2,  # why\n good=1)",
                SynKind::KeywordArgument,
                None,
            ),
        ] {
            assert_eq!(
                apply(src, kind, scipy_drop_unknown_option).as_deref(),
                expected
            );
        }
    }

    #[test]
    fn scipy_interpolation_adds_an_import_unless_the_name_is_taken() {
        let src = "from scipy.interpolate import interp1d\nf = interp1d(x, y, kind='cubic')\n";
        assert_eq!(
            apply(src, SynKind::Call, scipy_legacy_interpolate).as_deref(),
            Some(
                "from scipy.interpolate import interp1d, make_interp_spline\nf = make_interp_spline(x, y, k=3, axis=-1)\n"
            )
        );
        let conflict = format!("make_interp_spline = None\n{src}");
        assert!(apply(&conflict, SynKind::Call, scipy_legacy_interpolate).is_none());
    }

    #[test]
    fn polars_sql_registers_source_tables_but_skips_common_table_expressions() {
        let src = "import polars as pl\npl.sql('WITH x AS (SELECT * FROM data) SELECT * FROM x JOIN other')";
        assert_eq!(
            apply(src, SynKind::Call, polars_sql_frame_globals).as_deref(),
            Some(
                "import polars as pl\npl.SQLContext(frames={\"data\": data, \"other\": other}).execute('WITH x AS (SELECT * FROM data) SELECT * FROM x JOIN other')"
            )
        );
    }

    #[test]
    fn slice_fill_avoids_clobbering_locals_and_uses_numpy_alias() {
        let src = "import numpy as np\n\ndef f(out, starts, vals, idx, order):\n    for start, val in zip([1, 3], [4, 7]):\n        out[start:] = val\n    return idx, order\n";
        let root = SyntaxView::parse(src);
        let for_stmt = root
            .root(src)
            .dfs()
            .find(|n| n.kind() == SynKind::ForStatement)
            .expect("for statement");
        let edits = numpy_slice_fill_searchsorted(for_stmt).expect("edits");
        let out = splice(src, &edits);
        assert!(
            out.contains("order_2 = np.argsort([1, 3], kind=\"stable\")"),
            "{out}"
        );
        assert!(
            out.contains(
                "idx_2 = np.searchsorted(starts_ord, np.arange(out.size), side=\"right\") - 1"
            ),
            "{out}"
        );
        assert!(
            out.contains("mask = idx_2 >= 0\n    out[mask] = vals_ord[idx_2[mask]]"),
            "{out}"
        );
        assert!(out.ends_with("    return idx, order\n"), "{out}");

        let aliased = "import numpy as npy\n\ndef f(out, starts, vals):\n    for start, val in zip([1, 3], [4, 7]):\n        out[start:] = val\n";
        let root = SyntaxView::parse(aliased);
        let for_stmt = root
            .root(aliased)
            .dfs()
            .find(|n| n.kind() == SynKind::ForStatement)
            .expect("for statement");
        let edits = numpy_slice_fill_searchsorted(for_stmt).expect("edits");
        let out = splice(aliased, &edits);
        assert!(
            out.contains("order = npy.argsort([1, 3], kind=\"stable\")"),
            "{out}"
        );
        assert!(
            out.contains(
                "idx = npy.searchsorted(starts_ord, npy.arange(out.size), side=\"right\") - 1"
            ),
            "{out}"
        );
    }

    #[test]
    fn polars_groupby_join_over_rejects_nonliteral_and_non_left_inner_how() {
        let cases = [
            (
                "df.join(df.group_by(\"g\").agg(pl.col(\"x\").sum().alias(\"s\")), on=\"g\", how=how)",
                false,
            ),
            (
                "df.join(df.group_by(\"g\").agg(pl.col(\"x\").sum().alias(\"s\")), \"g\", how_var)",
                false,
            ),
            (
                "df.join(df.group_by(\"g\").agg(pl.col(\"x\").sum().alias(\"s\")), on=\"g\", how=\"semi\")",
                false,
            ),
            (
                "df.join(df.group_by(\"g\").agg(pl.col(\"x\").sum().alias(\"s\")), on=\"g\", how=\"left\")",
                true,
            ),
            (
                "df.join(df.group_by(\"g\").agg(pl.col(\"x\").sum().alias(\"s\")), on=\"g\")",
                true,
            ),
        ];
        for (src, expect_fix) in cases {
            let root = SyntaxView::parse(src);
            let call = root
                .root(src)
                .dfs()
                .find(|n| n.kind() == SynKind::Call)
                .expect("join call");

            let result = polars_groupby_join_over(call);
            assert_eq!(result.is_some(), expect_fix, "unexpected result for: {src}");
        }
    }

    #[test]
    fn axis_reduce_loop_requires_matching_array_column_bound() {
        let enum_src = "import numpy as np\n\ndef f(A, cols):\n    out = np.zeros(len(cols))\n    for j, _ in enumerate(cols):\n        out[j] = np.mean(A[:, j])\n    return out\n";
        let root = SyntaxView::parse(enum_src);
        let call = root
            .root(enum_src)
            .dfs()
            .find(|n| n.kind() == SynKind::Call && n.text().starts_with("np.mean"))
            .expect("mean call");
        assert!(numpy_axis_reduce_loop(call).is_none());

        let mismatch_src = "import numpy as np\n\ndef f(A, B):\n    return [np.mean(A[:, j]) for j in range(B.shape[1])]\n";
        let root = SyntaxView::parse(mismatch_src);
        let call = root
            .root(mismatch_src)
            .dfs()
            .find(|n| n.kind() == SynKind::Call && n.text().starts_with("np.mean"))
            .expect("mean call");
        assert!(numpy_axis_reduce_loop(call).is_none());

        let exact_src = "import numpy as np\n\ndef f(A):\n    out = np.zeros(A.shape[1])\n    for j in range(A.shape[1]):\n        out[j] = np.mean(A[:, j])\n    return out\n";
        let root = SyntaxView::parse(exact_src);
        let call = root
            .root(exact_src)
            .dfs()
            .find(|n| n.kind() == SynKind::Call && n.text().starts_with("np.mean"))
            .expect("mean call");
        let edits = numpy_axis_reduce_loop(call).expect("edits");
        let out = splice(exact_src, &edits);
        assert!(out.contains("out[:] = np.mean(A, axis=0)"), "{out}");

        let norm_src = "import numpy as np\n\ndef f(X, c):\n    out = np.zeros(len(X))\n    for i in range(len(X)):\n        out[i] = np.linalg.norm(X[i] - c)\n    return out\n";
        let root = SyntaxView::parse(norm_src);
        let call = root
            .root(norm_src)
            .dfs()
            .find(|n| n.kind() == SynKind::Call && n.text().starts_with("np.linalg.norm"))
            .expect("norm call");
        let edits = numpy_axis_reduce_loop(call).expect("edits");
        let out = splice(norm_src, &edits);
        assert!(
            out.contains("out[:] = np.linalg.norm(X - c, axis=1)"),
            "{out}"
        );
    }

    #[test]
    fn numpy_rng_in_loop_preserves_same_line_neighbors() {
        let with_before = "import numpy as np\ndef f(n):\n    total = 0\n    out = np.empty(n)\n    for i in range(n):\n        total += 1; rng = np.random.default_rng()\n        out[i] = rng.normal()\n    return total, out\n";
        let root = SyntaxView::parse(with_before);
        let call = root
            .root(with_before)
            .dfs()
            .find(|n| n.kind() == SynKind::Call && n.text() == "np.random.default_rng()")
            .expect("call match");
        assert!(numpy_rng_in_loop(call).is_none());

        let with_after = "import numpy as np\ndef f(n):\n    total = 0\n    out = np.empty(n)\n    for i in range(n):\n        rng = np.random.default_rng(); total += 1\n        out[i] = rng.normal()\n    return total, out\n";
        let root = SyntaxView::parse(with_after);
        let call = root
            .root(with_after)
            .dfs()
            .find(|n| n.kind() == SynKind::Call && n.text() == "np.random.default_rng()")
            .expect("call match");
        assert!(numpy_rng_in_loop(call).is_none());

        let own_line = "import numpy as np\ndef f(n):\n    out = np.empty(n)\n    for i in range(n):\n        rng = np.random.default_rng()\n        out[i] = rng.normal()\n    return out\n";
        let root = SyntaxView::parse(own_line);
        let call = root
            .root(own_line)
            .dfs()
            .find(|n| n.kind() == SynKind::Call && n.text() == "np.random.default_rng()")
            .expect("call match");
        let edits = numpy_rng_in_loop(call).expect("own-line rng hoist");
        let rewritten = splice(own_line, &edits);
        assert_eq!(
            rewritten,
            "import numpy as np\ndef f(n):\n    out = np.empty(n)\n    rng = np.random.default_rng()\n    for i in range(n):\n        out[i] = rng.normal()\n    return out\n"
        );
    }
}
