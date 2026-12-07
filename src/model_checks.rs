//! Pure static Python AST checks for `OptunaSearchCV` group leakage and booster early stopping.

use crate::names::{is_bound, is_parameter_name};
use crate::python_ast::{
    assignments, call_receiver, called_method_name, enclosing_lexical_scope, identifier,
    is_optuna_search_cv, local_nodes, positional_call_args, resolved_call,
};
use crate::syntax::{Node, keyword_arg};

pub(crate) type Pair = (String, String);

pub(crate) fn pair(args: &[Node<'_>]) -> Option<Pair> {
    Some((identifier(args.first()?)?, identifier(args.get(1)?)?))
}

pub(crate) fn split_pair(left: &Node<'_>, right: &Node<'_>) -> Option<(Pair, Pair)> {
    if !matches!(left.kind().as_ref(), "pattern_list" | "tuple_pattern")
        || resolved_call(right)?.as_str() != "sklearn.model_selection.train_test_split"
    {
        return None;
    }
    let names: Vec<_> = left.named_children().collect();
    let [a, b, c, d] = names.as_slice() else {
        return None;
    };
    Some((
        (identifier(a)?, identifier(c)?),
        (identifier(b)?, identifier(d)?),
    ))
}

pub(crate) fn same_local_binding(use_site: &Node<'_>, name: &str, definition: &Node<'_>) -> bool {
    enclosing_lexical_scope(use_site).is_some_and(|scope| {
        let mut binds = local_nodes(&scope).filter(|node| {
            node.kind() == "identifier"
                && node.text() == name
                && (is_bound(node) || is_parameter_name(node))
        });
        binds.next().is_some_and(|bound| {
            definition.range().contains(&bound.range().start)
                && bound.range().start < use_site.range().start
        }) && binds.next().is_none()
    })
}

pub(crate) fn positive_integer(call: &Node<'_>, name: &str) -> bool {
    keyword_arg(call, name).is_some_and(|node| {
        node.kind() == "integer" && node.text().parse::<u64>().is_ok_and(|value| value > 0)
    })
}

pub(crate) fn grouped_splitter(name: &str) -> bool {
    matches!(
        name,
        "GroupKFold"
            | "StratifiedGroupKFold"
            | "GroupShuffleSplit"
            | "LeaveOneGroupOut"
            | "LeavePGroupsOut"
    )
}

pub(crate) fn local_assignment_value<'t>(node: &Node<'t>) -> Option<Node<'t>> {
    let name = identifier(node)?;
    local_nodes(&enclosing_lexical_scope(node)?)
        .filter_map(|item| assignments(&item))
        .find_map(|(left, right)| {
            (left.text() == name && same_local_binding(node, &name, &left)).then_some(right)
        })
}

pub(crate) fn has_argument_unpacking(call: &Node<'_>) -> bool {
    call.field("arguments").is_some_and(|arguments| {
        arguments
            .named_children()
            .any(|arg| matches!(arg.kind().as_ref(), "dictionary_splat" | "list_splat"))
    })
}

fn statement_block(node: &Node<'_>) -> Option<usize> {
    node.ancestors()
        .find(|parent| matches!(parent.kind().as_ref(), "block" | "module"))
        .map(|parent| parent.node_id())
}

enum CvParameterUpdate<'t> {
    Unchanged,
    Known(Node<'t>),
    Unknown,
}

impl<'t> CvParameterUpdate<'t> {
    fn apply(self, previous: Option<Node<'t>>) -> Option<Node<'t>> {
        match self {
            Self::Unchanged => previous,
            Self::Known(cv) => Some(cv),
            Self::Unknown => None,
        }
    }
}

fn cv_parameter_update<'t>(call: &Node<'t>) -> CvParameterUpdate<'t> {
    if let Some(cv) = keyword_arg(call, "cv") {
        CvParameterUpdate::Known(cv)
    } else if has_argument_unpacking(call) {
        CvParameterUpdate::Unknown
    } else {
        CvParameterUpdate::Unchanged
    }
}

fn cv_parameter_write<'t>(node: &Node<'t>, search_name: &str) -> CvParameterUpdate<'t> {
    if let Some((target, value)) = assignments(node)
        && target.kind() == "attribute"
        && target
            .field("attribute")
            .is_some_and(|field| field.text() == "cv")
        && target
            .field("object")
            .and_then(|object| identifier(&object))
            .as_deref()
            == Some(search_name)
    {
        return CvParameterUpdate::Known(value);
    }
    if called_method_name(node).as_deref() == Some("set_params")
        && call_receiver(node)
            .and_then(|object| identifier(&object))
            .as_deref()
            == Some(search_name)
    {
        return cv_parameter_update(node);
    }
    CvParameterUpdate::Unchanged
}

fn standalone_cv_update_before_fit(update: &Node<'_>, fit: &Node<'_>) -> bool {
    update
        .parent()
        .is_some_and(|parent| parent.kind() == "expression_statement")
        && statement_block(update)
            .is_some_and(|block| fit.ancestors().any(|parent| parent.node_id() == block))
}

fn cv_parameter_chain(mut call: Node<'_>) -> Option<(Node<'_>, CvParameterUpdate<'_>)> {
    let mut update = CvParameterUpdate::Unchanged;
    while called_method_name(&call).as_deref() == Some("set_params") {
        if matches!(update, CvParameterUpdate::Unchanged) {
            update = cv_parameter_update(&call);
        }
        call = call_receiver(&call)?;
    }
    Some((call, update))
}

fn optuna_search_cv_splitter<'t>(fit: &Node<'t>, search: &Node<'t>) -> Option<Node<'t>> {
    let (search, fit_update) = cv_parameter_chain(search.clone())?;
    let search_value = local_assignment_value(&search).unwrap_or_else(|| search.clone());
    let (constructor, initializer_update) = cv_parameter_chain(search_value)?;
    if !resolved_call(&constructor).is_some_and(|name| is_optuna_search_cv(&name)) {
        return None;
    }
    let mut cv = initializer_update.apply(keyword_arg(&constructor, "cv"));
    if matches!(fit_update, CvParameterUpdate::Unchanged)
        && let Some(name) = identifier(&search)
    {
        for update in local_nodes(&enclosing_lexical_scope(fit)?).filter(|node| {
            let start = node.range().start;
            start > constructor.range().start
                && start < fit.range().start
                && matches!(node.kind().as_ref(), "call" | "assignment")
        }) {
            match cv_parameter_write(&update, &name) {
                CvParameterUpdate::Unchanged => {}
                CvParameterUpdate::Known(value)
                    if standalone_cv_update_before_fit(&update, fit) =>
                {
                    cv = Some(value);
                }
                _ => cv = None,
            }
        }
    }
    let cv = fit_update.apply(cv)?;
    Some(local_assignment_value(&cv).unwrap_or(cv))
}

/// Checks whether OptunaSearchCV.fit omits the group labels required by its splitter.
pub(crate) fn optuna_search_cv_missing_groups(fit: &Node<'_>) -> bool {
    if positional_call_args(fit)
        .get(2)
        .is_some_and(|groups| groups.kind() != "none")
        || keyword_arg(fit, "groups").is_some_and(|groups| groups.kind() != "none")
        || has_argument_unpacking(fit)
    {
        return false;
    }
    let Some(search) = call_receiver(fit) else {
        return false;
    };
    optuna_search_cv_splitter(fit, &search)
        .and_then(|cv| resolved_call(&cv))
        .is_some_and(|name| {
            name == "sklego.model_selection.GroupTimeSeriesSplit"
                || name
                    .strip_prefix("sklearn.model_selection.")
                    .is_some_and(grouped_splitter)
        })
}

pub(crate) fn test_named(name: &str) -> bool {
    name.split(|letter: char| !letter.is_ascii_alphabetic())
        .any(|word| word.eq_ignore_ascii_case("test"))
        && !name.to_ascii_lowercase().contains("train")
}

pub(crate) fn evaluation_pair(fit: &Node<'_>, library: &str) -> Option<Pair> {
    if let Some(eval) = keyword_arg(fit, "eval_set") {
        if eval.kind() != "list" {
            return None;
        }
        let entries: Vec<_> = eval
            .named_children()
            .filter(|item| item.kind() != "comment")
            .collect();
        let [entry] = entries.as_slice() else {
            return None;
        };
        if entry.kind() != "tuple" {
            return None;
        }
        let values: Vec<_> = entry.named_children().collect();
        return (values.len() == 2).then(|| pair(&values)).flatten();
    }
    (library == "lightgbm").then_some(())?;
    Some((
        identifier(&keyword_arg(fit, "eval_X")?)?,
        identifier(&keyword_arg(fit, "eval_y")?)?,
    ))
}

/// Returns the resolved test pair when a booster fit uses it for stopping and later scores it.
pub(crate) fn early_stop_test_pair(fit: &Node<'_>, library: &str) -> Option<(String, String)> {
    let model = identifier(&call_receiver(fit)?)?;
    let test = evaluation_pair(fit, library)?;
    if !test_named(&test.0) || !test_named(&test.1) {
        return None;
    }
    let scope = enclosing_lexical_scope(fit)?;
    let nodes: Vec<_> = local_nodes(&scope).collect();
    let constructor = nodes
        .iter()
        .filter_map(assignments)
        .find_map(|(left, right)| {
            (left.text() == model && same_local_binding(fit, &model, &left)).then_some(right)
        })?;
    let constructor_name = resolved_call(&constructor)?;
    let symbol = constructor_name.rsplit('.').next()?;
    let stopping = match library {
        "xgboost" => {
            matches!(symbol, "XGBClassifier" | "XGBRegressor")
                && constructor_name.starts_with("xgboost.")
                && positive_integer(&constructor, "early_stopping_rounds")
        }
        "lightgbm" => {
            matches!(symbol, "LGBMClassifier" | "LGBMRegressor")
                && constructor_name.starts_with("lightgbm.")
                && keyword_arg(fit, "callbacks").is_some_and(|callbacks| {
                    matches!(callbacks.kind().as_ref(), "list" | "tuple")
                        && callbacks.named_children().any(|callback| {
                            matches!(
                                resolved_call(&callback).as_deref(),
                                Some(
                                    "lightgbm.early_stopping" | "lightgbm.callback.early_stopping"
                                )
                            )
                        })
                })
        }
        _ => false,
    };
    if !stopping {
        return None;
    }
    let split = nodes.iter().filter_map(assignments).any(|(left, right)| {
        split_pair(&left, &right).is_some_and(|(_, held)| held == test)
            && same_local_binding(fit, &test.0, &left)
            && same_local_binding(fit, &test.1, &left)
    });
    let scores_test = nodes.iter().any(|call| {
        call.range().start > fit.range().start
            && called_method_name(call).as_deref() == Some("score")
            && call_receiver(call)
                .and_then(|node| identifier(&node))
                .as_deref()
                == Some(&model)
            && pair(&positional_call_args(call)).as_ref() == Some(&test)
    });
    (split && scores_test).then_some(test)
}
