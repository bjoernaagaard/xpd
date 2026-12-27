//! Structural Python autofixes for scikit-learn, `XGBoost`, `LightGBM`, CVXPY, `DSPy`, and ML
//! rules.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use xpd_fix::Edit;
use xpd_fix::build::{CallEditor, add_parameter, call_around};
use xpd_fix::edit::{delete, insert, replace};
use xpd_fix::scope::{accepts_new_names, enclosing_scope, first_statement, indent_of};
use xpd_python::authoring::fresh_name;
use xpd_python::query::{
    is_bound, is_label, is_parameter_name, keyword_arg, python_string_literal,
};
use xpd_python::{PyNode, SynField, SynKind};

use super::common::{
    block_stmts, call_arg_nodes, callee_leaf, delete_statement_or_pass, find_binding_in_scope,
    find_kw, full_stmt_removal_range, import_binding, is_empty_list_init, is_identifier_named,
    is_non_var_identifier, leaf_name, non_comment_children, parse_append_call, positional_args,
    prev_stmt, replace_ranges, split_assign_stmt, split_call_args, statement_around,
    validate_edits,
};

/// The byte where the line of `stmt` ends. `None` when other code shares that line.
fn end_of_stmt_line(stmt: PyNode<'_>) -> Option<usize> {
    let line_end = full_stmt_removal_range(stmt)?.end;
    let before = &stmt.source()[..line_end];
    Some(before.strip_suffix('\n').unwrap_or(before).len())
}

/// Finds the nearest preceding sibling assignment `var = rhs` in the same block.
fn find_preceding_assign<'t>(stmt: PyNode<'t>, var: &str) -> Option<(PyNode<'t>, PyNode<'t>)> {
    stmt.prev_all().find_map(|prev| {
        let (left, right) = split_assign_stmt(prev)?;
        is_identifier_named(left, var).then_some((prev, right))
    })
}

/// Walks chained method calls back to the root constructor call whose leaf matches `predicate`.
fn unwrap_chained_call(node: PyNode<'_>, predicate: impl Fn(&str) -> bool) -> Option<PyNode<'_>> {
    let mut current = node;
    loop {
        if current.kind() != SynKind::Call {
            return None;
        }
        if callee_leaf(current).is_some_and(&predicate) {
            return Some(current);
        }
        let func = current.field(SynField::Function)?;
        if func.kind() != SynKind::Attribute {
            return None;
        }
        current = func.field(SynField::Object)?;
    }
}

/// Collects simple identifier targets from an assignment LHS (`a`, `a, b`, `(a, b)`).
fn unpack_target_names(node: PyNode<'_>) -> Option<Vec<&str>> {
    match node.kind() {
        SynKind::Identifier => Some(vec![node.text()]),
        SynKind::PatternList | SynKind::TuplePattern | SynKind::ListPattern => {
            let names: Option<Vec<&str>> = non_comment_children(node)
                .into_iter()
                .map(|child| (child.kind() == SynKind::Identifier).then(|| child.text()))
                .collect();
            names.filter(|names| !names.is_empty())
        }
        _ => None,
    }
}

/// Returns subscript indices of a `subscript` node (`a[i]` -> `[i]`, `a[:, j]` -> `[:, j]`).
fn subscript_indices(sub: PyNode<'_>) -> Vec<PyNode<'_>> {
    non_comment_children(sub).into_iter().skip(1).collect()
}

/// The identifiers `name` below `scope` that are no attribute and no keyword name.
fn value_refs<'t>(scope: PyNode<'t>, name: &str) -> impl Iterator<Item = PyNode<'t>> {
    scope
        .dfs()
        .filter(move |node| is_identifier_named(*node, name) && !is_label(*node))
}

/// Whether `scope` holds an identifier `name` that is no attribute and no keyword name.
fn refers_to(scope: PyNode<'_>, name: &str) -> bool {
    value_refs(scope, name).next().is_some()
}

/// The text of `node` with every value reference to `from` renamed to `to`.
fn substitute_identifier(node: PyNode<'_>, from: &str, to: &str) -> String {
    let edits: Vec<_> = value_refs(node, from)
        .map(|usage| (usage.range(), to.to_owned()))
        .collect();
    replace_ranges(node.source(), node.range(), &edits)
}

/// Re-indents a multi-line snippet from `from_indent` to `to_indent`, keeping line 0 unindented.
fn reindent_snippet(text: &str, from_indent: &str, to_indent: &str) -> String {
    let mut lines = text.split('\n');
    let mut out = lines.next().unwrap_or_default().to_owned();
    for line in lines {
        out.push('\n');
        if !line.trim().is_empty() {
            out.push_str(to_indent);
            out.push_str(line.strip_prefix(from_indent).unwrap_or(line));
        }
    }
    out
}

/// Indents every non-empty line of `text` by four spaces relative to its current text.
fn indent_block_text(text: &str) -> String {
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

/// Resolves the local import alias of `module_name` in the file of `node` (`cvxpy` -> `cp`).
fn module_import_alias<'t>(node: PyNode<'t>, module_name: &str) -> Option<&'t str> {
    node.root().dfs().find_map(|import| match import.kind() {
        SynKind::AliasedImport => {
            let names_module = import
                .field(SynField::Name)
                .is_some_and(|name| name.text() == module_name);
            let is_module_import = import
                .parent()
                .is_some_and(|parent| parent.kind() == SynKind::ImportStatement);
            (names_module && is_module_import)
                .then(|| import.field(SynField::Alias))?
                .map(PyNode::text)
        }
        SynKind::ImportStatement => import
            .named_children()
            .find(|child| child.kind() == SynKind::DottedName && child.text() == module_name)
            .map(PyNode::text),
        _ => None,
    })
}

/// Whether the file of `node` imports `symbol` with `from ... import ...`.
fn has_direct_import(node: PyNode<'_>, symbol: &str) -> bool {
    node.root()
        .dfs()
        .filter(|import| import.kind() == SynKind::ImportFromStatement)
        .flat_map(|import| import.named_children().skip(1))
        .any(|item| imports_as(item, symbol))
}

/// Whether the imported `item` binds `symbol`.
fn imports_as(item: PyNode<'_>, symbol: &str) -> bool {
    match item.kind() {
        SynKind::DottedName => item.text() == symbol,
        SynKind::AliasedImport => item
            .field(SynField::Alias)
            .is_some_and(|alias| alias.text() == symbol),
        _ => false,
    }
}

/// Whether an import in the file of `node` binds `name`.
fn has_imported_name(node: PyNode<'_>, name: &str) -> bool {
    node.root()
        .dfs()
        .any(|bound| is_identifier_named(bound, name) && import_binding(bound).is_some())
}

/// The edits that make `symbol` from `module` usable at module level: none when the file imports it
/// already. `None` when the file binds the name to something else.
fn ensure_from_import(root: PyNode<'_>, module: &str, symbol: &str) -> Option<Vec<Edit>> {
    let from_module: Vec<PyNode<'_>> = root
        .named_children()
        .filter(|stmt| {
            stmt.kind() == SynKind::ImportFromStatement
                && stmt
                    .field(SynField::ModuleName)
                    .is_some_and(|name| name.text() == module)
        })
        .collect();
    if from_module
        .iter()
        .flat_map(|stmt| stmt.field_children(SynField::Name))
        .any(|item| imports_as(item, symbol))
    {
        return Some(Vec::new());
    }
    if root.dfs().any(|node| {
        is_identifier_named(node, symbol) && (is_bound(node) || is_parameter_name(node))
    }) {
        return None;
    }
    let last_name = from_module
        .iter()
        .filter(|stmt| {
            !stmt.text().contains('\n')
                && !stmt
                    .dfs()
                    .any(|node| matches!(node.kind(), SynKind::WildcardImport | SynKind::Comment))
        })
        .find_map(|stmt| stmt.field_children(SynField::Name).last());
    if let Some(last_name) = last_name {
        return Some(vec![insert(last_name.range().end, format!(", {symbol}"))]);
    }
    let last_import = root
        .named_children()
        .filter(|node| {
            matches!(
                node.kind(),
                SynKind::ImportStatement | SynKind::ImportFromStatement
            )
        })
        .last();
    let statement = format!("from {module} import {symbol}\n");
    let Some(last_import) = last_import else {
        return Some(vec![insert(0, statement)]);
    };
    let end = last_import.range().end;
    let edit = match root.source()[end..].find('\n') {
        Some(newline) => insert(end + newline + 1, statement),
        None => insert(end, format!("\n{statement}")),
    };
    Some(vec![edit])
}

/// Wraps `LinearExplainer`'s masker argument with `shap.maskers.Independent(...)` and drops deprecated kwargs.
pub fn shap_linear_masker(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let editor = CallEditor::around(matched)?;
    let mut edits = editor.remove_keywords(&["feature_dependence", "feature_perturbation"])?;
    let unpacks_list = editor
        .arguments()
        .iter()
        .any(|item| item.kind() == SynKind::ListSplat);
    let masker = editor.value("masker").or_else(|| {
        let second = editor.positional().get(1).copied();
        second.filter(|_| !unpacks_list)
    })?;
    if !masker.text().contains("maskers.") {
        edits.push(replace(
            masker.range(),
            format!("shap.maskers.Independent({})", masker.text()),
        ));
    }
    validate_edits(edits)
}

/// Replaces non-positive `low` bounds in `skrub.choose_float` (`1e-4`) and `choose_int` (`1`).
pub fn skrub_choose_log_low(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let call = call_around(matched)?;
    let replacement = match callee_leaf(call)? {
        "choose_float" => "1e-4",
        "choose_int" => "1",
        _ => return None,
    };
    if keyword_arg(call, "low").is_some() {
        return validate_edits(vec![CallEditor::new(call)?.set_value("low", replacement)?]);
    }
    let args = call.field(SynField::Arguments)?;
    let items = non_comment_children(args);
    let first = positional_args(&items).first().copied()?;
    if first.text() == replacement {
        return None;
    }
    validate_edits(vec![replace(first.range(), replacement)])
}

/// Returns whether `leaf` names a `tslearn` scaler affected by `per_timeseries`.
fn is_tslearn_scaler(leaf: &str) -> bool {
    matches!(
        leaf,
        "TimeSeriesScalerMinMax" | "TimeSeriesScalerMeanVariance"
    )
}

/// Sets `per_timeseries=False` on a chained or previously bound `tslearn` scaler constructor.
pub fn tslearn_per_timeseries(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let call = call_around(matched)?;
    if callee_leaf(call).is_some_and(is_tslearn_scaler) {
        return validate_edits(vec![
            CallEditor::new(call)?.upsert_keyword("per_timeseries", "False")?,
        ]);
    }
    let func = call.field(SynField::Function)?;
    if func.kind() != SynKind::Attribute
        || func.field(SynField::Attribute)?.text() != "inverse_transform"
    {
        return None;
    }
    let obj = func.field(SynField::Object)?;
    let ctor = if obj.kind() == SynKind::Call {
        unwrap_chained_call(obj, is_tslearn_scaler)?
    } else if obj.kind() == SynKind::Identifier {
        let stmt = statement_around(call)?;
        let (_, assign) = find_binding_in_scope(stmt, obj.text())?;
        let rhs = assign.field(SynField::Right)?;
        unwrap_chained_call(rhs, is_tslearn_scaler)?
    } else {
        return None;
    };
    let ctor_args = ctor.field(SynField::Arguments)?;
    if ctor_args
        .named_children()
        .any(|arg| matches!(arg.kind(), SynKind::ListSplat | SynKind::DictionarySplat))
    {
        return None;
    }
    validate_edits(vec![
        CallEditor::new(ctor)?.upsert_keyword("per_timeseries", "False")?,
    ])
}

/// Maps a known invertible transform function node to its inverse expression string.
fn known_inverse_expr(func: PyNode<'_>) -> Option<String> {
    let (prefix, leaf) = match func.kind() {
        SynKind::Attribute => {
            let obj = func.field(SynField::Object)?.text();
            let attr = func.field(SynField::Attribute)?.text();
            (Some(obj), attr)
        }
        SynKind::Identifier => (None, func.text()),
        _ => return None,
    };
    let inverse = match leaf {
        "log1p" => "expm1",
        "log" => "exp",
        "log2" => "exp2",
        "arcsinh" => "sinh",
        "sqrt" => "square",
        _ => return None,
    };
    match prefix {
        Some(pkg @ ("np" | "numpy")) => Some(format!("{pkg}.{inverse}")),
        Some("math") if matches!(inverse, "expm1" | "exp" | "exp2") => {
            Some(format!("math.{inverse}"))
        }
        None => has_imported_name(func, inverse).then(|| inverse.to_owned()),
        _ => None,
    }
}

/// Adds `inverse_func=` to `FunctionTransformer` inside `GlobalSklearnTransformer` for known bijections.
pub fn mlforecast_known_inverse(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let outer = call_around(matched)?;
    let outer_args = outer.field(SynField::Arguments)?;
    let outer_items = non_comment_children(outer_args);
    let fn_call = keyword_arg(outer, "transformer")
        .or_else(|| positional_args(&outer_items).first().copied())?;
    if fn_call.kind() != SynKind::Call || callee_leaf(fn_call) != Some("FunctionTransformer") {
        return None;
    }
    let fn_args = fn_call.field(SynField::Arguments)?;
    let fn_items = non_comment_children(fn_args);
    if fn_items
        .iter()
        .any(|item| matches!(item.kind(), SynKind::ListSplat | SynKind::DictionarySplat))
    {
        return None;
    }
    let pos = positional_args(&fn_items);
    let func_expr = keyword_arg(fn_call, "func").or_else(|| pos.first().copied())?;
    let inverse = known_inverse_expr(func_expr)?;
    if keyword_arg(fn_call, "inverse_func").is_some() {
        return validate_edits(vec![
            CallEditor::new(fn_call)?.set_value("inverse_func", &inverse)?,
        ]);
    }
    if let Some(pos_inv) = pos.get(1).copied()
        && pos_inv.kind() == SynKind::NoneLiteral
    {
        return validate_edits(vec![replace(pos_inv.range(), inverse)]);
    }
    validate_edits(vec![
        CallEditor::new(fn_call)?.add_keyword("inverse_func", &inverse)?,
    ])
}

/// Resolves the `context` callee matching a `dspy.configure` or bare `configure` call.
fn resolve_dspy_context_callee(func: PyNode<'_>) -> Option<String> {
    match func.kind() {
        SynKind::Attribute => Some(format!("{}.context", func.field(SynField::Object)?.text())),
        SynKind::Identifier => {
            if has_imported_name(func, "context") {
                Some("context".to_owned())
            } else {
                has_imported_name(func, "dspy").then(|| "dspy.context".to_owned())
            }
        }
        _ => None,
    }
}

/// Rewrites `dspy.configure(...)` inside `forward()` to `with dspy.context(...):` and indents siblings.
pub fn dspy_configure_to_context(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let call = call_around(matched)?;
    let stmt = call.parent()?;
    if stmt.kind() != SynKind::ExpressionStatement || non_comment_children(stmt).len() != 1 {
        return None;
    }
    let block = stmt.parent()?;
    if block.kind() != SynKind::Block
        || !stmt
            .next_all()
            .any(|sibling| sibling.kind() != SynKind::Comment)
    {
        return None;
    }
    let ctx_callee = resolve_dspy_context_callee(call.field(SynField::Function)?)?;
    let args = call.field(SynField::Arguments)?;
    let indent = indent_of(stmt)?;
    let step = block
        .parent()
        .and_then(indent_of)
        .and_then(|parent_indent| indent.strip_prefix(parent_indent))
        .filter(|diff| !diff.is_empty())
        .unwrap_or("    ");
    let source = stmt.source();
    let stmt_end = stmt.range().end;
    let newline_rel = source[stmt_end..].find('\n')?;
    let tail = &source[stmt_end..stmt_end + newline_rel];
    if !tail.trim().is_empty() && !tail.trim_start().starts_with('#') {
        return None;
    }
    let after_newline = stmt_end + newline_rel + 1;
    let block_end = block.range().end;
    if block_end <= after_newline {
        return None;
    }
    if block.dfs().any(|n| {
        n.range().start >= after_newline && n.kind() == SynKind::String && n.text().contains('\n')
    }) {
        return None;
    }
    let mut rendered = format!("with {ctx_callee}{}:{tail}", args.text());
    for line in source[after_newline..block_end].split('\n') {
        rendered.push('\n');
        if !line.trim().is_empty() {
            rendered.push_str(step);
            rendered.push_str(line);
        }
    }
    validate_edits(vec![replace(stmt.range().start..block_end, rendered)])
}

/// Returns whether `leaf` names an `interpret` EBM estimator.
fn is_ebm_ctor(leaf: &str) -> bool {
    matches!(
        leaf,
        "ExplainableBoostingClassifier" | "ExplainableBoostingRegressor"
    )
}

/// Sets `interactions=0` on the `ExplainableBoosting*` constructor bound to `obj.monotonize(...)`.
pub fn ebm_zero_interactions(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let call = call_around(matched)?;
    let func = call.field(SynField::Function)?;
    if func.kind() != SynKind::Attribute || func.field(SynField::Attribute)?.text() != "monotonize"
    {
        return None;
    }
    let obj = func.field(SynField::Object)?;
    if obj.kind() != SynKind::Identifier {
        return None;
    }
    let stmt = statement_around(call)?;
    let (_, assign) = find_binding_in_scope(stmt, obj.text())?;
    let rhs = assign.field(SynField::Right)?;
    let ctor = unwrap_chained_call(rhs, is_ebm_ctor)?;
    validate_edits(vec![
        CallEditor::new(ctor)?.upsert_keyword("interactions", "0")?,
    ])
}

/// Checks whether `other_stmt` is an assignment to `m.predict_interval(x, ...)` or `m.predict_set(x, ...)`.
fn match_interval_assignment<'t>(
    other_stmt: PyNode<'t>,
    model_name: &str,
    x_text: &str,
) -> Option<PyNode<'t>> {
    if other_stmt.kind() != SynKind::ExpressionStatement {
        return None;
    }
    let assign = other_stmt.named_children().next()?;
    if assign.kind() != SynKind::Assignment {
        return None;
    }
    let rhs = assign.field(SynField::Right)?;
    if rhs.kind() != SynKind::Call {
        return None;
    }
    let func = rhs.field(SynField::Function)?;
    if func.kind() != SynKind::Attribute
        || !matches!(
            func.field(SynField::Attribute)?.text(),
            "predict_interval" | "predict_set"
        )
        || func.field(SynField::Object)?.text() != model_name
    {
        return None;
    }
    let args = rhs.field(SynField::Arguments)?;
    let items = non_comment_children(args);
    let first_arg = positional_args(&items).first().copied()?;
    (first_arg.text() == x_text).then_some(assign)
}

/// Returns whether statements strictly between `first` and `second` stay free of `names`.
fn interval_free_of(first: PyNode<'_>, second: PyNode<'_>, names: &[&str]) -> bool {
    let (start, end) = if first.range().end <= second.range().start {
        (first.range().end, second.range().start)
    } else {
        (second.range().end, first.range().start)
    };
    let Some(block) = first.parent() else {
        return false;
    };
    for child in block.named_children() {
        if child.kind() == SynKind::Comment
            || child.range().start < start
            || child.range().end > end
        {
            continue;
        }
        if child
            .dfs()
            .any(|node| node.kind() == SynKind::Identifier && names.contains(&node.text()))
        {
            return false;
        }
    }
    true
}

/// Builds the LHS rewrite on the paired `predict_interval`/`predict_set` assignment to bind `y_pred`.
fn rewrite_interval_lhs(
    other_left: PyNode<'_>,
    other_stmt: PyNode<'_>,
    y_pred: &str,
    edits: &mut Vec<Edit>,
) -> Option<()> {
    if matches!(
        other_left.kind(),
        SynKind::PatternList | SynKind::TuplePattern
    ) {
        let targets = non_comment_children(other_left);
        let [first_target, _] = targets.as_slice() else {
            return None;
        };
        if first_target.text() == "_" {
            edits.push(replace(first_target.range(), y_pred));
            return Some(());
        }
        return (first_target.text() == y_pred).then_some(());
    }
    if other_left.kind() != SynKind::Identifier || other_left.text() == "_" {
        return None;
    }
    let other_name = other_left.text();
    let scope = enclosing_scope(other_stmt);
    let is_subscripted = scope.dfs().any(|node| {
        node.kind() == SynKind::Subscript
            && node
                .field(SynField::Value)
                .is_some_and(|v| is_identifier_named(v, other_name))
    });
    if is_subscripted {
        return None;
    }
    edits.push(replace(
        other_left.range(),
        format!("{y_pred}, {other_name}"),
    ));
    Some(())
}

/// Collapses paired `m.predict(X)` and `m.predict_interval(X)`/`predict_set(X)` into one call.
pub fn mapie_collapse_predict_interval(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let pred_call = call_around(matched)?;
    let pred_func = pred_call.field(SynField::Function)?;
    if pred_func.kind() != SynKind::Attribute
        || pred_func.field(SynField::Attribute)?.text() != "predict"
    {
        return None;
    }
    let model_text = pred_func.field(SynField::Object)?.text();
    let pred_args = non_comment_children(pred_call.field(SynField::Arguments)?);
    let [x_arg] = pred_args.as_slice() else {
        return None;
    };
    if matches!(
        x_arg.kind(),
        SynKind::KeywordArgument | SynKind::ListSplat | SynKind::DictionarySplat
    ) {
        return None;
    }
    let x_text = x_arg.text();
    let pred_stmt = statement_around(pred_call)?;
    if pred_stmt.kind() != SynKind::ExpressionStatement {
        return None;
    }
    let pred_assign = pred_stmt.named_children().next()?;
    if pred_assign.kind() != SynKind::Assignment
        || pred_assign
            .field(SynField::Right)
            .is_none_or(|rhs| rhs.range() != pred_call.range())
    {
        return None;
    }
    let y_pred_node = pred_assign.field(SynField::Left)?;
    if y_pred_node.kind() != SynKind::Identifier {
        return None;
    }
    let y_pred = y_pred_node.text();
    let (other_stmt, other_assign) = pred_stmt
        .next_all()
        .chain(pred_stmt.prev_all())
        .find_map(|sib| Some((sib, match_interval_assignment(sib, model_text, x_text)?)))?;
    let adjacent = pred_stmt
        .next_all()
        .find(|n| n.kind() != SynKind::Comment)
        .is_some_and(|n| n.range() == other_stmt.range())
        || pred_stmt
            .prev_all()
            .find(|n| n.kind() != SynKind::Comment)
            .is_some_and(|n| n.range() == other_stmt.range());
    if !adjacent
        && (x_arg.kind() != SynKind::Identifier
            || !interval_free_of(pred_stmt, other_stmt, &[y_pred, model_text, x_text]))
    {
        return None;
    }
    let mut edits = vec![delete_statement_or_pass(pred_stmt)?];
    rewrite_interval_lhs(
        other_assign.field(SynField::Left)?,
        other_stmt,
        y_pred,
        &mut edits,
    )?;
    validate_edits(edits)
}

/// Adds `seed=0` to unseeded `pymoo.optimize.minimize(...)` calls (removing
/// `np.random.seed(...)`) or rewrites global `np.random.<fn>` calls inside `_do(...)` to use
/// `random_state`.
pub fn pymoo_seed_minimize(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let call = call_around(matched)?;
    let func = call.field(SynField::Function)?;
    let func_text = func.text();
    if func_text.ends_with(".random.seed") {
        return pymoo_seed_minimize_doc1(call);
    }
    pymoo_operator_random_state(call, func)
}

fn pymoo_seed_minimize_doc1(seed_call: PyNode<'_>) -> Option<Vec<Edit>> {
    let seed_stmt = seed_call.parent()?;
    if seed_stmt.kind() != SynKind::ExpressionStatement
        || non_comment_children(seed_stmt).len() != 1
    {
        return None;
    }
    let scope = enclosing_scope(seed_stmt);
    let mut edits = Vec::new();
    for node in scope.dfs() {
        if node.kind() != SynKind::Call || callee_leaf(node) != Some("minimize") {
            continue;
        }
        if node.field(SynField::Function)?.kind() != SynKind::Identifier {
            return None;
        }
        let Some(args) = node.field(SynField::Arguments) else {
            continue;
        };
        let items = non_comment_children(args);
        let skip = items.iter().any(|item| {
            matches!(item.kind(), SynKind::ListSplat | SynKind::DictionarySplat)
                || item.kind() == SynKind::KeywordArgument
                    && item.field(SynField::Name).is_some_and(|n| {
                        matches!(n.text(), "seed" | "random_state" | "random_seed")
                    })
        });
        if skip {
            continue;
        }
        edits.push(CallEditor::new(node)?.add_keyword("seed", "0")?);
    }
    if edits.is_empty() {
        return None;
    }
    edits.push(delete_statement_or_pass(seed_stmt)?);
    validate_edits(edits)
}

fn pymoo_operator_random_state(call: PyNode<'_>, func: PyNode<'_>) -> Option<Vec<Edit>> {
    if func.kind() != SynKind::Attribute {
        return None;
    }
    let obj = func.field(SynField::Object)?;
    if !matches!(obj.text(), "np.random" | "numpy.random") {
        return None;
    }
    let do_fn = call.ancestors().find(|anc| {
        anc.kind() == SynKind::FunctionDefinition
            && anc.field(SynField::Name).is_some_and(|n| n.text() == "_do")
    })?;
    let params = do_fn.field(SynField::Parameters)?;
    let mut edits = vec![replace(obj.range(), "random_state")];
    let has_rs = params
        .dfs()
        .any(|n| n.kind() == SynKind::Identifier && n.text() == "random_state");
    if !has_rs {
        edits.push(add_parameter(do_fn, "random_state=None")?);
    }
    validate_edits(edits)
}

/// Returns whether `leaf` names a linear estimator paired with `MonotonicSplineTransformer`.
fn is_sklego_linear_estimator(leaf: &str) -> bool {
    matches!(
        leaf,
        "LinearRegression"
            | "Ridge"
            | "Lasso"
            | "LassoCV"
            | "ElasticNet"
            | "ElasticNetCV"
            | "LADRegression"
            | "QuantileRegression"
            | "ImbalancedLinearRegression"
    )
}

/// Sets `positive=True` on the downstream linear estimator in a `MonotonicSplineTransformer` pipeline.
pub fn sklego_spline_positive(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let spline_call = call_around(matched)?;
    let pipeline_call = spline_call.ancestors().find(|ancestor| {
        ancestor.kind() == SynKind::Call
            && callee_leaf(*ancestor).is_some_and(|leaf| {
                matches!(
                    leaf,
                    "Pipeline" | "make_pipeline" | "DebugPipeline" | "make_debug_pipeline"
                )
            })
    })?;
    let args = pipeline_call.field(SynField::Arguments)?;
    let mut edits = Vec::new();
    for node in args.dfs() {
        if node.kind() != SynKind::Call || node.range().start <= spline_call.range().end {
            continue;
        }
        if callee_leaf(node).is_none_or(|leaf| !is_sklego_linear_estimator(leaf)) {
            continue;
        }
        if keyword_arg(node, "positive").is_some_and(|v| v.text() == "True") {
            continue;
        }
        edits.push(CallEditor::new(node)?.upsert_keyword("positive", "True")?);
    }
    validate_edits(edits)
}

/// Increments an odd integer literal `n_components` by 1 in `skrub.MinHashEncoder`.
pub fn skrub_even_minhash_components(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let call = call_around(matched)?;
    let val = keyword_arg(call, "n_components")?;
    if val.kind() != SynKind::Integer {
        return None;
    }
    let clean: String = val.text().chars().filter(|&ch| ch != '_').collect();
    let count: u64 = clean.parse().ok()?;
    if count.is_multiple_of(2) {
        return None;
    }
    let even = count.checked_add(1)?;
    validate_edits(vec![
        CallEditor::new(call)?.set_value("n_components", &even.to_string())?,
    ])
}

/// Returns whether `leaf` names an `XGBoost` quantile matrix constructor.
fn is_quantile_dmatrix(leaf: &str) -> bool {
    matches!(leaf, "QuantileDMatrix" | "ExtMemQuantileDMatrix")
}

/// Inserts or updates `ref=<dtrain>` on an evaluation `QuantileDMatrix` call.
pub fn xgboost_quantile_ref(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    if matched.kind() == SynKind::Tuple {
        let train_call = matched.ancestors().find(|ancestor| {
            ancestor.kind() == SynKind::Call && callee_leaf(*ancestor) == Some("train")
        })?;
        let train_args = train_call.field(SynField::Arguments)?;
        let train_items = non_comment_children(train_args);
        let dtrain = keyword_arg(train_call, "dtrain")
            .or_else(|| positional_args(&train_items).get(1).copied())?;
        if dtrain.kind() != SynKind::Identifier {
            return None;
        }
        let dtrain_name = dtrain.text();
        let eval_expr = non_comment_children(matched).into_iter().next()?;
        let qdm_call = if eval_expr.kind() == SynKind::Call
            && callee_leaf(eval_expr).is_some_and(is_quantile_dmatrix)
        {
            eval_expr
        } else if eval_expr.kind() == SynKind::Identifier {
            let train_stmt = statement_around(train_call)?;
            let (eval_stmt, eval_assign) = find_binding_in_scope(train_stmt, eval_expr.text())?;
            if let Some((dtrain_stmt, _)) = find_binding_in_scope(train_stmt, dtrain_name)
                && dtrain_stmt.range().start > eval_stmt.range().start
            {
                return None;
            }
            let rhs = eval_assign.field(SynField::Right)?;
            if rhs.kind() != SynKind::Call
                || callee_leaf(rhs).is_none_or(|leaf| !is_quantile_dmatrix(leaf))
            {
                return None;
            }
            rhs
        } else {
            return None;
        };
        return validate_edits(vec![
            CallEditor::new(qdm_call)?.upsert_keyword("ref", dtrain_name)?,
        ]);
    }
    let eval_call = call_around(matched)?;
    if callee_leaf(eval_call).is_none_or(|leaf| !is_quantile_dmatrix(leaf)) {
        return None;
    }
    let stmt = statement_around(eval_call)?;
    let train_name = stmt.prev_all().find_map(|earlier| {
        if earlier.kind() != SynKind::ExpressionStatement {
            return None;
        }
        let assign = earlier.named_children().next()?;
        if assign.kind() != SynKind::Assignment {
            return None;
        }
        let (left, rhs) = (
            assign.field(SynField::Left)?,
            assign.field(SynField::Right)?,
        );
        (left.kind() == SynKind::Identifier
            && rhs.kind() == SynKind::Call
            && callee_leaf(rhs).is_some_and(|leaf| is_quantile_dmatrix(leaf) || leaf == "DMatrix"))
        .then(|| left.text())
    })?;
    validate_edits(vec![
        CallEditor::new(eval_call)?.upsert_keyword("ref", train_name)?,
    ])
}

/// Moves an `EarlyStopping(...)` binding from before a `for` loop to the top of its body.
pub fn xgboost_fresh_early_stopping(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    if matched.kind() != SynKind::Identifier {
        return None;
    }
    let cb_name = matched.text();
    let for_stmt = matched
        .ancestors()
        .take_while(|ancestor| {
            !matches!(
                ancestor.kind(),
                SynKind::FunctionDefinition | SynKind::ClassDefinition | SynKind::Lambda
            )
        })
        .find(|ancestor| ancestor.kind() == SynKind::ForStatement)?;
    let (cb_stmt, cb_assign) = find_binding_in_scope(for_stmt, cb_name)?;
    if cb_stmt.parent()?.range() != for_stmt.parent()?.range() {
        return None;
    }
    let rhs = cb_assign.field(SynField::Right)?;
    if rhs.kind() != SynKind::Call || callee_leaf(rhs) != Some("EarlyStopping") {
        return None;
    }
    let scope = enclosing_scope(for_stmt);
    let cb_range = cb_stmt.range();
    let for_range = for_stmt.range();
    let used_outside_loop = scope.dfs().any(|node| {
        if !is_identifier_named(node, cb_name) || is_non_var_identifier(node) {
            return false;
        }
        let range = node.range();
        let in_cb = range.start >= cb_range.start && range.end <= cb_range.end;
        let in_for = range.start >= for_range.start && range.end <= for_range.end;
        !in_cb && !in_for
    });
    if used_outside_loop {
        return None;
    }
    let body = for_stmt.field(SynField::Body)?;
    let first_body_stmt = body
        .named_children()
        .find(|child| child.kind() != SynKind::Comment)?;
    let cb_indent = indent_of(cb_stmt)?;
    let body_indent = indent_of(first_body_stmt)?;
    let moved_stmt = reindent_snippet(cb_stmt.text(), cb_indent, body_indent);
    let insert_at = first_body_stmt.range().start;
    validate_edits(vec![
        delete_statement_or_pass(cb_stmt)?,
        insert(insert_at, format!("{moved_stmt}\n{body_indent}")),
    ])
}

/// Rewrites `category_encoders` encoders shipped in scikit-learn to `make_column_transformer`.
pub fn sklearn_ships_encoder(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let call = call_around(matched)?;
    let cls = callee_leaf(call)?;
    let sklearn_ctor = match cls {
        "OneHotEncoder" => {
            "sklearn.preprocessing.OneHotEncoder(handle_unknown=\"ignore\", sparse_output=False)"
        }
        "OrdinalEncoder" => {
            "sklearn.preprocessing.OrdinalEncoder(handle_unknown=\"use_encoded_value\", unknown_value=-1)"
        }
        "TargetEncoder" => "sklearn.preprocessing.TargetEncoder()",
        _ => return None,
    };
    let (pos, kwargs) = split_call_args(call)?;
    if !pos.is_empty() {
        return None;
    }
    let mut target_cols = None;
    let mut return_df_false = false;
    for (name, val) in kwargs {
        match name {
            "cols" => target_cols = Some(val.text()),
            "return_df" if val.kind() == SynKind::False => return_df_false = true,
            "return_df" | "verbose" | "use_cat_names" => {}
            _ => return None,
        }
    }
    let cols_expr = target_cols.unwrap_or(
        "sklearn.compose.make_column_selector(dtype_include=[\"object\", \"category\"])",
    );
    let suffix = if return_df_false {
        ""
    } else {
        ".set_output(transform=\"pandas\")"
    };
    validate_edits(vec![replace(
        call.range(),
        format!(
            "make_column_transformer(({sklearn_ctor}, {cols_expr}), remainder=\"passthrough\"){suffix}"
        ),
    )])
}

/// Parsed pre-split transform or fit operation.
struct PreSplitOp<'t> {
    stmt: PyNode<'t>,
    target_var: Option<&'t str>,
    target_cols: Option<&'t str>,
    resample_y_var: Option<&'t str>,
    encoder_expr: PyNode<'t>,
    x_expr: PyNode<'t>,
    y_expr: Option<PyNode<'t>>,
    kind: PreSplitKind,
}

/// Category of pre-split leakage operation.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PreSplitKind {
    Transform,
    FitOnly,
    Resample,
}

/// Shared leakage rewriter moving `fit`, `fit_transform`, or `fit_resample` after `train_test_split`.
pub fn encode_before_split(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    if matched.kind() == SynKind::Call && callee_leaf(matched) == Some("train_test_split") {
        return encode_before_split_from_split_call(matched);
    }
    let op = parse_pre_split_op(matched)?;
    let scope = enclosing_scope(op.stmt);
    if !accepts_new_names(scope) {
        return None;
    }
    let (split_stmt, split_call) = find_following_split(&op)?;
    if op.target_cols.is_some() {
        let frame = op.target_var?;
        if op.y_expr.is_some_and(|y| {
            y.kind() != SynKind::Subscript
                || y.field(SynField::Value).is_none_or(|v| v.text() != frame)
        }) || op
            .stmt
            .next_all()
            .take_while(|stmt| stmt.range() != split_stmt.range())
            .any(|stmt| refers_to(stmt, frame))
        {
            return None;
        }
    }
    if let Some(var) = op.target_var
        && op.target_cols.is_none()
        && value_refs(scope, var).count() != 2
    {
        return None;
    }
    if let Some(y_var) = op.resample_y_var
        && value_refs(scope, y_var).count() != 2
    {
        return None;
    }
    build_post_split_edits(&op, split_stmt, split_call)
}

/// Handles `skfolio/skfolio-preselection-before-split` Doc 1 where `train_test_split` is matched.
fn encode_before_split_from_split_call(split_call: PyNode<'_>) -> Option<Vec<Edit>> {
    let split_stmt = statement_around(split_call)?;
    let (pos, _) = split_call_args(split_call)?;
    let first_arg = pos.first()?;
    if first_arg.kind() != SynKind::Identifier {
        return None;
    }
    let var = first_arg.text();
    let (assign_stmt, rhs) = find_preceding_assign(split_stmt, var)?;
    let scope = enclosing_scope(split_stmt);
    if !accepts_new_names(scope) || value_refs(scope, var).count() != 2 {
        return None;
    }
    let (encoder_expr, x_expr, y_expr) = parse_fit_transform_call(rhs)?;
    let op = PreSplitOp {
        stmt: assign_stmt,
        target_var: Some(var),
        target_cols: None,
        resample_y_var: None,
        encoder_expr,
        x_expr,
        y_expr,
        kind: PreSplitKind::Transform,
    };
    build_post_split_edits(&op, split_stmt, split_call)
}

/// Parses an assignment or call representing a pre-split fit, `fit_transform`, or `fit_resample`.
fn parse_pre_split_op(matched: PyNode<'_>) -> Option<PreSplitOp<'_>> {
    let stmt = statement_around(matched)?;
    if let Some((left, right)) = split_assign_stmt(stmt) {
        if let Some((encoder_expr, x_expr, y_expr)) = parse_fit_transform_call(right) {
            if left.kind() == SynKind::Identifier {
                return Some(PreSplitOp {
                    stmt,
                    target_var: Some(left.text()),
                    target_cols: None,
                    resample_y_var: None,
                    encoder_expr,
                    x_expr,
                    y_expr,
                    kind: PreSplitKind::Transform,
                });
            }
            if left.kind() == SynKind::Subscript {
                let obj = left.field(SynField::Value)?;
                let cols = subscript_indices(left);
                if obj.kind() == SynKind::Identifier && cols.len() == 1 {
                    return Some(PreSplitOp {
                        stmt,
                        target_var: Some(obj.text()),
                        target_cols: Some(cols[0].text()),
                        resample_y_var: None,
                        encoder_expr,
                        x_expr,
                        y_expr,
                        kind: PreSplitKind::Transform,
                    });
                }
            }
        }
        if let Some((encoder_expr, x_expr, y_expr)) = parse_fit_resample_call(right)
            && let Some(names) = unpack_target_names(left)
            && names.len() == 2
        {
            return Some(PreSplitOp {
                stmt,
                target_var: Some(names[0]),
                target_cols: None,
                resample_y_var: Some(names[1]),
                encoder_expr,
                x_expr,
                y_expr: Some(y_expr),
                kind: PreSplitKind::Resample,
            });
        }
        return None;
    }
    let call = call_around(matched)?;
    let (encoder_expr, x_expr, y_expr) = parse_fit_call(call)?;
    Some(PreSplitOp {
        stmt,
        target_var: None,
        target_cols: None,
        resample_y_var: None,
        encoder_expr,
        x_expr,
        y_expr,
        kind: PreSplitKind::FitOnly,
    })
}

/// Parses `enc.fit_transform(X[, y])` or `enc.fit(X[, y]).transform(X)`.
fn parse_fit_transform_call(
    node: PyNode<'_>,
) -> Option<(PyNode<'_>, PyNode<'_>, Option<PyNode<'_>>)> {
    if node.kind() != SynKind::Call {
        return None;
    }
    let func = node.field(SynField::Function)?;
    if func.kind() != SynKind::Attribute {
        return None;
    }
    let attr = func.field(SynField::Attribute)?.text();
    if attr == "fit_transform" {
        let (pos, kwargs) = split_call_args(node)?;
        if !kwargs.is_empty() || pos.is_empty() || pos.len() > 2 {
            return None;
        }
        return Some((func.field(SynField::Object)?, pos[0], pos.get(1).copied()));
    }
    if attr == "transform" {
        let fit_call = func.field(SynField::Object)?;
        let (enc, x_fit, y_fit) = parse_fit_call(fit_call)?;
        let (pos, kwargs) = split_call_args(node)?;
        if !kwargs.is_empty() || pos.len() != 1 || pos[0].text() != x_fit.text() {
            return None;
        }
        return Some((enc, x_fit, y_fit));
    }
    None
}

/// Parses `enc.fit(X[, y])`.
fn parse_fit_call(node: PyNode<'_>) -> Option<(PyNode<'_>, PyNode<'_>, Option<PyNode<'_>>)> {
    if node.kind() != SynKind::Call {
        return None;
    }
    let func = node.field(SynField::Function)?;
    if func.kind() != SynKind::Attribute || func.field(SynField::Attribute)?.text() != "fit" {
        return None;
    }
    let (pos, kwargs) = split_call_args(node)?;
    if !kwargs.is_empty() || pos.is_empty() || pos.len() > 2 {
        return None;
    }
    Some((func.field(SynField::Object)?, pos[0], pos.get(1).copied()))
}

/// Parses `sampler.fit_resample(X, y)`.
fn parse_fit_resample_call(node: PyNode<'_>) -> Option<(PyNode<'_>, PyNode<'_>, PyNode<'_>)> {
    if node.kind() != SynKind::Call {
        return None;
    }
    let func = node.field(SynField::Function)?;
    if func.kind() != SynKind::Attribute
        || func.field(SynField::Attribute)?.text() != "fit_resample"
    {
        return None;
    }
    let (pos, kwargs) = split_call_args(node)?;
    if !kwargs.is_empty() || pos.len() != 2 {
        return None;
    }
    Some((func.field(SynField::Object)?, pos[0], pos[1]))
}

/// Locates the following `train_test_split(...)` statement consuming `op`.
fn find_following_split<'t>(op: &PreSplitOp<'t>) -> Option<(PyNode<'t>, PyNode<'t>)> {
    let needle = op.target_var.unwrap_or_else(|| op.x_expr.text());
    for next in op.stmt.next_all() {
        let found_call = next.dfs().find(|call| {
            call.kind() == SynKind::Call
                && callee_leaf(*call) == Some("train_test_split")
                && split_call_args(*call)
                    .is_some_and(|(pos, _)| pos.iter().any(|arg| arg.text() == needle))
        });
        if let Some(call) = found_call {
            return Some((next, call));
        }
    }
    None
}

/// Target `train_test_split` statement context for post-split rewriting.
struct SplitTarget<'t> {
    stmt: PyNode<'t>,
    call: PyNode<'t>,
    updated_split: String,
    n_arrays: usize,
    indent: &'t str,
}

/// Builds replacements moving `op` after `split_stmt` and updating `split_call` inputs.
fn build_post_split_edits(
    op: &PreSplitOp<'_>,
    split_stmt: PyNode<'_>,
    split_call: PyNode<'_>,
) -> Option<Vec<Edit>> {
    let indent = indent_of(split_stmt)?;
    let (pos, _) = split_call_args(split_call)?;
    let n_arrays = pos.len();
    if n_arrays == 0 || n_arrays > 2 {
        return None;
    }
    let mut split_arg_edits = Vec::new();
    if let Some(var) = op.target_var
        && op.target_cols.is_none()
        && let Some(arg) = pos.iter().find(|a| a.text() == var)
    {
        split_arg_edits.push((arg.range(), op.x_expr.text().to_owned()));
    }
    if let Some(y_var) = op.resample_y_var
        && let Some(y_expr) = op.y_expr
        && let Some(arg) = pos.iter().find(|a| a.text() == y_var)
    {
        split_arg_edits.push((arg.range(), y_expr.text().to_owned()));
    }
    split_arg_edits.sort_by_key(|(r, _)| r.start);
    let updated_split = replace_ranges(split_call.source(), split_call.range(), &split_arg_edits);
    let mut edits = vec![delete(full_stmt_removal_range(op.stmt)?)];
    if let Some((left, right)) = split_assign_stmt(split_stmt)
        && right.range() == split_call.range()
    {
        let names = unpack_target_names(left)?;
        if names.len() != n_arrays * 2 {
            return None;
        }
        let x_needle = op.target_var.unwrap_or_else(|| op.x_expr.text());
        let x_idx = pos.iter().position(|a| a.text() == x_needle)?;
        let (x_train, x_test) = (names[x_idx * 2], names[x_idx * 2 + 1]);
        let y_train = (n_arrays == 2).then(|| names[(1 - x_idx) * 2]);
        let post_lines = build_post_split_lines(op, x_train, x_test, y_train)?;
        for (range, text) in split_arg_edits {
            edits.push(replace(range, text));
        }
        let insert_at = end_of_stmt_line(split_stmt)?;
        let mut joined = String::new();
        for line in post_lines {
            let _ = write!(joined, "\n{indent}{line}");
        }
        edits.push(insert(insert_at, joined));
        return validate_edits(edits);
    }
    let target = SplitTarget {
        stmt: split_stmt,
        call: split_call,
        updated_split,
        n_arrays,
        indent,
    };
    build_unassigned_or_return_split_edits(op, &target, &mut edits)?;
    validate_edits(edits)
}

/// Handles `return train_test_split(...)` or bare `train_test_split(...)` statements.
fn build_unassigned_or_return_split_edits(
    op: &PreSplitOp<'_>,
    target: &SplitTarget<'_>,
    edits: &mut Vec<Edit>,
) -> Option<()> {
    let x_train = fresh_name(target.stmt, "X_train");
    let x_test = fresh_name(target.stmt, "X_test");
    let mut targets = format!("{x_train}, {x_test}");
    let y_train = (target.n_arrays == 2).then(|| fresh_name(target.stmt, "y_train"));
    if let Some(y_train) = &y_train {
        let y_test = fresh_name(target.stmt, "y_test");
        let _ = write!(targets, ", {y_train}, {y_test}");
    }
    let post_lines = build_post_split_lines(op, &x_train, &x_test, y_train.as_deref())?;
    let mut prefix_lines = vec![format!("{targets} = {}", target.updated_split)];
    prefix_lines.extend(post_lines);
    let indent = target.indent;
    if target.stmt.kind() == SynKind::ExpressionStatement
        && target
            .stmt
            .named_children()
            .next()
            .is_some_and(|n| n.range() == target.call.range())
    {
        edits.push(replace(
            target.stmt.range(),
            prefix_lines.join(&format!("\n{indent}")),
        ));
        return Some(());
    }
    if target.stmt.kind() == SynKind::ReturnStatement {
        let direct = target
            .stmt
            .named_children()
            .next()
            .is_some_and(|n| n.range() == target.call.range());
        let replacement = if direct {
            prefix_lines.push(format!("return {targets}"));
            prefix_lines.join(&format!("\n{indent}"))
        } else {
            let new_ret = replace_ranges(
                target.stmt.source(),
                target.stmt.range(),
                &[(target.call.range(), format!("({targets})"))],
            );
            prefix_lines.push(new_ret);
            prefix_lines.join(&format!("\n{indent}"))
        };
        edits.push(replace(target.stmt.range(), replacement));
        return Some(());
    }
    None
}

/// Builds the post-split fitting and transformation statements for `op`.
fn build_post_split_lines(
    op: &PreSplitOp<'_>,
    x_train: &str,
    x_test: &str,
    y_train: Option<&str>,
) -> Option<Vec<String>> {
    let mut lines = Vec::new();
    let mut enc_ref = op.encoder_expr.text().to_owned();
    if op.encoder_expr.kind() != SynKind::Identifier && op.kind == PreSplitKind::Transform {
        let name = fresh_name(op.stmt, "transformer");
        lines.push(format!("{name} = {enc_ref}"));
        enc_ref = name;
    }
    match op.kind {
        PreSplitKind::FitOnly => {
            if op.y_expr.is_some() {
                let yt = y_train?;
                lines.push(format!("{enc_ref}.fit({x_train}, {yt})"));
            } else {
                lines.push(format!("{enc_ref}.fit({x_train})"));
            }
        }
        PreSplitKind::Resample => {
            let yt = y_train?;
            lines.push(format!(
                "{x_train}, {yt} = {enc_ref}.fit_resample({x_train}, {yt})"
            ));
        }
        PreSplitKind::Transform => {
            if let Some(cols) = op.target_cols {
                let df_name = op.target_var?;
                let train_expr = substitute_identifier(op.x_expr, df_name, x_train);
                let test_expr = substitute_identifier(op.x_expr, df_name, x_test);
                if let Some(y_expr) = op.y_expr {
                    let y_train_expr = substitute_identifier(y_expr, df_name, x_train);
                    lines.push(format!(
                        "{x_train}[{cols}] = {enc_ref}.fit_transform({train_expr}, {y_train_expr})"
                    ));
                } else {
                    lines.push(format!(
                        "{x_train}[{cols}] = {enc_ref}.fit_transform({train_expr})"
                    ));
                }
                lines.push(format!(
                    "{x_test}[{cols}] = {enc_ref}.transform({test_expr})"
                ));
            } else if op.y_expr.is_some() {
                let yt = y_train?;
                lines.push(format!(
                    "{x_train} = {enc_ref}.fit_transform({x_train}, {yt})"
                ));
                lines.push(format!("{x_test} = {enc_ref}.transform({x_test})"));
            } else {
                lines.push(format!("{x_train} = {enc_ref}.fit_transform({x_train})"));
                lines.push(format!("{x_test} = {enc_ref}.transform({x_test})"));
            }
        }
    }
    Some(lines)
}

/// Returns whether a call name is a scikit-learn or skfolio cross-validation helper.
fn is_cv_helper(name: &str) -> bool {
    matches!(
        name,
        "cross_val_score"
            | "cross_validate"
            | "cross_val_predict"
            | "learning_curve"
            | "validation_curve"
            | "permutation_test_score"
    )
}

/// Extracts `(estimator_arg, x_arg)` from a cross-validation helper call.
fn cv_call_est_and_x(call: PyNode<'_>) -> Option<(PyNode<'_>, PyNode<'_>)> {
    if call.kind() != SynKind::Call {
        return None;
    }
    let fn_name = callee_leaf(call)?;
    if !is_cv_helper(fn_name) {
        return None;
    }
    let (pos, kwargs) = split_call_args(call)?;
    let est = pos
        .first()
        .copied()
        .or_else(|| find_kw(&kwargs, "estimator"))?;
    let x_arg = pos.get(1).copied().or_else(|| find_kw(&kwargs, "X"))?;
    Some((est, x_arg))
}

/// Shared CV leakage rewriter wrapping pre-CV `fit_transform` and estimator in `make_pipeline`.
pub fn wrap_prefit_in_pipeline(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    if let Some((est, x_arg)) = cv_call_est_and_x(matched) {
        if let Some((enc, raw_x, _)) = parse_fit_transform_call(x_arg) {
            return validate_edits(vec![
                replace(
                    est.range(),
                    format!("make_pipeline({}, {})", enc.text(), est.text()),
                ),
                replace(x_arg.range(), raw_x.text()),
            ]);
        }
        if x_arg.kind() == SynKind::Identifier {
            let cv_stmt = statement_around(matched)?;
            let var = x_arg.text();
            let (assign_stmt, rhs) = find_preceding_assign(cv_stmt, var)?;
            return wrap_prebound_cv(assign_stmt, var, rhs, est, x_arg);
        }
        return None;
    }
    if matched.kind() == SynKind::Call
        && parse_fit_transform_call(matched).is_some()
        && let Some(parent_call) = matched.ancestors().find(|a| a.kind() == SynKind::Call)
        && cv_call_est_and_x(parent_call).is_some_and(|(_, x_arg)| x_arg.range() == matched.range())
    {
        return wrap_prefit_in_pipeline(parent_call);
    }
    let stmt = statement_around(matched)?;
    let (left, right) = split_assign_stmt(stmt)?;
    if left.kind() != SynKind::Identifier {
        return None;
    }
    let var = left.text();
    let (est, x_arg) = find_following_cv_call(stmt, var)?;
    wrap_prebound_cv(stmt, var, right, est, x_arg)
}

/// Rewrites a single-use `var = enc.fit_transform(X, ...)` + `cv(est, var, ...)` pair.
fn wrap_prebound_cv(
    assign_stmt: PyNode<'_>,
    var: &str,
    rhs: PyNode<'_>,
    est: PyNode<'_>,
    x_arg: PyNode<'_>,
) -> Option<Vec<Edit>> {
    let scope = enclosing_scope(assign_stmt);
    if !accepts_new_names(scope) || value_refs(scope, var).count() != 2 {
        return None;
    }
    let (enc, raw_x, _) = parse_fit_transform_call(rhs)?;
    validate_edits(vec![
        delete(full_stmt_removal_range(assign_stmt)?),
        replace(
            est.range(),
            format!("make_pipeline({}, {})", enc.text(), est.text()),
        ),
        replace(x_arg.range(), raw_x.text()),
    ])
}

/// Finds the following cross-validation call whose `X` argument is `var`.
fn find_following_cv_call<'t>(
    assign_stmt: PyNode<'t>,
    var: &str,
) -> Option<(PyNode<'t>, PyNode<'t>)> {
    for next in assign_stmt.next_all() {
        for call in next.dfs().filter(|n| n.kind() == SynKind::Call) {
            if let Some((est, x_arg)) = cv_call_est_and_x(call)
                && x_arg.kind() == SynKind::Identifier
                && x_arg.text() == var
            {
                return Some((est, x_arg));
            }
        }
    }
    None
}

/// The callee that rebuilds `prob`, by the `cvxpy` alias of the file or by the type of `prob`.
fn cvxpy_problem_ctor(node: PyNode<'_>, prob: &str) -> String {
    module_import_alias(node, "cvxpy").map_or_else(
        || format!("type({prob})"),
        |alias| format!("{alias}.Problem"),
    )
}

/// Rewrites CVXPY `problem.constraints` in-place mutations to construct a new `Problem`.
pub fn cvxpy_mutate_constraints(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let stmt = statement_around(matched)?;
    let indent = indent_of(stmt)?;
    if matched.kind() == SynKind::Call {
        let func = matched.field(SynField::Function)?;
        let method = func.field(SynField::Attribute)?.text();
        let constraints_attr = func.field(SynField::Object)?;
        let prob = constraints_attr.field(SynField::Object)?.text();
        let ctor = cvxpy_problem_ctor(matched, prob);
        let (pos, kwargs) = split_call_args(matched)?;
        if !kwargs.is_empty() {
            return None;
        }
        let new_list = match (method, pos.as_slice()) {
            ("append", [item]) => format!("[*{prob}.constraints, {}]", item.text()),
            ("extend", [items]) => {
                let expr = items.text();
                if matches!(
                    items.kind(),
                    SynKind::BooleanOperator
                        | SynKind::ComparisonOperator
                        | SynKind::ConditionalExpression
                        | SynKind::NotOperator
                        | SynKind::Lambda
                ) {
                    format!("[*{prob}.constraints, *({expr})]")
                } else {
                    format!("[*{prob}.constraints, *{expr}]")
                }
            }
            ("clear", []) => "[]".to_owned(),
            ("insert", [idx, item]) => format!(
                "[*{prob}.constraints[:{}], {}, *{prob}.constraints[{}:]]",
                idx.text(),
                item.text(),
                idx.text()
            ),
            ("pop", []) => format!("{prob}.constraints[:-1]"),
            ("reverse", []) => format!("list(reversed({prob}.constraints))"),
            _ => return None,
        };
        return validate_edits(vec![replace(
            stmt.range(),
            format!("{prob} = {ctor}({prob}.objective, {new_list})"),
        )]);
    }
    cvxpy_mutate_constraints_subscript(matched, stmt, indent)
}

/// Rewrites subscript assignment, augmented assignment, or `del` on `problem.constraints[...]`.
fn cvxpy_mutate_constraints_subscript(
    matched: PyNode<'_>,
    stmt: PyNode<'_>,
    indent: &str,
) -> Option<Vec<Edit>> {
    let sub = if matched.kind() == SynKind::DeleteStatement {
        matched.named_children().next()?
    } else {
        matched.field(SynField::Left)?
    };
    if sub.kind() != SynKind::Subscript {
        return None;
    }
    let constraints_attr = sub.field(SynField::Value)?;
    if constraints_attr.kind() != SynKind::Attribute
        || constraints_attr.field(SynField::Attribute)?.text() != "constraints"
    {
        return None;
    }
    let prob = constraints_attr.field(SynField::Object)?.text();
    let tmp = fresh_name(matched, "constraints");
    let ctor = cvxpy_problem_ctor(matched, prob);
    let mutated = replace_ranges(
        matched.source(),
        stmt.range(),
        &[(constraints_attr.range(), tmp.clone())],
    );
    validate_edits(vec![replace(
        stmt.range(),
        format!(
            "{tmp} = list({prob}.constraints)\n{indent}{mutated}\n{indent}{prob} = {ctor}({prob}.objective, {tmp})"
        ),
    )])
}

/// Formats the acceptable CVXPY optimal status set using the file's `cvxpy` alias when present.
fn cvxpy_optimal_statuses(node: PyNode<'_>) -> String {
    module_import_alias(node, "cvxpy").map_or_else(
        || "{\"optimal\", \"optimal_inaccurate\"}".to_owned(),
        |cp| format!("{{{cp}.OPTIMAL, {cp}.OPTIMAL_INACCURATE}}"),
    )
}

/// Splits `if prob.solve():`, `assert prob.solve()`, or ternary truth tests into solve + status check.
pub fn cvxpy_solve_as_status(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    if matched
        .ancestors()
        .any(|a| matches!(a.kind(), SynKind::ElifClause | SynKind::WhileStatement))
    {
        return None;
    }
    let prob_node = matched.field(SynField::Function)?.field(SynField::Object)?;
    if prob_node.kind() != SynKind::Identifier {
        return None;
    }
    let stmt = statement_around(matched)?;
    let indent = indent_of(stmt)?;
    let prob = prob_node.text();
    let statuses = cvxpy_optimal_statuses(matched);
    validate_edits(vec![
        insert(stmt.range().start, format!("{}\n{indent}", matched.text())),
        replace(matched.range(), format!("{prob}.status in {statuses}")),
    ])
}

/// Rewrites `cp.sqrt(cp.square(x))` inside `Minimize(...)` to `cp.abs(x)`.
pub fn cvxpy_sqrt_square_to_abs(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let minimize = if matched.kind() == SynKind::Call && callee_leaf(matched) == Some("Minimize") {
        Some(matched)
    } else {
        matched
            .dfs()
            .chain(matched.ancestors())
            .find(|n| n.kind() == SynKind::Call && callee_leaf(*n) == Some("Minimize"))
    }?;
    let sqrt_call = minimize
        .dfs()
        .find(|n| n.kind() == SynKind::Call && callee_leaf(*n) == Some("sqrt"))?;
    let (sqrt_pos, sqrt_kw) = split_call_args(sqrt_call)?;
    if sqrt_pos.len() != 1 || !sqrt_kw.is_empty() {
        return None;
    }
    let inner = sqrt_pos[0];
    if inner.kind() != SynKind::Call || callee_leaf(inner)? != "square" {
        return None;
    }
    let (sq_pos, sq_kw) = split_call_args(inner)?;
    if sq_pos.len() != 1 || !sq_kw.is_empty() {
        return None;
    }
    let sqrt_fn = sqrt_call.field(SynField::Function)?;
    let abs_fn = if sqrt_fn.kind() == SynKind::Attribute {
        format!("{}.abs", sqrt_fn.field(SynField::Object)?.text())
    } else if let Some(cp) = module_import_alias(matched, "cvxpy") {
        format!("{cp}.abs")
    } else {
        "abs".to_owned()
    };
    validate_edits(vec![replace(
        sqrt_call.range(),
        format!("{abs_fn}({})", sq_pos[0].text()),
    )])
}

/// Inserts a solver status guard immediately after a standalone `prob.solve(...)` statement.
pub fn cvxpy_check_solver_status(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let prob_node = matched.field(SynField::Function)?.field(SynField::Object)?;
    if prob_node.kind() != SynKind::Identifier {
        return None;
    }
    let stmt = statement_around(matched)?;
    let is_standalone = stmt.named_children().next().is_some_and(|child| {
        child.range() == matched.range()
            || (child.kind() == SynKind::Assignment
                && child
                    .field(SynField::Right)
                    .is_some_and(|r| r.range() == matched.range()))
    });
    if !is_standalone {
        return None;
    }
    let indent = indent_of(stmt)?;
    let insert_at = end_of_stmt_line(stmt)?;
    let prob = prob_node.text();
    let statuses = cvxpy_optimal_statuses(matched);
    validate_edits(vec![insert(
        insert_at,
        format!(
            "\n{indent}if {prob}.status not in {statuses}:\n{indent}    raise RuntimeError(f\"Solver failed: {{{prob}.status}}\")"
        ),
    )])
}

fn function_param_names(func: PyNode<'_>) -> BTreeSet<&str> {
    let mut names = BTreeSet::new();
    let Some(params) = func.field(SynField::Parameters) else {
        return names;
    };
    for param in params.named_children() {
        match param.kind() {
            SynKind::Identifier => {
                names.insert(param.text());
            }
            SynKind::TypedParameter => {
                if let Some(id) = param
                    .named_children()
                    .find(|n| n.kind() == SynKind::Identifier)
                {
                    names.insert(id.text());
                }
            }
            SynKind::DefaultParameter | SynKind::TypedDefaultParameter => {
                if let Some(id) = param.field(SynField::Name) {
                    names.insert(id.text());
                }
            }
            _ => {}
        }
    }
    names
}

/// Extracts the root mutated identifier from a Hamilton mutation node.
fn hamilton_mutated_ident(node: PyNode<'_>) -> Option<&str> {
    let root = match node.kind() {
        SynKind::Subscript => {
            let val = node.field(SynField::Value)?;
            if val.kind() == SynKind::Attribute
                && val
                    .field(SynField::Attribute)
                    .is_some_and(|a| matches!(a.text(), "loc" | "iloc" | "at" | "iat"))
            {
                val.field(SynField::Object)?
            } else {
                val
            }
        }
        SynKind::Attribute => node.field(SynField::Object)?,
        SynKind::Call => node.field(SynField::Function)?.field(SynField::Object)?,
        _ => return None,
    };
    (root.kind() == SynKind::Identifier).then(|| root.text())
}

/// Protects mutated Hamilton node inputs by inserting `.copy()` at body start or on alias binding.
pub fn hamilton_copy_mutated_param(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let func = matched
        .ancestors()
        .find(|n| n.kind() == SynKind::FunctionDefinition)?;
    let target = hamilton_mutated_ident(matched)?;
    let params = function_param_names(func);
    if params.contains(target) {
        let first = first_statement(func)?;
        let indent = indent_of(first)?;
        return validate_edits(vec![insert(
            first.range().start,
            format!("{target} = {target}.copy()\n{indent}"),
        )]);
    }
    let stmt = statement_around(matched)?;
    let (_, rhs) = find_preceding_assign(stmt, target)?;
    if rhs.kind() != SynKind::Identifier || !params.contains(rhs.text()) {
        return None;
    }
    validate_edits(vec![replace(rhs.range(), format!("{}.copy()", rhs.text()))])
}

/// Parses a `for tr, te in splitter.split(...)` or `enumerate(...)` header.
fn parse_fold_loop_header(for_stmt: PyNode<'_>) -> Option<(&str, &str, PyNode<'_>)> {
    if for_stmt.kind() != SynKind::ForStatement {
        return None;
    }
    let left = for_stmt.field(SynField::Left)?;
    let right = for_stmt.field(SynField::Right)?;
    if right.kind() == SynKind::Call && callee_leaf(right) == Some("enumerate") {
        let (pos, _) = split_call_args(right)?;
        let iter_arg = pos.first().copied()?;
        let parts = non_comment_children(left);
        let [_, targets] = parts.as_slice() else {
            return None;
        };
        let pair = unpack_target_names(*targets)?;
        if pair.len() != 2 {
            return None;
        }
        return Some((pair[0], pair[1], iter_arg));
    }
    let pair = unpack_target_names(left)?;
    if pair.len() != 2 {
        return None;
    }
    Some((pair[0], pair[1], right))
}

/// Extracts base expression `X` from `X[idx]` or `X.iloc[idx]`.
fn indexed_base_expr<'t>(expr: PyNode<'t>, idx_name: &str) -> Option<PyNode<'t>> {
    if expr.kind() != SynKind::Subscript {
        return None;
    }
    let indices = subscript_indices(expr);
    if indices.len() != 1
        || indices[0].kind() != SynKind::Identifier
        || indices[0].text() != idx_name
    {
        return None;
    }
    let val = expr.field(SynField::Value)?;
    if val.kind() == SynKind::Attribute
        && val
            .field(SynField::Attribute)
            .is_some_and(|a| a.text() == "iloc")
    {
        return val.field(SynField::Object);
    }
    Some(val)
}

/// Parsed training `Dataset` binding inside a `LightGBM` CV loop.
struct LgbTrainSet<'t> {
    dtr_var: &'t str,
    ds_fn: &'t str,
    x_base: &'t str,
    y_base: Option<&'t str>,
}

/// Rewrites a `LightGBM` booster-collection CV loop into `lgb.cv(..., return_cvbooster=True)`.
pub fn lightgbm_manual_cv_loop(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let (tr, te, split_call) = parse_fold_loop_header(matched)?;
    let stmts = block_stmts(matched.field(SynField::Body)?);
    let mut dtr_info: Option<LgbTrainSet<'_>> = None;
    let mut append_info: Option<(&str, PyNode<'_>)> = None;
    for stmt in stmts {
        if let Some((left, right)) = split_assign_stmt(stmt) {
            if right.kind() != SynKind::Call || callee_leaf(right) != Some("Dataset") {
                return None;
            }
            let (pos, kwargs) = split_call_args(right)?;
            let x_node = pos.first().copied()?;
            if let Some(x_base) = indexed_base_expr(x_node, tr) {
                if pos.len() > 2 || kwargs.iter().any(|(key, _)| *key != "label") {
                    return None;
                }
                let y_base = match find_kw(&kwargs, "label").or_else(|| pos.get(1).copied()) {
                    Some(y) => Some(indexed_base_expr(y, tr)?.text()),
                    None => None,
                };
                dtr_info = Some(LgbTrainSet {
                    dtr_var: left.text(),
                    ds_fn: right.field(SynField::Function)?.text(),
                    x_base: x_base.text(),
                    y_base,
                });
            } else if indexed_base_expr(x_node, te).is_none() {
                return None;
            }
        } else if stmt.kind() == SynKind::ExpressionStatement
            && let Some(call) = stmt.named_children().next()
            && let Some((acc, arg)) = parse_append_call(call)
        {
            append_info = Some((acc, arg));
        } else {
            return None;
        }
    }
    let train_set = dtr_info?;
    let (acc, train_call) = append_info?;
    let prev = prev_stmt(matched)?;
    if !is_empty_list_init(prev, acc) {
        return None;
    }
    build_lgb_cv_replacement(matched, prev, acc, &train_set, train_call, split_call)
}

/// Formats the `lgb.cv(...)["cvbooster"].boosters` replacement for a `LightGBM` fold loop.
fn build_lgb_cv_replacement(
    for_stmt: PyNode<'_>,
    init_stmt: PyNode<'_>,
    acc: &str,
    train_set: &LgbTrainSet<'_>,
    train_call: PyNode<'_>,
    split_call: PyNode<'_>,
) -> Option<Vec<Edit>> {
    if train_call.kind() != SynKind::Call || callee_leaf(train_call)? != "train" {
        return None;
    }
    let (pos, kwargs) = split_call_args(train_call)?;
    if pos.len() > 2 {
        return None;
    }
    let params_text = pos
        .first()
        .copied()
        .or_else(|| find_kw(&kwargs, "params"))?
        .text();
    let train_arg_text = pos
        .get(1)
        .copied()
        .or_else(|| find_kw(&kwargs, "train_set"))?
        .text();
    if train_arg_text != train_set.dtr_var {
        return None;
    }
    let train_fn = train_call.field(SynField::Function)?;
    let cv_fn = if train_fn.kind() == SynKind::Attribute {
        format!("{}.cv", train_fn.field(SynField::Object)?.text())
    } else {
        "cv".to_owned()
    };
    let ds_expr = train_set.y_base.map_or_else(
        || format!("{}({})", train_set.ds_fn, train_set.x_base),
        |y| format!("{}({}, label={y})", train_set.ds_fn, train_set.x_base),
    );
    let mut extras = String::new();
    for (k, v) in kwargs {
        if !matches!(k, "params" | "train_set" | "valid_sets" | "valid_names") {
            let _ = write!(extras, ", {k}={}", v.text());
        }
    }
    validate_edits(vec![
        delete(full_stmt_removal_range(init_stmt)?),
        replace(
            for_stmt.range(),
            format!(
                "{acc} = {cv_fn}({params_text}, {ds_expr}{extras}, folds=list({}), return_cvbooster=True)[\"cvbooster\"].boosters",
                split_call.text()
            ),
        ),
    ])
}

/// Parsed components of a per-confidence-level MAPIE loop.
struct MapieLoop<'t> {
    for_stmt: PyNode<'t>,
    ctor: PyNode<'t>,
    conf_val: PyNode<'t>,
    level_var: &'t str,
    iterable: PyNode<'t>,
    obj_name: &'t str,
    fit_lines: Vec<&'t str>,
    res_lhs: PyNode<'t>,
    res_rhs: PyNode<'t>,
    indent: &'t str,
}

/// Hoists a `for c in levels:` MAPIE fit + `predict_interval` loop into one multi-level call.
pub fn mapie_refit_per_confidence(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let conf_val = keyword_arg(matched, "confidence_level")?;
    if conf_val.kind() != SynKind::Identifier {
        return None;
    }
    let level_var = conf_val.text();
    let for_stmt = matched
        .ancestors()
        .find(|n| n.kind() == SynKind::ForStatement)?;
    if for_stmt.field(SynField::Left)?.text() != level_var {
        return None;
    }
    if value_refs(matched, level_var).count() != 1 {
        return None;
    }
    let iterable = for_stmt.field(SynField::Right)?;
    let indent = indent_of(for_stmt)?;
    let stmts = block_stmts(for_stmt.field(SynField::Body)?);
    if stmts.len() < 3 {
        return None;
    }
    let (obj_lhs, obj_rhs) = split_assign_stmt(stmts[0])?;
    if obj_lhs.kind() != SynKind::Identifier || obj_rhs.range() != matched.range() {
        return None;
    }
    let obj_name = obj_lhs.text();
    let mut fit_lines = Vec::new();
    for &mid in &stmts[1..stmts.len() - 1] {
        if mid.kind() != SynKind::ExpressionStatement || refers_to(mid, level_var) {
            return None;
        }
        let call = mid.named_children().next()?;
        if call.kind() != SynKind::Call {
            return None;
        }
        let func = call.field(SynField::Function)?;
        if func.kind() != SynKind::Attribute
            || func.field(SynField::Object)?.text() != obj_name
            || !matches!(
                func.field(SynField::Attribute)?.text(),
                "fit" | "fit_conformalize" | "conformalize"
            )
        {
            return None;
        }
        fit_lines.push(mid.text());
    }
    let (res_lhs, res_rhs) = split_assign_stmt(stmts.last().copied()?)?;
    if refers_to(res_rhs, level_var) {
        return None;
    }
    let parsed = MapieLoop {
        for_stmt,
        ctor: matched,
        conf_val,
        level_var,
        iterable,
        obj_name,
        fit_lines,
        res_lhs,
        res_rhs,
        indent,
    };
    build_mapie_hoisted(&parsed)
}

/// Emits the hoisted multi-level MAPIE statements replacing `parsed.for_stmt`.
fn build_mapie_hoisted(parsed: &MapieLoop<'_>) -> Option<Vec<Edit>> {
    if parsed.res_lhs.kind() != SynKind::Subscript {
        return None;
    }
    let indices = subscript_indices(parsed.res_lhs);
    if indices.len() != 1 || indices[0].text() != parsed.level_var {
        return None;
    }
    let dict_name = parsed.res_lhs.field(SynField::Value)?.text();
    let rhs_text = parsed.res_rhs.text();
    let pred_prefix = format!("{}.predict_interval(", parsed.obj_name);
    if !rhs_text.starts_with(&pred_prefix) || !rhs_text.ends_with("[1][:, :, 0]") {
        return None;
    }
    let pred_call = rhs_text.strip_suffix("[:, :, 0]")?;
    let levels_var = fresh_name(parsed.ctor, "levels");
    let idx_var = fresh_name(parsed.ctor, "i");
    let pis_var = fresh_name(parsed.ctor, "y_intervals");
    let new_ctor = replace_ranges(
        parsed.ctor.source(),
        parsed.ctor.range(),
        &[(parsed.conf_val.range(), levels_var.clone())],
    );
    let mut lines = vec![
        format!("{levels_var} = list({})", parsed.iterable.text()),
        format!("{} = {new_ctor}", parsed.obj_name),
    ];
    lines.extend(parsed.fit_lines.iter().map(|line| (*line).to_owned()));
    lines.push(format!("{pis_var} = {pred_call}"));
    lines.push(format!(
        "for {idx_var}, {} in enumerate({levels_var}):",
        parsed.level_var
    ));
    lines.push(format!(
        "    {dict_name}[{}] = {pis_var}[:, :, {idx_var}]",
        parsed.level_var
    ));
    validate_edits(vec![replace(
        parsed.for_stmt.range(),
        lines.join(&format!("\n{}", parsed.indent)),
    )])
}

/// Copies `h` from `.predict(h=..., level=...)` into preceding `.fit(..., prediction_intervals=...)`.
pub fn mlforecast_intervals_calibration(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let model_name = matched
        .field(SynField::Function)?
        .field(SynField::Object)?
        .text();
    let (pos, _) = split_call_args(matched)?;
    let h_arg = keyword_arg(matched, "h").or_else(|| pos.first().copied())?;
    let h_text = h_arg.text();
    let pred_stmt = statement_around(matched)?;
    let fit_call = pred_stmt.prev_all().find_map(|prev| {
        if prev.kind() != SynKind::ExpressionStatement {
            return None;
        }
        let call = prev.named_children().next()?;
        let func = call.field(SynField::Function)?;
        (call.kind() == SynKind::Call
            && func.kind() == SynKind::Attribute
            && func.field(SynField::Object)?.text() == model_name
            && func.field(SynField::Attribute)?.text() == "fit")
            .then_some(call)
    })?;
    let pi_val = format!("PredictionIntervals(n_windows=2, h={h_text})");
    validate_edits(vec![
        CallEditor::new(fit_call)?.upsert_keyword("prediction_intervals", &pi_val)?,
    ])
}

/// Counts statically known constraint dimensions on a pymoo `out["G"]` / `out["H"]` RHS.
fn count_pymoo_constraints(rhs: PyNode<'_>, stmt: PyNode<'_>, depth: usize) -> Option<usize> {
    if depth > 3 {
        return None;
    }
    match rhs.kind() {
        SynKind::List | SynKind::Tuple => {
            let items = non_comment_children(rhs);
            if items.is_empty() || items.iter().any(|n| n.kind() == SynKind::ListSplat) {
                return None;
            }
            Some(items.len())
        }
        SynKind::Call => {
            let fn_name = callee_leaf(rhs)?;
            if matches!(fn_name, "column_stack" | "vstack") {
                let (pos, _) = split_call_args(rhs)?;
                return count_pymoo_constraints(pos.first().copied()?, stmt, depth + 1);
            }
            None
        }
        SynKind::Attribute
            if rhs
                .field(SynField::Attribute)
                .is_some_and(|a| a.text() == "T") =>
        {
            count_pymoo_constraints(rhs.field(SynField::Object)?, stmt, depth + 1)
        }
        SynKind::BinaryOperator
        | SynKind::UnaryOperator
        | SynKind::Subscript
        | SynKind::Integer
        | SynKind::Float
        | SynKind::ParenthesizedExpression => Some(1),
        SynKind::Identifier => {
            let (prev_stmt, prev_rhs) = find_preceding_assign(stmt, rhs.text())?;
            count_pymoo_constraints(prev_rhs, prev_stmt, depth + 1)
        }
        _ => None,
    }
}

/// Inserts `n_ieq_constr=N` or `n_eq_constr=N` into `super().__init__(...)` for pymoo problems.
pub fn pymoo_declare_constraints(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let indices = subscript_indices(matched);
    if indices.len() != 1 {
        return None;
    }
    let kwarg_name = match python_string_literal(indices[0])?.as_str() {
        "G" => "n_ieq_constr",
        "H" => "n_eq_constr",
        _ => return None,
    };
    let assign = matched.parent()?;
    if assign.kind() != SynKind::Assignment
        || assign
            .field(SynField::Left)
            .is_none_or(|left| left.range() != matched.range())
    {
        return None;
    }
    let stmt = statement_around(assign)?;
    let count = count_pymoo_constraints(assign.field(SynField::Right)?, stmt, 0)?;
    let class_def = matched
        .ancestors()
        .find(|n| n.kind() == SynKind::ClassDefinition)?;
    let super_init = class_def.dfs().find(|n| {
        n.kind() == SynKind::Call
            && n.field(SynField::Function)
                .is_some_and(|f| f.text() == "super().__init__")
    })?;
    validate_edits(vec![
        CallEditor::new(super_init)?.add_keyword(kwarg_name, &count.to_string())?,
    ])
}

/// Hoists a subsequent `train, test = train_test_split(returns, ...)` above `.fit(returns)`.
pub fn skfolio_fit_on_holdout(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let call = call_around(matched)?;
    let (fit_pos, fit_kwargs) = split_call_args(call)?;
    let data_arg = fit_pos.first()?;
    if data_arg.kind() != SynKind::Identifier {
        return None;
    }
    let data_name = data_arg.text();
    let fit_stmt = statement_around(call)?;
    let indent = indent_of(fit_stmt)?;
    let (split_stmt, split_call, names) = find_subsequent_split_assign(fit_stmt, data_name)?;
    if !split_hoist_safe(fit_stmt, split_stmt, split_call) {
        return None;
    }
    let mut edits = vec![
        insert(
            fit_stmt.range().start,
            format!("{}\n{indent}", split_stmt.text()),
        ),
        replace(data_arg.range(), names[0]),
        delete(full_stmt_removal_range(split_stmt)?),
    ];
    if let Some(y_arg) = fit_pos
        .get(1)
        .copied()
        .or_else(|| find_kw(&fit_kwargs, "y"))
    {
        let (split_pos, _) = split_call_args(split_call)?;
        if split_pos.get(1)?.text() != y_arg.text() {
            return None;
        }
        edits.push(replace(y_arg.range(), names[2]));
    }
    validate_edits(edits)
}

/// Finds a subsequent `train, test = train_test_split(data_name, ...)` statement in the same block.
fn find_subsequent_split_assign<'t>(
    fit_stmt: PyNode<'t>,
    data_name: &str,
) -> Option<(PyNode<'t>, PyNode<'t>, Vec<&'t str>)> {
    for next in fit_stmt.next_all() {
        let Some((left, right)) = split_assign_stmt(next) else {
            continue;
        };
        if right.kind() != SynKind::Call || callee_leaf(right) != Some("train_test_split") {
            continue;
        }
        let (pos, _) = split_call_args(right)?;
        if pos.first().is_some_and(|a| a.text() == data_name)
            && let Some(names) = unpack_target_names(left)
            && names.len() == pos.len() * 2
        {
            return Some((next, right, names));
        }
    }
    None
}

/// Verifies no statement in `[fit_stmt, split_stmt)` binds a variable read by `split_call`.
fn split_hoist_safe(fit_stmt: PyNode<'_>, split_stmt: PyNode<'_>, split_call: PyNode<'_>) -> bool {
    let used: BTreeSet<&str> = split_call
        .dfs()
        .filter(|n| n.kind() == SynKind::Identifier && !is_bound(*n))
        .map(PyNode::text)
        .collect();
    let mut cursor = Some(fit_stmt);
    while let Some(stmt) = cursor {
        if stmt.range() == split_stmt.range() {
            return true;
        }
        let binds_used = stmt
            .dfs()
            .any(|n| n.kind() == SynKind::Identifier && is_bound(n) && used.contains(n.text()));
        if binds_used {
            return false;
        }
        cursor = stmt.next();
    }
    false
}

/// Checks whether the module already enables scikit-learn metadata routing.
fn module_enables_metadata_routing(root: PyNode<'_>) -> bool {
    root.dfs().any(|n| {
        n.kind() == SynKind::Call
            && callee_leaf(n).is_some_and(|name| matches!(name, "set_config" | "config_context"))
            && keyword_arg(n, "enable_metadata_routing").is_some_and(|v| v.kind() == SynKind::True)
    })
}

/// Wraps skfolio fit in `config_context(enable_metadata_routing=True)` or requests `implied_vol`.
pub fn skfolio_metadata_routing(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let root = matched.root();
    if !module_enables_metadata_routing(root) {
        let stmt = statement_around(matched)?;
        let indent = indent_of(stmt)?;
        let ctx = if has_direct_import(matched, "config_context") {
            "config_context".to_owned()
        } else if let Some(sk) = module_import_alias(matched, "sklearn") {
            format!("{sk}.config_context")
        } else {
            "config_context".to_owned()
        };
        let body = indent_block_text(stmt.text());
        return validate_edits(vec![replace(
            stmt.range(),
            format!("with {ctx}(enable_metadata_routing=True):\n{indent}{body}"),
        )]);
    }
    let stmt = statement_around(matched)?;
    let model = matched.field(SynField::Function)?.field(SynField::Object)?;
    let ic_call = find_implied_covariance_call(model, stmt, 0)?;
    if ic_call.parent().is_some_and(|p| {
        p.kind() == SynKind::Attribute
            && p.field(SynField::Attribute)
                .is_some_and(|a| a.text() == "set_fit_request")
    }) {
        return None;
    }
    validate_edits(vec![insert(
        ic_call.range().end,
        ".set_fit_request(implied_vol=True)",
    )])
}

/// Traces an inline or locally assigned `ImpliedCovariance(...)` constructor call.
fn find_implied_covariance_call<'t>(
    expr: PyNode<'t>,
    stmt: PyNode<'t>,
    depth: usize,
) -> Option<PyNode<'t>> {
    if depth > 4 {
        return None;
    }
    if let Some(found) = expr
        .dfs()
        .find(|n| n.kind() == SynKind::Call && callee_leaf(*n) == Some("ImpliedCovariance"))
    {
        return Some(found);
    }
    if expr.kind() == SynKind::Identifier {
        let (prev_stmt, rhs) = find_preceding_assign(stmt, expr.text())?;
        return find_implied_covariance_call(rhs, prev_stmt, depth + 1);
    }
    for kw in ["prior_estimator", "covariance_estimator"] {
        for call in expr.dfs().filter(|n| n.kind() == SynKind::Call) {
            if let Some(val) = keyword_arg(call, kw)
                && val.kind() == SynKind::Identifier
                && let Some((prev_stmt, rhs)) = find_preceding_assign(stmt, val.text())
                && let Some(found) = find_implied_covariance_call(rhs, prev_stmt, depth + 1)
            {
                return Some(found);
            }
        }
    }
    None
}

/// Inserts a `FailedPortfolio` guard immediately before the statement accessing portfolio fields.
pub fn skfolio_guard_failed_portfolio(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    if matched.kind() != SynKind::Attribute {
        return None;
    }
    let obj = matched.field(SynField::Object)?;
    if obj.kind() != SynKind::Identifier {
        return None;
    }
    let stmt = statement_around(matched)?;
    let indent = indent_of(stmt)?;
    let name = obj.text();
    validate_edits(vec![insert(
        stmt.range().start,
        format!(
            "if isinstance({name}, FailedPortfolio):\n{indent}    raise RuntimeError({name}.optimization_error)\n{indent}"
        ),
    )])
}

/// Traces an uncalibrated `class_weight` estimator to its constructor and wraps in `CalibratedClassifierCV`.
pub fn sklearn_calibrate_balanced(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let est = extract_uncalibrated_estimator(matched)?;
    let stmt = statement_around(matched)?;
    let ctor = trace_estimator_ctor(est, stmt, 0)?;
    if callee_leaf(ctor).is_some_and(|n| {
        matches!(
            n,
            "CalibratedClassifierCV" | "VennAbersCalibrator" | "TopLabelCalibrator"
        )
    }) {
        return None;
    }
    validate_edits(vec![replace(
        ctor.range(),
        format!("CalibratedClassifierCV({})", ctor.text()),
    )])
}

/// Extracts the estimator node from `log_loss`, `brier_score_loss`, `predict_proba`, or CV calls.
fn extract_uncalibrated_estimator(matched: PyNode<'_>) -> Option<PyNode<'_>> {
    let node = if matched.kind() == SynKind::ExpressionStatement {
        matched.named_children().next()?
    } else {
        matched
    };
    if node.kind() == SynKind::Assignment {
        let rhs = node.field(SynField::Right)?;
        return predict_proba_receiver(rhs);
    }
    if node.kind() != SynKind::Call {
        return None;
    }
    let fn_name = callee_leaf(node)?;
    if matches!(fn_name, "cross_val_score" | "cross_validate") {
        let (pos, kwargs) = split_call_args(node)?;
        return pos
            .first()
            .copied()
            .or_else(|| find_kw(&kwargs, "estimator"));
    }
    if matches!(fn_name, "log_loss" | "brier_score_loss") {
        for arg in call_arg_nodes(node)? {
            let val = if arg.kind() == SynKind::KeywordArgument {
                arg.field(SynField::Value)?
            } else {
                arg
            };
            if let Some(est) = predict_proba_receiver(val) {
                return Some(est);
            }
        }
    }
    None
}

/// Unwraps `$EST.predict_proba(...)` or `$EST.predict_proba(...)[...]` to `$EST`.
fn predict_proba_receiver(node: PyNode<'_>) -> Option<PyNode<'_>> {
    let call = if node.kind() == SynKind::Subscript {
        node.field(SynField::Value)?
    } else {
        node
    };
    if call.kind() != SynKind::Call {
        return None;
    }
    let func = call.field(SynField::Function)?;
    if func.kind() == SynKind::Attribute
        && func.field(SynField::Attribute)?.text() == "predict_proba"
    {
        return func.field(SynField::Object);
    }
    None
}

/// Follows an estimator expression back to its unfitted constructor call.
fn trace_estimator_ctor<'t>(
    expr: PyNode<'t>,
    stmt: PyNode<'t>,
    depth: usize,
) -> Option<PyNode<'t>> {
    if depth > 4 {
        return None;
    }
    if expr.kind() == SynKind::Call {
        if let Some(func) = expr.field(SynField::Function)
            && func.kind() == SynKind::Attribute
            && func
                .field(SynField::Attribute)
                .is_some_and(|a| a.text() == "fit")
        {
            return trace_estimator_ctor(func.field(SynField::Object)?, stmt, depth + 1);
        }
        return Some(expr);
    }
    if expr.kind() == SynKind::Identifier {
        let (prev_stmt, rhs) = find_preceding_assign(stmt, expr.text())?;
        return trace_estimator_ctor(rhs, prev_stmt, depth + 1);
    }
    None
}

/// Canonical key identifying mergeable `cross_val_score` calls that differ only in `scoring`.
#[derive(PartialEq, Eq)]
struct CvScoreKey<'t> {
    fn_text: &'t str,
    positional: Vec<&'t str>,
    other_kwargs: BTreeMap<&'t str, &'t str>,
}

/// Parses a `cross_val_score` call with an explicit string literal `scoring=` argument.
fn parse_scored_cv_call(call: PyNode<'_>) -> Option<(CvScoreKey<'_>, String, Vec<String>)> {
    if call.kind() != SynKind::Call || callee_leaf(call)? != "cross_val_score" {
        return None;
    }
    let (pos, kwargs) = split_call_args(call)?;
    let mut scoring: Option<String> = None;
    let mut other_kwargs = BTreeMap::new();
    let mut ordered_other_args: Vec<String> = pos.iter().map(|n| n.text().to_owned()).collect();
    for (k, v) in kwargs {
        if k == "scoring" {
            scoring = python_string_literal(v);
        } else {
            ordered_other_args.push(format!("{k}={}", v.text()));
            other_kwargs.insert(k, v.text());
        }
    }
    let metric = scoring?;
    let key = CvScoreKey {
        fn_text: call.field(SynField::Function)?.text(),
        positional: pos.into_iter().map(PyNode::text).collect(),
        other_kwargs,
    };
    Some((key, metric, ordered_other_args))
}

/// Merges sibling `cross_val_score` calls with explicit literal `scoring=` into `cross_validate`.
pub fn sklearn_merge_cross_val_score(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let (key, first_metric, other_args) = parse_scored_cv_call(matched)?;
    let first_stmt = statement_around(matched)?;
    let indent = indent_of(first_stmt)?;
    let used_vars: BTreeSet<&str> = matched
        .dfs()
        .filter(|n| n.kind() == SynKind::Identifier && !is_bound(*n))
        .map(PyNode::text)
        .collect();
    let mut calls = vec![(matched, first_metric.clone())];
    let mut seen_metrics = BTreeSet::from([first_metric]);
    for call in first_stmt
        .dfs()
        .filter(|n| n.kind() == SynKind::Call && n.range() != matched.range())
    {
        if let Some((other_key, metric, _)) = parse_scored_cv_call(call)
            && other_key == key
            && seen_metrics.insert(metric.clone())
        {
            calls.push((call, metric));
        }
    }
    for next in first_stmt.next_all() {
        if next.kind() == SynKind::Comment {
            continue;
        }
        if !matches!(
            next.kind(),
            SynKind::ExpressionStatement | SynKind::ReturnStatement
        ) || next
            .dfs()
            .any(|n| n.kind() == SynKind::Identifier && is_bound(n) && used_vars.contains(n.text()))
        {
            break;
        }
        for call in next.dfs().filter(|n| n.kind() == SynKind::Call) {
            if let Some((other_key, metric, _)) = parse_scored_cv_call(call)
                && other_key == key
                && seen_metrics.insert(metric.clone())
            {
                calls.push((call, metric));
            }
        }
    }
    if calls.len() < 2 {
        return None;
    }
    let cv_var = fresh_name(matched, "cv_result");
    let cv_fn = key.fn_text.replacen("cross_val_score", "cross_validate", 1);
    let metrics_list = calls
        .iter()
        .map(|(_, m)| format!("\"{m}\""))
        .collect::<Vec<_>>()
        .join(", ");
    let mut edits = vec![insert(
        first_stmt.range().start,
        format!(
            "{cv_var} = {cv_fn}({}, scoring=[{metrics_list}])\n{indent}",
            other_args.join(", ")
        ),
    )];
    if cv_fn == "cross_validate" {
        let import = ensure_from_import(matched.root(), "sklearn.model_selection", &cv_fn)?;
        edits.extend(import);
    }
    for (call, metric) in calls {
        edits.push(replace(
            call.range(),
            format!("{cv_var}[\"test_{metric}\"]"),
        ));
    }
    validate_edits(edits)
}

/// Resolves `(cv_expr, groups_expr)` from a manual CV loop iterable.
fn manual_cv_spec(iter_expr: PyNode<'_>) -> Option<(&str, Option<&str>)> {
    if iter_expr.kind() == SynKind::Call
        && let Some(func) = iter_expr.field(SynField::Function)
        && func.kind() == SynKind::Attribute
        && func
            .field(SynField::Attribute)
            .is_some_and(|a| a.text() == "split")
    {
        let splitter = func.field(SynField::Object)?.text();
        let (pos, kwargs) = split_call_args(iter_expr)?;
        let groups = find_kw(&kwargs, "groups")
            .or_else(|| pos.get(2).copied())
            .map(PyNode::text);
        return Some((splitter, groups));
    }
    Some((iter_expr.text(), None))
}

/// Maps a known metric expression on fold validation rows to `(scoring_kw, negate)`.
fn manual_cv_metric_spec(
    expr: PyNode<'_>,
    est: &str,
    x_name: &str,
    y_name: &str,
    te: &str,
) -> Option<(Option<&'static str>, bool)> {
    if expr.kind() != SynKind::Call {
        return None;
    }
    let func = expr.field(SynField::Function)?;
    let (pos, kwargs) = split_call_args(expr)?;
    if !kwargs.is_empty() {
        return None;
    }
    if func.kind() == SynKind::Attribute
        && func.field(SynField::Object)?.text() == est
        && func.field(SynField::Attribute)?.text() == "score"
        && pos.len() == 2
        && indexed_base_expr(pos[0], te)?.text() == x_name
        && indexed_base_expr(pos[1], te)?.text() == y_name
    {
        return Some((None, false));
    }
    let metric = leaf_name(func)?;
    if pos.len() != 2 || indexed_base_expr(pos[0], te)?.text() != y_name {
        return None;
    }
    let pred = pos[1];
    if pred.kind() != SynKind::Call {
        return None;
    }
    let pfn = pred.field(SynField::Function)?;
    let (pred_pos, pkw) = split_call_args(pred)?;
    if pfn.kind() != SynKind::Attribute
        || pfn.field(SynField::Object)?.text() != est
        || pfn.field(SynField::Attribute)?.text() != "predict"
        || !pkw.is_empty()
        || pred_pos.len() != 1
        || indexed_base_expr(pred_pos[0], te)?.text() != x_name
    {
        return None;
    }
    match metric {
        "r2_score" => Some((Some("r2"), false)),
        "accuracy_score" => Some((Some("accuracy"), false)),
        "f1_score" => Some((Some("f1"), false)),
        "mean_squared_error" => Some((Some("neg_mean_squared_error"), true)),
        "mean_absolute_error" => Some((Some("neg_mean_absolute_error"), true)),
        _ => None,
    }
}

/// Parsed manual CV loop header and fit context.
struct CvLoopCtx<'t> {
    est: &'t str,
    x_name: &'t str,
    y_name: &'t str,
    te: &'t str,
    cv_expr: &'t str,
    groups_arg: String,
}

/// Rewrites Arm 1 & Arm 5 manual CV score-append and OOF-fill loops to `cross_val_score`/`cross_val_predict`.
pub fn sklearn_manual_cv_loop(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let (tr, te, iter_expr) = parse_fold_loop_header(matched)?;
    let (cv_expr, groups) = manual_cv_spec(iter_expr)?;
    let stmts = block_stmts(matched.field(SynField::Body)?);
    if stmts.len() != 2 {
        return None;
    }
    let fit_call = stmts[0].named_children().next()?;
    let (est_node, x_tr, y_tr) = parse_fit_call(fit_call)?;
    if est_node.kind() != SynKind::Identifier
        || matched
            .next_all()
            .any(|stmt| refers_to(stmt, est_node.text()))
    {
        return None;
    }
    let ctx = CvLoopCtx {
        est: est_node.text(),
        x_name: indexed_base_expr(x_tr, tr)?.text(),
        y_name: indexed_base_expr(y_tr?, tr)?.text(),
        te,
        cv_expr,
        groups_arg: groups.map_or_else(String::new, |g| format!(", groups={g}")),
    };
    if stmts[1].kind() == SynKind::ExpressionStatement
        && let Some(call) = stmts[1].named_children().next()
        && let Some((acc, arg)) = parse_append_call(call)
        && let Some((scoring, negate)) =
            manual_cv_metric_spec(arg, ctx.est, ctx.x_name, ctx.y_name, ctx.te)
    {
        let prev = prev_stmt(matched)?;
        if !is_empty_list_init(prev, acc) {
            return None;
        }
        let scoring_arg = scoring.map_or_else(String::new, |s| format!(", scoring=\"{s}\""));
        let expr = format!(
            "cross_val_score({}, {}, {}, cv={}{}{scoring_arg})",
            ctx.est, ctx.x_name, ctx.y_name, ctx.cv_expr, ctx.groups_arg
        );
        let rhs = if negate {
            format!("(-{expr}).tolist()")
        } else {
            format!("{expr}.tolist()")
        };
        return validate_edits(vec![
            delete(full_stmt_removal_range(prev)?),
            replace(matched.range(), format!("{acc} = {rhs}")),
        ]);
    }
    let splitter = iter_expr
        .field(SynField::Function)?
        .field(SynField::Object)?;
    let ctor = trace_estimator_ctor(splitter, matched, 0)?;
    if !matches!(
        callee_leaf(ctor)?,
        "KFold"
            | "StratifiedKFold"
            | "GroupKFold"
            | "StratifiedGroupKFold"
            | "LeaveOneOut"
            | "LeaveOneGroupOut"
    ) {
        return None;
    }
    rewrite_manual_oof_loop(matched, stmts[1], &ctx)
}

/// Rewrites an out-of-fold assignment loop into `cross_val_predict`.
fn rewrite_manual_oof_loop(
    for_stmt: PyNode<'_>,
    assign_stmt: PyNode<'_>,
    ctx: &CvLoopCtx<'_>,
) -> Option<Vec<Edit>> {
    let (lhs, rhs) = split_assign_stmt(assign_stmt)?;
    let oof_var = indexed_base_expr(lhs, ctx.te)?;
    if oof_var.kind() != SynKind::Identifier || rhs.kind() != SynKind::Call {
        return None;
    }
    let func = rhs.field(SynField::Function)?;
    if func.kind() != SynKind::Attribute || func.field(SynField::Object)?.text() != ctx.est {
        return None;
    }
    let method = func.field(SynField::Attribute)?.text();
    if !matches!(method, "predict" | "predict_proba" | "decision_function") {
        return None;
    }
    let (pos, kwargs) = split_call_args(rhs)?;
    if !kwargs.is_empty()
        || pos.len() != 1
        || indexed_base_expr(pos[0], ctx.te)?.text() != ctx.x_name
    {
        return None;
    }
    let method_arg = if method == "predict" {
        String::new()
    } else {
        format!(", method=\"{method}\"")
    };
    let oof_name = oof_var.text();
    let mut edits = Vec::new();
    if let Some(prev) = prev_stmt(for_stmt)
        && is_oof_array_init(prev, oof_name)
    {
        edits.push(delete(full_stmt_removal_range(prev)?));
    }
    edits.push(replace(
        for_stmt.range(),
        format!(
            "{oof_name} = cross_val_predict({}, {}, {}, cv={}{}{method_arg})",
            ctx.est, ctx.x_name, ctx.y_name, ctx.cv_expr, ctx.groups_arg
        ),
    ));
    validate_edits(edits)
}

/// Detects pre-allocation statements such as `oof = np.full(...)`, `np.zeros(...)`, or `np.empty(...)`.
fn is_oof_array_init(stmt: PyNode<'_>, var: &str) -> bool {
    let Some((left, right)) = split_assign_stmt(stmt) else {
        return false;
    };
    left.kind() == SynKind::Identifier
        && left.text() == var
        && right.kind() == SynKind::Call
        && callee_leaf(right).is_some_and(|n| {
            matches!(
                n,
                "full" | "zeros" | "empty" | "full_like" | "zeros_like" | "empty_like"
            )
        })
}

/// Shared context for manual importance and partial-dependence loops.
struct ImpLoopCtx<'t> {
    x_orig: &'t str,
    x_copy: &'t str,
    acc: &'t str,
}

/// Rewrites Arm 1 permutation-importance and Arm 2 partial-dependence loops.
pub fn sklearn_manual_importance_loop(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    if matched.kind() == SynKind::ForStatement {
        return None;
    }
    let for_stmt = matched
        .ancestors()
        .find(|n| n.kind() == SynKind::ForStatement)?;
    let stmts = block_stmts(for_stmt.field(SynField::Body)?);
    if stmts.len() != 3 {
        return None;
    }
    let (copy_lhs, copy_rhs) = split_assign_stmt(stmts[0])?;
    if copy_lhs.kind() != SynKind::Identifier || copy_rhs.kind() != SynKind::Call {
        return None;
    }
    let copy_fn = copy_rhs.field(SynField::Function)?;
    if copy_fn.kind() != SynKind::Attribute || copy_fn.field(SynField::Attribute)?.text() != "copy"
    {
        return None;
    }
    let append_call = stmts[2].named_children().next()?;
    let (acc, appended) = parse_append_call(append_call)?;
    let prev = prev_stmt(for_stmt)?;
    if !is_empty_list_init(prev, acc) {
        return None;
    }
    let ctx = ImpLoopCtx {
        x_orig: copy_fn.field(SynField::Object)?.text(),
        x_copy: copy_lhs.text(),
        acc,
    };
    let loop_var = for_stmt.field(SynField::Left)?.text();
    if matched.kind() == SynKind::Assignment
        && matched
            .field(SynField::Right)
            .is_some_and(|r| r.kind() == SynKind::Identifier && r.text() == loop_var)
    {
        return rewrite_partial_dependence_loop(for_stmt, prev, matched, &ctx, appended);
    }
    rewrite_permutation_importance_loop(for_stmt, prev, &ctx, appended)
}

/// Rewrites a column-shuffle importance loop into `permutation_importance(..., n_repeats=1, random_state=0)`.
fn rewrite_permutation_importance_loop(
    for_stmt: PyNode<'_>,
    init_stmt: PyNode<'_>,
    ctx: &ImpLoopCtx<'_>,
    appended: PyNode<'_>,
) -> Option<Vec<Edit>> {
    let columns = for_stmt.field(SynField::Right)?.text();
    if columns != format!("{}.columns", ctx.x_orig)
        && columns != format!("range({}.shape[1])", ctx.x_orig)
    {
        return None;
    }
    if appended.kind() != SynKind::BinaryOperator
        || appended.field(SynField::Operator)?.text() != "-"
    {
        return None;
    }
    let baseline = parse_importance_score(appended.field(SynField::Left)?, ctx.x_orig)?;
    let (est, y_expr, scoring) =
        parse_importance_score(appended.field(SynField::Right)?, ctx.x_copy)?;
    if baseline != (est, y_expr, scoring)
        || scoring.is_some_and(|metric| metric.starts_with("neg_"))
    {
        return None;
    }
    let scoring_arg = scoring.map_or_else(String::new, |s| format!(", scoring=\"{s}\""));
    validate_edits(vec![
        delete(full_stmt_removal_range(init_stmt)?),
        replace(
            for_stmt.range(),
            format!(
                "{} = permutation_importance({est}, {}, {y_expr}{scoring_arg}, n_repeats=1, random_state=0).importances_mean.tolist()",
                ctx.acc, ctx.x_orig
            ),
        ),
    ])
}

/// Parses `est.score(x_copy, y)` or `metric(y, est.predict(x_copy))`.
fn parse_importance_score<'t>(
    expr: PyNode<'t>,
    x_copy: &str,
) -> Option<(&'t str, &'t str, Option<&'static str>)> {
    if expr.kind() != SynKind::Call {
        return None;
    }
    let func = expr.field(SynField::Function)?;
    let (pos, kwargs) = split_call_args(expr)?;
    if !kwargs.is_empty() || pos.len() != 2 {
        return None;
    }
    if func.kind() == SynKind::Attribute
        && func.field(SynField::Attribute)?.text() == "score"
        && pos[0].text() == x_copy
    {
        return Some((func.field(SynField::Object)?.text(), pos[1].text(), None));
    }
    let metric = leaf_name(func)?;
    let pred = pos[1];
    if pred.kind() != SynKind::Call {
        return None;
    }
    let pfn = pred.field(SynField::Function)?;
    let (pred_pos, pkw) = split_call_args(pred)?;
    if pfn.kind() != SynKind::Attribute
        || pfn.field(SynField::Attribute)?.text() != "predict"
        || !pkw.is_empty()
        || pred_pos.len() != 1
        || pred_pos[0].text() != x_copy
    {
        return None;
    }
    let scoring = match metric {
        "r2_score" => "r2",
        "accuracy_score" => "accuracy",
        "mean_squared_error" => "neg_mean_squared_error",
        "mean_absolute_error" => "neg_mean_absolute_error",
        _ => return None,
    };
    Some((
        pfn.field(SynField::Object)?.text(),
        pos[0].text(),
        Some(scoring),
    ))
}

/// Rewrites a grid-value assignment loop into `partial_dependence(...)`.
fn rewrite_partial_dependence_loop(
    for_stmt: PyNode<'_>,
    init_stmt: PyNode<'_>,
    assign: PyNode<'_>,
    ctx: &ImpLoopCtx<'_>,
    appended: PyNode<'_>,
) -> Option<Vec<Edit>> {
    let lhs = assign.field(SynField::Left)?;
    if lhs.kind() != SynKind::Subscript || lhs.field(SynField::Value)?.text() != ctx.x_copy {
        return None;
    }
    let indices = subscript_indices(lhs);
    let feature = match indices.as_slice() {
        [col] => col.text(),
        [slice, col] if slice.kind() == SynKind::Slice && slice.text() == ":" => col.text(),
        _ => return None,
    };
    let est = parse_mean_predict_estimator(appended, ctx.x_copy)?;
    let grid = for_stmt.field(SynField::Right)?.text();
    validate_edits(vec![
        delete(full_stmt_removal_range(init_stmt)?),
        replace(
            for_stmt.range(),
            format!(
                "{} = partial_dependence({est}, {}, [{feature}], custom_values={{{feature}: {grid}}})[\"average\"][0].tolist()",
                ctx.acc, ctx.x_orig
            ),
        ),
    ])
}

/// Extracts `est` from `est.predict(x_copy).mean()` or `np.mean(est.predict(x_copy))`.
fn parse_mean_predict_estimator<'t>(expr: PyNode<'t>, x_copy: &str) -> Option<&'t str> {
    if expr.kind() != SynKind::Call {
        return None;
    }
    let func = expr.field(SynField::Function)?;
    let pred_call =
        if func.kind() == SynKind::Attribute && func.field(SynField::Attribute)?.text() == "mean" {
            let obj = func.field(SynField::Object)?;
            if obj.kind() == SynKind::Call {
                obj
            } else {
                let (pos, _) = split_call_args(expr)?;
                pos.first().copied()?
            }
        } else {
            return None;
        };
    if pred_call.kind() != SynKind::Call {
        return None;
    }
    let pfn = pred_call.field(SynField::Function)?;
    let (pos, kwargs) = split_call_args(pred_call)?;
    if pfn.kind() == SynKind::Attribute
        && matches!(
            pfn.field(SynField::Attribute)?.text(),
            "predict" | "predict_proba" | "decision_function"
        )
        && kwargs.is_empty()
        && pos.len() == 1
        && pos[0].text() == x_copy
    {
        return Some(pfn.field(SynField::Object)?.text());
    }
    None
}

/// Prefixes bare `Pipeline.fit` keyword arguments with `<last_step_name>__`.
pub fn sklearn_pipeline_fit_params(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let call = call_around(matched)?;
    let recv = call.field(SynField::Function)?.field(SynField::Object)?;
    let pipe_call = if recv.kind() == SynKind::Call {
        recv
    } else if recv.kind() == SynKind::Identifier {
        let stmt = statement_around(call)?;
        let (_, rhs) = find_preceding_assign(stmt, recv.text())?;
        rhs
    } else {
        return None;
    };
    let step_name = pipeline_last_step_name(pipe_call)?;
    let mut edits = Vec::new();
    for arg in call_arg_nodes(call)? {
        if arg.kind() == SynKind::KeywordArgument
            && let Some(key) = arg.field(SynField::Name)
        {
            let name = key.text();
            if !name.contains("__") && !matches!(name, "X" | "y") {
                edits.push(replace(key.range(), format!("{step_name}__{name}")));
            }
        }
    }
    validate_edits(edits)
}

/// Resolves the final step name of a `Pipeline([...])` or `make_pipeline(...)` call.
fn pipeline_last_step_name(pipe_call: PyNode<'_>) -> Option<String> {
    if pipe_call.kind() != SynKind::Call {
        return None;
    }
    let fn_name = callee_leaf(pipe_call)?;
    if fn_name == "Pipeline" {
        let (pos, kwargs) = split_call_args(pipe_call)?;
        let steps = pos.first().copied().or_else(|| find_kw(&kwargs, "steps"))?;
        if steps.kind() != SynKind::List {
            return None;
        }
        let last = steps
            .named_children()
            .filter(|n| n.kind() != SynKind::Comment)
            .last()?;
        if last.kind() != SynKind::Tuple {
            return None;
        }
        let name_node = last
            .named_children()
            .find(|n| n.kind() != SynKind::Comment)?;
        return python_string_literal(name_node);
    }
    if fn_name == "make_pipeline" {
        let (pos, _) = split_call_args(pipe_call)?;
        if pos.is_empty() {
            return None;
        }
        let mut names = Vec::new();
        for step in &pos {
            if step.kind() != SynKind::Call {
                return None;
            }
            let lower = callee_leaf(*step)?.to_lowercase();
            names.push(lower);
        }
        let last = names.pop()?;
        if names.contains(&last) {
            return None;
        }
        return Some(last);
    }
    None
}

/// Hoists `$V = $C(..., warm_start=True)` before a loop and uses `$V.set_params(n_estimators=$N)`.
pub fn sklearn_refit_warm_start(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let assign = if matched.kind() == SynKind::ExpressionStatement {
        matched.named_children().next()?
    } else {
        matched
    };
    if assign.kind() != SynKind::Assignment {
        return None;
    }
    let lhs = assign.field(SynField::Left)?;
    if lhs.kind() != SynKind::Identifier {
        return None;
    }
    let var = lhs.text();
    let rhs = assign.field(SynField::Right)?;
    let (ctor, fit_args) = if rhs.kind() == SynKind::Call
        && rhs.field(SynField::Function).is_some_and(|f| {
            f.kind() == SynKind::Attribute
                && f.field(SynField::Attribute)
                    .is_some_and(|a| a.text() == "fit")
        }) {
        (
            rhs.field(SynField::Function)?.field(SynField::Object)?,
            Some(rhs.field(SynField::Arguments)?.text()),
        )
    } else if rhs.kind() == SynKind::Call {
        (rhs, None)
    } else {
        return None;
    };
    let for_stmt = matched
        .ancestors()
        .find(|n| n.kind() == SynKind::ForStatement)?;
    if value_refs(for_stmt.field(SynField::Body)?, var).any(|usage| {
        usage.range() != lhs.range()
            && usage
                .parent()
                .is_none_or(|p| p.kind() != SynKind::Attribute)
    }) {
        return None;
    }
    let loop_var = for_stmt.field(SynField::Left)?.text();
    let n_est_val = keyword_arg(ctor, "n_estimators")?;
    if n_est_val.text() != loop_var {
        return None;
    }
    let (pos, kwargs) = split_call_args(ctor)?;
    let mut hoisted_args = Vec::new();
    for arg in pos {
        if refers_to(arg, loop_var) {
            return None;
        }
        hoisted_args.push(arg.text().to_owned());
    }
    hoisted_args.push("warm_start=True".to_owned());
    for (k, v) in kwargs {
        if k == "n_estimators" || k == "warm_start" {
            continue;
        }
        if refers_to(v, loop_var) {
            return None;
        }
        hoisted_args.push(format!("{k}={}", v.text()));
    }
    let loop_indent = indent_of(for_stmt)?;
    let ctor_fn = ctor.field(SynField::Function)?.text();
    let in_loop = fit_args.map_or_else(
        || format!("{var}.set_params(n_estimators={loop_var})"),
        |args| format!("{var}.set_params(n_estimators={loop_var}).fit{args}"),
    );
    validate_edits(vec![
        insert(
            for_stmt.range().start,
            format!(
                "{var} = {ctor_fn}({})\n{loop_indent}",
                hoisted_args.join(", ")
            ),
        ),
        replace(matched.range(), in_loop),
    ])
}

/// Extracts step expressions from a `Pipeline([...])` or `make_pipeline(...)` call.
fn pipeline_step_exprs(pipe_call: PyNode<'_>) -> Option<Vec<PyNode<'_>>> {
    let fn_name = callee_leaf(pipe_call)?;
    if fn_name == "make_pipeline" {
        let (pos, _) = split_call_args(pipe_call)?;
        return (!pos.is_empty()).then_some(pos);
    }
    if fn_name == "Pipeline" {
        let (pos, kwargs) = split_call_args(pipe_call)?;
        let steps = pos.first().copied().or_else(|| find_kw(&kwargs, "steps"))?;
        if steps.kind() != SynKind::List {
            return None;
        }
        let mut out = Vec::new();
        for item in steps
            .named_children()
            .filter(|n| n.kind() != SynKind::Comment)
        {
            if item.kind() != SynKind::Tuple {
                return None;
            }
            let elems = non_comment_children(item);
            if elems.len() != 2 {
                return None;
            }
            out.push(elems[1]);
        }
        return (!out.is_empty()).then_some(out);
    }
    None
}

/// Enables metadata routing and adds `.set_fit_request(sample_weight=...)` for TTR over Pipeline.
pub fn sklearn_target_pipeline_weight(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let call = call_around(matched)?;
    let stmt = statement_around(call)?;
    let indent = indent_of(stmt)?;
    let ttr_obj = call.field(SynField::Function)?.field(SynField::Object)?;
    let (ttr_call, inline) = if ttr_obj.kind() == SynKind::Call {
        (ttr_obj, true)
    } else if ttr_obj.kind() == SynKind::Identifier {
        let (_, rhs) = find_preceding_assign(stmt, ttr_obj.text())?;
        (rhs, false)
    } else {
        return None;
    };
    let pipe_call = ttr_call.dfs().find(|n| {
        n.kind() == SynKind::Call
            && callee_leaf(*n).is_some_and(|name| matches!(name, "Pipeline" | "make_pipeline"))
    })?;
    let steps = pipeline_step_exprs(pipe_call)?;
    let last_idx = steps.len().checked_sub(1)?;
    let mut step_edits = Vec::new();
    for (idx, step) in steps.iter().enumerate() {
        if step.kind() == SynKind::String
            || (step.kind() == SynKind::Call && callee_leaf(*step) == Some("set_fit_request"))
        {
            continue;
        }
        let flag = if idx == last_idx { "True" } else { "False" };
        step_edits.push((
            step.range().end..step.range().end,
            format!(".set_fit_request(sample_weight={flag})"),
        ));
    }
    step_edits.sort_by_key(|(r, _)| r.start);
    if inline {
        let updated_stmt = replace_ranges(matched.source(), stmt.range(), &step_edits);
        let wrapped = format!(
            "with sklearn.config_context(enable_metadata_routing=True):\n{indent}{}",
            indent_block_text(&updated_stmt)
        );
        return validate_edits(vec![replace(stmt.range(), wrapped)]);
    }
    let mut edits: Vec<Edit> = step_edits
        .into_iter()
        .map(|(range, text)| replace(range, text))
        .collect();
    edits.push(replace(
        stmt.range(),
        format!(
            "with sklearn.config_context(enable_metadata_routing=True):\n{indent}{}",
            indent_block_text(stmt.text())
        ),
    ));
    validate_edits(edits)
}

/// Wraps single-use scaled/log target + `reg.fit(X, v)` in `TransformedTargetRegressor`.
pub fn sklearn_scaled_target_wrap(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let assign = if matched.kind() == SynKind::ExpressionStatement {
        matched.named_children().next()?
    } else {
        matched
    };
    if assign.kind() != SynKind::Assignment {
        return None;
    }
    let lhs = assign.field(SynField::Left)?;
    let rhs = assign.field(SynField::Right)?;
    if lhs.kind() != SynKind::Identifier || rhs.kind() != SynKind::Call {
        return None;
    }
    let var = lhs.text();
    let assign_stmt = statement_around(assign)?;
    let scope = enclosing_scope(assign_stmt);
    if !accepts_new_names(scope) || value_refs(scope, var).count() != 2 {
        return None;
    }
    let (raw_y, ttr_extra) = parse_target_transform_rhs(rhs)?;
    let (fit_call, y_arg) = find_following_fit_with_y(assign_stmt, var)?;
    let reg = fit_call
        .field(SynField::Function)?
        .field(SynField::Object)?;
    if reg.kind() == SynKind::Identifier
        && value_refs(scope, reg.text()).any(|usage| usage.range().start >= fit_call.range().end)
    {
        return None;
    }
    validate_edits(vec![
        delete(full_stmt_removal_range(assign_stmt)?),
        replace(
            reg.range(),
            format!(
                "TransformedTargetRegressor(regressor={}, {ttr_extra})",
                reg.text()
            ),
        ),
        replace(y_arg.range(), raw_y),
    ])
}

/// Parses `np.log(y)`, `np.log1p(y)`, or `scaler.fit_transform(y[.reshape(...)])`.
fn parse_target_transform_rhs(rhs: PyNode<'_>) -> Option<(&str, String)> {
    let func = rhs.field(SynField::Function)?;
    let fn_leaf = leaf_name(func)?;
    let (pos, kwargs) = split_call_args(rhs)?;
    if !kwargs.is_empty() || pos.len() != 1 {
        return None;
    }
    if matches!(fn_leaf, "log" | "log1p") {
        let inv_leaf = if fn_leaf == "log1p" { "expm1" } else { "exp" };
        let inv_fn = if func.kind() == SynKind::Attribute {
            format!("{}.{inv_leaf}", func.field(SynField::Object)?.text())
        } else {
            inv_leaf.to_owned()
        };
        return Some((
            pos[0].text(),
            format!("func={}, inverse_func={inv_fn}", func.text()),
        ));
    }
    if fn_leaf == "fit_transform" && func.kind() == SynKind::Attribute {
        let scaler = func.field(SynField::Object)?.text();
        let raw_y = if pos[0].kind() == SynKind::Call
            && pos[0].field(SynField::Function).is_some_and(|f| {
                f.kind() == SynKind::Attribute
                    && f.field(SynField::Attribute)
                        .is_some_and(|a| a.text() == "reshape")
            }) {
            pos[0]
                .field(SynField::Function)?
                .field(SynField::Object)?
                .text()
        } else {
            pos[0].text()
        };
        return Some((raw_y, format!("transformer={scaler}")));
    }
    None
}

/// Finds a following `reg.fit(X, var)` call consuming `var` as its target argument.
fn find_following_fit_with_y<'t>(
    assign_stmt: PyNode<'t>,
    var: &str,
) -> Option<(PyNode<'t>, PyNode<'t>)> {
    for next in assign_stmt.next_all() {
        for call in next.dfs().filter(|n| n.kind() == SynKind::Call) {
            let Some(func) = call.field(SynField::Function) else {
                continue;
            };
            if func.kind() != SynKind::Attribute
                || func
                    .field(SynField::Attribute)
                    .is_none_or(|a| a.text() != "fit")
            {
                continue;
            }
            let Some((pos, kwargs)) = split_call_args(call) else {
                continue;
            };
            let y_arg = pos.get(1).copied().or_else(|| find_kw(&kwargs, "y"));
            if let Some(y_node) = y_arg
                && y_node.kind() == SynKind::Identifier
                && y_node.text() == var
            {
                return Some((call, y_node));
            }
        }
    }
    None
}

/// Rewrites `RegressionOutlierDetector(..., column="y")` + `.fit(frame)` to positional column + `.to_numpy()`.
pub fn sklego_regression_outlier_pos(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let call = call_around(matched)?;
    let (pos, _) = split_call_args(call)?;
    let (col_range, col_text, is_kw) = if let Some(val) = keyword_arg(call, "column")
        && val.kind() == SynKind::String
    {
        (val.range(), val.text(), true)
    } else if let Some(arg) = pos.get(1)
        && arg.kind() == SynKind::String
    {
        (arg.range(), arg.text(), false)
    } else {
        return None;
    };
    let frame_arg = find_outlier_fit_frame(call)?;
    if frame_arg.kind() != SynKind::Identifier {
        return None;
    }
    let frame = frame_arg.text();
    let col_repl = if is_kw {
        format!("{frame}.columns.get_loc({col_text})")
    } else {
        format!("column={frame}.columns.get_loc({col_text})")
    };
    validate_edits(vec![
        replace(col_range, col_repl),
        replace(frame_arg.range(), format!("{frame}.to_numpy()")),
    ])
}

/// Locates the `$FRAME` argument of a chained or local `.fit($FRAME)` / `.fit_predict($FRAME)` call.
fn find_outlier_fit_frame(ctor: PyNode<'_>) -> Option<PyNode<'_>> {
    if let Some(attr) = ctor.parent()
        && attr.kind() == SynKind::Attribute
        && attr
            .field(SynField::Attribute)
            .is_some_and(|a| matches!(a.text(), "fit" | "fit_predict"))
        && let Some(fit_call) = attr.parent()
        && fit_call.kind() == SynKind::Call
    {
        let (pos, _) = split_call_args(fit_call)?;
        return pos.into_iter().next();
    }
    let stmt = statement_around(ctor)?;
    let (lhs, rhs) = split_assign_stmt(stmt)?;
    if lhs.kind() != SynKind::Identifier || rhs.range() != ctor.range() {
        return None;
    }
    let det_var = lhs.text();
    for next in stmt.next_all() {
        for call in next.dfs().filter(|n| n.kind() == SynKind::Call) {
            let Some(func) = call.field(SynField::Function) else {
                continue;
            };
            if func.kind() == SynKind::Attribute
                && func
                    .field(SynField::Object)
                    .is_some_and(|o| o.text() == det_var)
                && func
                    .field(SynField::Attribute)
                    .is_some_and(|a| matches!(a.text(), "fit" | "fit_predict"))
                && let Some((pos, _)) = split_call_args(call)
                && let Some(arg) = pos.into_iter().next()
            {
                return Some(arg);
            }
        }
    }
    None
}

/// Rewrites sklego column/type selectors inside a pipeline to `ColumnTransformer(..., verbose_feature_names_out=False)`.
pub fn sklego_selector_to_column_transformer(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let call = call_around(matched)?;
    let mut recv = call.field(SynField::Function)?.field(SynField::Object)?;
    if recv.kind() == SynKind::Call
        && recv.field(SynField::Function).is_some_and(|f| {
            f.kind() == SynKind::Attribute
                && f.field(SynField::Attribute)
                    .is_some_and(|a| a.text() == "fit")
        })
    {
        recv = recv.field(SynField::Function)?.field(SynField::Object)?;
    }
    let pipe_call = if recv.kind() == SynKind::Call {
        recv
    } else if recv.kind() == SynKind::Identifier {
        let stmt = statement_around(call)?;
        let (_, rhs) = find_preceding_assign(stmt, recv.text())?;
        rhs
    } else {
        return None;
    };
    let mut edits = Vec::new();
    for sub in pipe_call.dfs().filter(|n| n.kind() == SynKind::Call) {
        if let Some(repl) = rewrite_sklego_selector_call(sub) {
            edits.push(replace(sub.range(), repl));
        }
    }
    validate_edits(edits)
}

/// Converts a single `ColumnSelector`, `ColumnDropper`, `TypeSelector`, or `PandasTypeSelector` call.
fn rewrite_sklego_selector_call(call: PyNode<'_>) -> Option<String> {
    let cls = callee_leaf(call)?;
    let (pos, kwargs) = split_call_args(call)?;
    match cls {
        "ColumnSelector" => {
            let selected_cols = pos
                .first()
                .copied()
                .or_else(|| find_kw(&kwargs, "columns"))?;
            Some(format!(
                "ColumnTransformer([(\"select\", \"passthrough\", {})], remainder=\"drop\", verbose_feature_names_out=False)",
                selected_cols.text()
            ))
        }
        "ColumnDropper" => {
            let dropped_cols = pos
                .first()
                .copied()
                .or_else(|| find_kw(&kwargs, "columns"))?;
            Some(format!(
                "ColumnTransformer([(\"drop\", \"drop\", {})], remainder=\"passthrough\", verbose_feature_names_out=False)",
                dropped_cols.text()
            ))
        }
        "TypeSelector" | "PandasTypeSelector" => {
            let mut parts = Vec::new();
            let included = pos.first().copied().or_else(|| {
                kwargs
                    .iter()
                    .find(|(name, _)| matches!(*name, "include" | "dtype"))
                    .map(|(_, value)| *value)
            });
            if let Some(inc) = included {
                parts.push(format!("dtype_include={}", inc.text()));
            }
            if let Some(exc) = find_kw(&kwargs, "exclude") {
                parts.push(format!("dtype_exclude={}", exc.text()));
            }
            if parts.is_empty() {
                return None;
            }
            Some(format!(
                "ColumnTransformer([(\"select\", \"passthrough\", make_column_selector({}))], remainder=\"drop\", verbose_feature_names_out=False)",
                parts.join(", ")
            ))
        }
        _ => None,
    }
}

/// Moves removed `XGBoost` `.fit()` kwargs (`eval_metric`, `early_stopping_rounds`, `callbacks`) to ctor or `.set_params()`.
pub fn xgboost_move_fit_keywords(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let call = call_around(matched)?;
    let args_node = call.field(SynField::Arguments)?;
    let items = call_arg_nodes(call)?;
    let mut moved = Vec::new();
    let mut kept = Vec::new();
    for item in items {
        if item.kind() == SynKind::KeywordArgument
            && let Some(name_node) = item.field(SynField::Name)
            && matches!(
                name_node.text(),
                "eval_metric" | "early_stopping_rounds" | "callbacks"
            )
        {
            moved.push((name_node.text(), item.field(SynField::Value)?.text()));
        } else {
            kept.push(item.text());
        }
    }
    if moved.is_empty() {
        return None;
    }
    let obj = call.field(SynField::Function)?.field(SynField::Object)?;
    let moved_str = moved
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join(", ");
    let new_fit_args = format!("({})", kept.join(", "));
    if obj.kind() == SynKind::Call
        && callee_leaf(obj).is_some_and(|n| {
            matches!(
                n,
                "XGBClassifier"
                    | "XGBRegressor"
                    | "XGBRanker"
                    | "XGBRFClassifier"
                    | "XGBRFRegressor"
                    | "XGBModel"
            )
        })
        && let Some((ctor_pos, ctor_kw)) = split_call_args(obj)
        && !moved
            .iter()
            .any(|(k, _)| ctor_kw.iter().any(|(ck, _)| ck == k))
    {
        let mut all_ctor_args: Vec<String> = ctor_pos.iter().map(|a| a.text().to_owned()).collect();
        for (k, v) in ctor_kw {
            all_ctor_args.push(format!("{k}={}", v.text()));
        }
        all_ctor_args.push(moved_str);
        return validate_edits(vec![
            replace(
                obj.field(SynField::Arguments)?.range(),
                format!("({})", all_ctor_args.join(", ")),
            ),
            replace(args_node.range(), new_fit_args),
        ]);
    }
    validate_edits(vec![
        insert(obj.range().end, format!(".set_params({moved_str})")),
        replace(args_node.range(), new_fit_args),
    ])
}

/// Inserts `.shift(1)` before ungrouped integer `.rolling(N)` or `closed="left"` on time-offset windows.
pub fn feature_eng_rolling_shift(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let call = call_around(matched)?;
    if keyword_arg(call, "closed")
        .and_then(python_string_literal)
        .is_some_and(|s| s == "left")
    {
        return None;
    }
    let obj = call.field(SynField::Function)?.field(SynField::Object)?;
    if obj.kind() == SynKind::Call && callee_leaf(obj) == Some("shift") {
        return None;
    }
    let (pos, _) = split_call_args(call)?;
    let window = keyword_arg(call, "window").or_else(|| pos.first().copied())?;
    let is_time_offset = window.kind() == SynKind::String
        || (window.kind() == SynKind::Call
            && callee_leaf(window)
                .is_some_and(|n| matches!(n, "Timedelta" | "DateOffset" | "timedelta")));
    if is_time_offset {
        return validate_edits(vec![
            CallEditor::new(call)?.upsert_keyword("closed", "\"left\"")?,
        ]);
    }
    if window.kind() != SynKind::Integer || is_grouped_expr(obj) {
        return None;
    }
    validate_edits(vec![insert(obj.range().end, ".shift(1)")])
}

/// Checks whether `expr` is a direct `groupby(...)` or `groupby(...)[col]` expression.
fn is_grouped_expr(expr: PyNode<'_>) -> bool {
    let base = if expr.kind() == SynKind::Subscript {
        let Some(val) = expr.field(SynField::Value) else {
            return false;
        };
        val
    } else {
        expr
    };
    base.kind() == SynKind::Call && callee_leaf(base) == Some("groupby")
}

/// Sets `shuffle=False` on `train_test_split(...)` or rewrites `KFold(..., shuffle=True)` to `TimeSeriesSplit`.
pub fn time_series_random_split(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let call = call_around(matched)?;
    let func = call.field(SynField::Function)?;
    let fn_leaf = leaf_name(func)?;
    if fn_leaf == "train_test_split" {
        let (_, kwargs) = split_call_args(call)?;
        if find_kw(&kwargs, "stratify").is_some_and(|value| value.kind() != SynKind::NoneLiteral) {
            return None;
        }
        if keyword_arg(call, "shuffle").is_some_and(|value| value.kind() == SynKind::False) {
            return None;
        }
        return validate_edits(vec![
            CallEditor::new(call)?.upsert_keyword("shuffle", "False")?,
        ]);
    }
    if fn_leaf == "KFold" {
        let (pos, kwargs) = split_call_args(call)?;
        if pos.len() > 1 {
            return None;
        }
        let mut n_splits = pos.first().map(|a| a.text());
        let mut has_shuffle_true = false;
        for (k, v) in kwargs {
            match k {
                "n_splits" => n_splits = Some(v.text()),
                "shuffle" if v.kind() == SynKind::True => has_shuffle_true = true,
                "random_state" => {}
                _ => return None,
            }
        }
        if !has_shuffle_true {
            return None;
        }
        let ts_fn = if func.kind() == SynKind::Attribute {
            format!("{}.TimeSeriesSplit", func.field(SynField::Object)?.text())
        } else {
            "TimeSeriesSplit".to_owned()
        };
        let arg = n_splits.map_or_else(String::new, |n| format!("n_splits={n}"));
        return validate_edits(vec![replace(call.range(), format!("{ts_fn}({arg})"))]);
    }
    None
}

/// Reads `(train_size, test_size)` from the `WalkForward(...)` that `cv_expr` is or names.
fn find_walk_forward_sizes<'t>(
    call: PyNode<'t>,
    cv_expr: PyNode<'t>,
) -> Option<(&'t str, &'t str)> {
    let wf_call = if cv_expr.kind() == SynKind::Call {
        cv_expr
    } else if cv_expr.kind() == SynKind::Identifier {
        let name = cv_expr.text();
        let scope = call
            .ancestors()
            .find(|a| matches!(a.kind(), SynKind::FunctionDefinition | SynKind::Module))?;
        let mut assignments = scope.dfs().filter(|n| {
            n.kind() == SynKind::Assignment
                && n.range().end <= call.range().start
                && n.field(SynField::Left).is_some_and(|l| l.text() == name)
        });
        let assign = assignments.next()?;
        if assignments.next().is_some() {
            return None;
        }
        assign
            .field(SynField::Right)
            .filter(|r| r.kind() == SynKind::Call)?
    } else {
        return None;
    };
    if callee_leaf(wf_call) != Some("WalkForward") {
        return None;
    }
    let (pos, kwargs) = split_call_args(wf_call)?;
    let test_size = find_kw(&kwargs, "test_size")
        .or_else(|| pos.first().copied())?
        .text();
    let train_size = find_kw(&kwargs, "train_size")
        .or_else(|| pos.get(1).copied())?
        .text();
    Some((train_size, test_size))
}

/// Rewrites a walk-forward `GridSearchCV(...)` to `OnlineGridSearch(...)` with the same window sizes.
pub fn skfolio_grid_to_online(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let call = call_around(matched)?;
    let (pos, kwargs) = split_call_args(call)?;
    let estimator = find_kw(&kwargs, "estimator").or_else(|| pos.first().copied())?;
    let param_grid = find_kw(&kwargs, "param_grid").or_else(|| pos.get(1).copied())?;
    let cv_expr = find_kw(&kwargs, "cv")?;
    let (warmup_size, test_size) = find_walk_forward_sizes(call, cv_expr)?;
    validate_edits(vec![replace(
        call.range(),
        format!(
            "OnlineGridSearch({}, {}, warmup_size={warmup_size}, test_size={test_size})",
            estimator.text(),
            param_grid.text()
        ),
    )])
}

/// Rewrites `DictMapper(mapper, default)` to a `FunctionTransformer` over `df.replace(...)`.
pub fn sklego_dict_mapper_to_func(matched: PyNode<'_>) -> Option<Vec<Edit>> {
    let call = call_around(matched)?;
    let (pos, kwargs) = split_call_args(call)?;
    let mapper = find_kw(&kwargs, "mapper").or_else(|| pos.first().copied())?;
    let default = find_kw(&kwargs, "default").or_else(|| pos.get(1).copied());
    let body = match default {
        Some(def) => format!("df.replace({}).fillna({})", mapper.text(), def.text()),
        None => format!("df.replace({})", mapper.text()),
    };
    validate_edits(vec![replace(
        call.range(),
        format!("FunctionTransformer(lambda df: {body})"),
    )])
}

#[cfg(test)]
mod tests {
    use super::*;
    use xpd_fix::edit::splice;
    use xpd_python::SyntaxView;

    /// Applies `fixer` to the innermost node that covers the first `matched` of `source`.
    fn fixed(
        source: &str,
        matched: &str,
        fixer: impl Fn(PyNode<'_>) -> Option<Vec<Edit>>,
    ) -> Option<String> {
        let view = SyntaxView::parse(source);
        let at = source.find(matched)?;
        let node = view
            .root(source)
            .spanning(&(at..at + matched.len()))
            .last()?;
        fixer(node).map(|edits| splice(source, &edits))
    }

    #[test]
    fn shap_masker_is_wrapped_only_when_its_position_is_known() {
        for (args, expected) in [
            (
                "model, masker=X, feature_perturbation='interventional'",
                Some("model, masker=shap.maskers.Independent(X)"),
            ),
            (
                "model, X, feature_dependence='independent'",
                Some("model, shap.maskers.Independent(X)"),
            ),
            ("model, *args, feature_perturbation='interventional'", None),
            ("model, X", None),
        ] {
            let call = format!("shap.LinearExplainer({args})");
            assert_eq!(
                fixed(&call, &call, shap_linear_masker),
                expected.map(|args| format!("shap.LinearExplainer({args})")),
                "{args}"
            );
        }
    }

    #[test]
    fn a_prefit_transform_moves_into_the_pipeline() {
        assert_eq!(
            fixed(
                "cross_val_score(clf, scaler.fit_transform(X), y)\n",
                "scaler.fit_transform(X)",
                wrap_prefit_in_pipeline
            )
            .as_deref(),
            Some("cross_val_score(make_pipeline(scaler, clf), X, y)\n")
        );
        let bound = "Xs = scaler.fit_transform(X)\ncross_val_score(clf, Xs, y)\n";
        assert_eq!(
            fixed(
                bound,
                "Xs = scaler.fit_transform(X)",
                wrap_prefit_in_pipeline
            )
            .as_deref(),
            Some("cross_val_score(make_pipeline(scaler, clf), X, y)\n")
        );
        let reused = format!("{bound}print(Xs)\n");
        assert_eq!(
            fixed(
                &reused,
                "Xs = scaler.fit_transform(X)",
                wrap_prefit_in_pipeline
            ),
            None
        );
    }

    #[test]
    fn a_transform_moves_after_the_split_that_reads_it() {
        assert_eq!(
            fixed(
                "Xs = scaler.fit_transform(X)\na, b, c, d = train_test_split(Xs, y)  # note\n",
                "Xs = scaler.fit_transform(X)",
                encode_before_split
            )
            .as_deref(),
            Some(
                "a, b, c, d = train_test_split(X, y)  # note\na = scaler.fit_transform(a)\nb = scaler.transform(b)\n"
            )
        );
        assert_eq!(
            fixed(
                "def f(X, y):\n    Xs = Scaler().fit_transform(X)\n    return train_test_split(Xs, y)\n",
                "train_test_split(Xs, y)",
                encode_before_split
            )
            .as_deref(),
            Some(
                "def f(X, y):\n    X_train, X_test, y_train, y_test = train_test_split(X, y)\n    transformer = Scaler()\n    X_train = transformer.fit_transform(X_train)\n    X_test = transformer.transform(X_test)\n    return X_train, X_test, y_train, y_test\n"
            )
        );
    }

    #[test]
    fn a_solver_guard_follows_the_line_of_the_solve() {
        let source = |rest: &str| format!("import cvxpy as cp\nprob.solve(){rest}");
        let guard = "if prob.status not in {cp.OPTIMAL, cp.OPTIMAL_INACCURATE}:\n    raise RuntimeError(f\"Solver failed: {prob.status}\")";
        for (rest, expected) in [
            (
                "  # note\nx = 1\n",
                Some(format!("  # note\n{guard}\nx = 1\n")),
            ),
            ("", Some(format!("\n{guard}"))),
            ("; x = 1\n", None),
        ] {
            assert_eq!(
                fixed(&source(rest), "prob.solve()", cvxpy_check_solver_status),
                expected.map(|rest| source(&rest)),
                "{rest:?}"
            );
        }
    }

    #[test]
    fn cv_scores_merge_and_import_cross_validate_once() {
        let calls = "a = cross_val_score(m, X, y, scoring='r2')\nb = cross_val_score(m, X, y, scoring='max_error')\n";
        let merged = "cv_result = cross_validate(m, X, y, scoring=[\"r2\", \"max_error\"])\na = cv_result[\"test_r2\"]\nb = cv_result[\"test_max_error\"]\n";
        for (imports, expected) in [
            (
                "from sklearn.model_selection import cross_val_score\n",
                Some("from sklearn.model_selection import cross_val_score, cross_validate\n"),
            ),
            (
                "from sklearn.model_selection import cross_val_score, cross_validate\n",
                Some("from sklearn.model_selection import cross_val_score, cross_validate\n"),
            ),
            (
                "from sklearn.model_selection import *\n",
                Some(
                    "from sklearn.model_selection import *\nfrom sklearn.model_selection import cross_validate\n",
                ),
            ),
            ("cross_validate = 1\n", None),
        ] {
            assert_eq!(
                fixed(
                    &format!("{imports}\n{calls}"),
                    "cross_val_score(m, X, y, scoring='r2')",
                    sklearn_merge_cross_val_score
                ),
                expected.map(|imports| format!("{imports}\n{merged}")),
                "{imports}"
            );
        }
    }

    #[test]
    fn a_manual_cv_loop_becomes_one_call() {
        let source = "scores = []\nfor tr, te in kf.split(X):\n    m.fit(X[tr], y[tr])\n    scores.append(mean_squared_error(y[te], m.predict(X[te])))\n";
        let header = source.find("for").unwrap();
        let matched = source[header..].trim_end();
        assert_eq!(
            fixed(source, matched, sklearn_manual_cv_loop).as_deref(),
            Some(
                "scores = (-cross_val_score(m, X, y, cv=kf, scoring=\"neg_mean_squared_error\")).tolist()\n"
            )
        );
        let reused = format!("{source}m.predict(X)\n");
        assert_eq!(fixed(&reused, matched, sklearn_manual_cv_loop), None);
    }

    #[test]
    fn an_early_stopping_callback_moves_into_its_loop() {
        let source =
            "cb = EarlyStopping(\n    rounds=5\n)\nfor p in ps:\n    train(p, callbacks=[cb])\n";
        let in_loop = |matched: PyNode<'_>| {
            let read = matched.root().dfs().filter(|node| node.text() == "cb");
            xgboost_fresh_early_stopping(read.last()?)
        };
        assert_eq!(
            fixed(source, "cb", in_loop).as_deref(),
            Some(
                "for p in ps:\n    cb = EarlyStopping(\n        rounds=5\n    )\n    train(p, callbacks=[cb])\n"
            )
        );
        let reused = format!("{source}print(cb)\n");
        let read_in_loop = |matched: PyNode<'_>| {
            let mut reads = matched.root().dfs().filter(|node| node.text() == "cb");
            xgboost_fresh_early_stopping(reads.nth(1)?)
        };
        assert_eq!(fixed(&reused, "cb", read_in_loop), None);
    }

    #[test]
    fn a_pymoo_operator_takes_its_random_state() {
        assert_eq!(
            fixed(
                "class M(Mutation):\n    def _do(self, problem, X, **kwargs):\n        return X + np.random.normal(size=3)\n",
                "np.random.normal(size=3)",
                pymoo_seed_minimize
            )
            .as_deref(),
            Some(
                "class M(Mutation):\n    def _do(self, problem, X, random_state=None, **kwargs):\n        return X + random_state.normal(size=3)\n"
            )
        );
        assert_eq!(
            fixed(
                "np.random.seed(1)\nres = minimize(p, a)\n",
                "np.random.seed(1)",
                pymoo_seed_minimize
            )
            .as_deref(),
            Some("res = minimize(p, a, seed=0)\n")
        );
        for shared_line in [
            "np.random.seed(1); res = minimize(p, a)\n",
            "res = minimize(p, a); np.random.seed(1)\n",
        ] {
            assert_eq!(
                fixed(shared_line, "np.random.seed(1)", pymoo_seed_minimize),
                None,
                "{shared_line}"
            );
        }
    }
}
