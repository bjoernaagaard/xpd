//! Scope-level `NumPy` legacy `np.random.*` to `np.random.default_rng` translator.

use serde::Deserialize;

use super::scope::{
    body_insertion_point, enclosing_def_or_class, fresh_name, indent_of, scope_allows_rewrite,
};
use crate::names::FileIndex;
use crate::syntax::Node;
use crate::text_edit::Replacement;

const DIRECT_GENERATOR_METHODS: &[&str] = &[
    "beta",
    "binomial",
    "bytes",
    "chisquare",
    "choice",
    "dirichlet",
    "exponential",
    "f",
    "gamma",
    "geometric",
    "gumbel",
    "hypergeometric",
    "laplace",
    "logistic",
    "lognormal",
    "logseries",
    "multinomial",
    "multivariate_normal",
    "negative_binomial",
    "noncentral_chisquare",
    "noncentral_f",
    "normal",
    "pareto",
    "permutation",
    "poisson",
    "power",
    "rayleigh",
    "shuffle",
    "standard_cauchy",
    "standard_exponential",
    "standard_gamma",
    "standard_normal",
    "standard_t",
    "triangular",
    "uniform",
    "vonmises",
    "wald",
    "weibull",
    "zipf",
];

/// Configuration for the zero-hole seeded `scopeRngMigrate` rewrite operator.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct RngMigrateSpec {
    #[serde(default)]
    pub(crate) var_name: Option<String>,
}

/// How an unseeded scope receives its `NumPy` `Generator`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RngScopeMode {
    Local,
    Param,
}

/// Summary of `np.random.*` calls inside one enclosing scope.
#[derive(Debug)]
pub(crate) struct ScopeRngSummary {
    pub(crate) np_alias: String,
    pub(crate) call_count: usize,
    pub(crate) has_seed_call: bool,
    pub(crate) in_function: bool,
    pub(crate) existing_params: Vec<String>,
}

/// Summarizes `np.random.*` calls in the scope containing `matched` for plan evidence.
pub(crate) fn summarize_scope(matched: &Node<'_>) -> ScopeRngSummary {
    let scope = enclosing_def_or_class(matched).unwrap_or_else(|| matched.root().root());
    let in_function = scope.kind() == "function_definition";
    let mut np_alias = None;
    let mut call_count = 0;
    let mut has_seed_call = false;
    for node in scope.dfs() {
        if node.kind() != "call" {
            continue;
        }
        let Some((alias, method)) = legacy_random_call(&node) else {
            continue;
        };
        if np_alias.is_none() {
            np_alias = Some(alias);
        }
        if method == "seed" {
            has_seed_call = true;
        } else {
            call_count += 1;
        }
    }
    let existing_params = if in_function {
        scope
            .field("parameters")
            .map(|p| {
                p.dfs()
                    .filter(|n| n.kind() == "identifier" && crate::names::is_parameter_name(n))
                    .map(|n| n.text().into_owned())
                    .collect()
            })
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    ScopeRngSummary {
        np_alias: np_alias.unwrap_or_else(|| "np".to_owned()),
        call_count,
        has_seed_call,
        in_function,
        existing_params,
    }
}

/// Translates a seeded scope starting at `np.random.seed(...)` into `rng = np.random.default_rng(...)`.
pub(crate) fn scope_rng_migrate(
    spec: &RngMigrateSpec,
    matched: &Node<'_>,
    source: &str,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    let (np_alias, method) = legacy_random_call(matched)?;
    if method != "seed" {
        return None;
    }
    let stmt = matched.parent()?;
    if stmt.kind() != "expression_statement" {
        return None;
    }
    let scope = enclosing_def_or_class(matched).unwrap_or_else(|| matched.root().root());
    scope_allows_rewrite(&scope)?;
    if scope
        .dfs()
        .any(|n| matches!(n.kind().as_ref(), "global_statement" | "nonlocal_statement"))
    {
        return None;
    }
    let seed_pos = stmt.range().start;
    let mut calls = Vec::new();
    for node in scope.dfs() {
        if node.kind() != "call" || node.range() == matched.range() {
            continue;
        }
        if in_nested_def(&node, &scope) {
            continue;
        }
        let Some((alias, m)) = legacy_random_call(&node) else {
            continue;
        };
        if alias != np_alias || m == "seed" || node.range().start < seed_pos {
            return None;
        }
        if !supports_method(&m) {
            return None;
        }
        calls.push((node, m));
    }
    let var = fresh_name(index, spec.var_name.as_deref().unwrap_or("rng"));
    let seed_args = matched.field("arguments")?.text();
    let mut edits = Vec::with_capacity(calls.len() + 1);
    edits.push(Replacement {
        range: matched.range(),
        text: format!("{var} = {np_alias}.random.default_rng{seed_args}"),
    });
    for (call, method) in calls {
        edits.push(translate_call(&call, &method, &var, source)?);
    }
    edits.sort_by_key(|r| (r.range.start, r.range.end));
    if edits.windows(2).any(|w| w[0].range.end > w[1].range.start) {
        return None;
    }
    Some(edits)
}

fn generator_parameter(
    scope: &Node<'_>,
    source: &str,
    var_name: &str,
    np: &str,
) -> Option<Replacement> {
    let params = scope.field("parameters")?;
    let close = params.range().end.checked_sub(1)?;
    let annotation = format!("{var_name}: {np}.random.Generator | None = None");
    let (offset, text) = if let Some(kwargs) = params
        .named_children()
        .find(|p| p.kind() == "dictionary_splat_pattern" || p.text().starts_with("**"))
    {
        (kwargs.range().start, format!("{annotation}, "))
    } else {
        let prefix = if !params.named_children().any(|c| c.kind() != "comment") {
            ""
        } else if source[..close].trim_end().ends_with(',') {
            " "
        } else {
            ", "
        };
        (close, format!("{prefix}{annotation}"))
    };
    Some(Replacement {
        range: offset..offset,
        text,
    })
}

/// Translates every legacy `np.random.*` call in `matched`'s scope using explicit plan parameters.
pub(crate) fn migrate_scope_rng_with_params(
    matched: &Node<'_>,
    source: &str,
    mode: RngScopeMode,
    seed_expr: &str,
    var_name: &str,
) -> Option<Vec<Replacement>> {
    let scope = enclosing_def_or_class(matched).unwrap_or_else(|| matched.root().root());
    scope_allows_rewrite(&scope)?;
    let mut np_alias = None;
    let mut calls = Vec::new();
    let mut seed_stmt: Option<Node<'_>> = None;
    for node in scope.dfs() {
        if node.kind() != "call" || in_nested_def(&node, &scope) {
            continue;
        }
        let Some((alias, method)) = legacy_random_call(&node) else {
            continue;
        };
        if np_alias.is_none() {
            np_alias = Some(alias.clone());
        } else if np_alias.as_deref() != Some(alias.as_str()) {
            return None;
        }
        if method == "seed" {
            if seed_stmt.is_some() {
                return None;
            }
            seed_stmt = Some(node);
            continue;
        }
        if !supports_method(&method) {
            continue;
        }
        calls.push((node, method));
    }
    if calls.is_empty() && seed_stmt.is_none() {
        return None;
    }
    let np = np_alias?;
    let mut edits = Vec::new();
    if let Some(seed_call) = seed_stmt {
        edits.push(Replacement {
            range: seed_call.range(),
            text: format!("{var_name} = {np}.random.default_rng({seed_expr})"),
        });
    } else if mode == RngScopeMode::Param && scope.kind() == "function_definition" {
        edits.push(generator_parameter(&scope, source, var_name, &np)?);
        let insert_node = body_insertion_point(&scope)?;
        let indent = indent_of(source, &insert_node)?;
        let offset = insert_node.range().start;
        edits.push(Replacement {
            range: offset..offset,
            text: format!(
                "if {var_name} is None:\n{indent}    {var_name} = {np}.random.default_rng({seed_expr})\n{indent}"
            ),
        });
    } else if scope.kind() == "function_definition" {
        let insert_node = body_insertion_point(&scope)?;
        let indent = indent_of(source, &insert_node)?;
        let offset = insert_node.range().start;
        edits.push(Replacement {
            range: offset..offset,
            text: format!("{var_name} = {np}.random.default_rng({seed_expr})\n{indent}"),
        });
    } else {
        let first_call = calls.first()?;
        let stmt = first_call
            .0
            .ancestors()
            .find(|n| n.parent().is_some_and(|p| p.kind() == "module"))?;
        let offset = stmt.range().start;
        edits.push(Replacement {
            range: offset..offset,
            text: format!("{var_name} = {np}.random.default_rng({seed_expr})\n"),
        });
    }
    for (call, method) in calls {
        if let Some(rep) = translate_call(&call, &method, var_name, source) {
            edits.push(rep);
        }
    }
    edits.sort_by_key(|r| (r.range.start, r.range.end));
    if edits.windows(2).any(|w| w[0].range.end > w[1].range.start) {
        return None;
    }
    Some(edits)
}

fn legacy_random_call(call: &Node<'_>) -> Option<(String, String)> {
    let func = call.field("function")?;
    if func.kind() != "attribute" {
        return None;
    }
    let method = func.field("attribute")?.text().into_owned();
    let mid = func.field("object")?;
    if mid.kind() != "attribute" || mid.field("attribute")?.text() != "random" {
        return None;
    }
    let root = mid.field("object")?;
    let alias = root.text();
    if !matches!(alias.as_ref(), "np" | "numpy") {
        return None;
    }
    Some((alias.into_owned(), method))
}

fn supports_method(method: &str) -> bool {
    matches!(
        method,
        "rand" | "randn" | "randint" | "random" | "random_sample" | "sample" | "ranf"
    ) || DIRECT_GENERATOR_METHODS.contains(&method)
}

fn in_nested_def(node: &Node<'_>, scope: &Node<'_>) -> bool {
    node.ancestors()
        .take_while(|a| a.range() != scope.range())
        .any(|a| {
            matches!(
                a.kind().as_ref(),
                "function_definition" | "class_definition"
            )
        })
}

fn translate_call(call: &Node<'_>, method: &str, var: &str, _source: &str) -> Option<Replacement> {
    let args = call.field("arguments")?;
    let text = match method {
        "rand" | "randn" => {
            let target = if method == "rand" {
                "random"
            } else {
                "standard_normal"
            };
            let items: Vec<Node<'_>> = args
                .named_children()
                .filter(|n| n.kind() != "comment")
                .collect();
            if items.iter().any(|n| {
                matches!(
                    n.kind().as_ref(),
                    "keyword_argument" | "list_splat" | "dictionary_splat"
                )
            }) {
                return None;
            }
            match items.as_slice() {
                [] => format!("{var}.{target}()"),
                [only] => format!("{var}.{target}({})", only.text()),
                many => {
                    let dims: Vec<_> = many.iter().map(|n| n.text().into_owned()).collect();
                    format!("{var}.{target}(({}))", dims.join(", "))
                }
            }
        }
        "randint" => format!("{var}.integers{}", args.text()),
        "random" | "random_sample" | "sample" | "ranf" => format!("{var}.random{}", args.text()),
        direct if DIRECT_GENERATOR_METHODS.contains(&direct) => {
            format!("{var}.{direct}{}", args.text())
        }
        _ => return None,
    };
    Some(Replacement {
        range: call.range(),
        text,
    })
}
