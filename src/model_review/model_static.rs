use std::collections::BTreeMap;

use crate::ledger::python_ast::{
    assignments, call_receiver, called_method_name, enclosing_scope, identifier,
    is_cv_search_estimator, is_optuna_integration_symbol, is_optuna_search_cv, is_python_scope,
    local_nodes, positional_call_args, resolved_call, scope_qualified_name,
};
use crate::ledger::{FindingPlace, LedgerFinding};
use crate::names::{is_bound, is_parameter_name};
use crate::syntax::{Node, keyword_arg, string_literal};

use super::Kind;

type Pair = (String, String);

fn pair(args: &[Node<'_>]) -> Option<Pair> {
    Some((identifier(args.first()?)?, identifier(args.get(1)?)?))
}

fn split_pair(left: &Node<'_>, right: &Node<'_>) -> Option<(Pair, Pair)> {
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

fn same_local_binding(use_site: &Node<'_>, name: &str, definition: &Node<'_>) -> bool {
    enclosing_scope(use_site).is_some_and(|scope| {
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

fn constructor_key(call: &Node<'_>) -> Option<String> {
    if matches!(
        called_method_name(call)?.as_str(),
        "fit" | "conformalize" | "fit_conformalize"
    ) {
        return constructor_key(&call_receiver(call)?);
    }
    resolved_call(call)
}

fn dummy(name: &str) -> bool {
    matches!(
        name,
        "sklearn.dummy.DummyClassifier" | "sklearn.dummy.DummyRegressor"
    )
}

fn scale_sensitive(name: &str) -> bool {
    let Some((_, symbol)) = name.rsplit_once('.') else {
        return false;
    };
    matches!(
        symbol,
        "SVR"
            | "SVC"
            | "NuSVR"
            | "NuSVC"
            | "LinearSVR"
            | "LinearSVC"
            | "KNeighborsRegressor"
            | "KNeighborsClassifier"
            | "RadiusNeighborsRegressor"
            | "RadiusNeighborsClassifier"
            | "MLPRegressor"
            | "MLPClassifier"
            | "SGDRegressor"
            | "SGDClassifier"
            | "KernelRidge"
            | "GeneralizedLinearRegressor"
            | "GeneralizedLinearRegressorCV"
    )
}

fn scaler_call(name: &str) -> bool {
    let Some((_, symbol)) = name.rsplit_once('.') else {
        return false;
    };
    matches!(
        symbol,
        "StandardScaler"
            | "RobustScaler"
            | "MinMaxScaler"
            | "MaxAbsScaler"
            | "QuantileTransformer"
            | "PowerTransformer"
            | "Normalizer"
            | "ColumnTransformer"
            | "make_column_transformer"
            | "GroupedTransformer"
            | "TfidfVectorizer"
            | "CountVectorizer"
            | "HashingVectorizer"
            | "SquashingScaler"
            | "TableVectorizer"
            | "MeanNormalizationScaler"
    )
}

fn sklearn_estimator(part: &str, symbol: &str) -> bool {
    const SKLEARN_MODULES: &[&str] = &[
        "calibration",
        "compose",
        "discriminant_analysis",
        "ensemble",
        "gaussian_process",
        "kernel_ridge",
        "linear_model",
        "multiclass",
        "multioutput",
        "naive_bayes",
        "neighbors",
        "neural_network",
        "semi_supervised",
        "svm",
        "tree",
        "dummy",
    ];
    if part == "model_selection" {
        return matches!(
            symbol,
            "TunedThresholdClassifierCV" | "FixedThresholdClassifier"
        );
    }
    SKLEARN_MODULES.contains(&part)
        && symbol.starts_with(char::is_uppercase)
        && !matches!(symbol, "ColumnTransformer" | "ClassifierChain" if part == "compose")
}

fn sklego_estimator(symbol: &str) -> bool {
    matches!(
        symbol,
        "GroupedRegressor"
            | "GroupedClassifier"
            | "HierarchicalRegressor"
            | "HierarchicalClassifier"
            | "ZeroInflatedRegressor"
            | "OrdinalClassifier"
            | "Thresholder"
            | "DecayEstimator"
            | "OutlierClassifier"
            | "ConfusionBalancer"
            | "SubjectiveClassifier"
            | "ImbalancedLinearRegression"
            | "DeadZoneRegressor"
            | "LADRegression"
            | "QuantileRegression"
            | "LowessRegression"
            | "ProbWeightRegression"
            | "DemographicParityClassifier"
            | "EqualOpportunityClassifier"
            | "GMMClassifier"
            | "BayesianGMMClassifier"
    )
}

fn forecast_or_panel_estimator(module: &str, symbol: &str) -> bool {
    (module.starts_with("mlforecast")
        && matches!(
            symbol,
            "MLForecast"
                | "AutoMLForecast"
                | "AutoModel"
                | "AutoLightGBM"
                | "AutoXGBoost"
                | "AutoRidge"
                | "AutoRandomForest"
                | "AutoElasticNet"
                | "AutoLasso"
                | "AutoLinearRegression"
                | "AutoCatboost"
        ))
        || (module.starts_with("statsforecast")
            && matches!(
                symbol,
                "StatsForecast"
                    | "AutoARIMA"
                    | "AutoETS"
                    | "AutoCES"
                    | "AutoTheta"
                    | "AutoMFLES"
                    | "AutoTBATS"
            ))
        || (module.starts_with("statsmodels.")
            && matches!(
                symbol,
                "OLS"
                    | "WLS"
                    | "GLS"
                    | "GLM"
                    | "RLM"
                    | "QuantReg"
                    | "MixedLM"
                    | "Logit"
                    | "Probit"
                    | "Poisson"
                    | "NegativeBinomial"
                    | "ARIMA"
                    | "SARIMAX"
                    | "ExponentialSmoothing"
            ))
        || (module.starts_with("linearmodels")
            && matches!(
                symbol,
                "PanelOLS"
                    | "RandomEffects"
                    | "BetweenOLS"
                    | "FirstDifferenceOLS"
                    | "PooledOLS"
                    | "FamaMacBeth"
                    | "IV2SLS"
                    | "IVGMM"
                    | "AbsorbingLS"
            ))
}

fn estimator(name: &str) -> bool {
    if is_cv_search_estimator(name) {
        return true;
    }
    let Some((module, symbol)) = name.rsplit_once('.') else {
        return false;
    };
    if let Some(part) = module.strip_prefix("sklearn.") {
        return sklearn_estimator(part, symbol);
    }
    if module.starts_with("mapie.") {
        return symbol.ends_with("Classifier")
            || symbol.ends_with("Regressor")
            || symbol.ends_with("Calibrator")
            || symbol.ends_with("Controller");
    }
    if module.starts_with("sklego.") {
        return sklego_estimator(symbol);
    }
    if forecast_or_panel_estimator(module, symbol) {
        return true;
    }
    if module.starts_with("glum")
        && matches!(
            symbol,
            "GeneralizedLinearRegressor" | "GeneralizedLinearRegressorCV"
        )
    {
        return true;
    }
    if module.starts_with("quantile_forest")
        && matches!(
            symbol,
            "RandomForestQuantileRegressor" | "ExtraTreesQuantileRegressor"
        )
    {
        return true;
    }
    if is_optuna_integration_symbol(name) && matches!(symbol, "LightGBMTuner" | "LightGBMTunerCV") {
        return true;
    }
    if module.starts_with("skore")
        && matches!(
            symbol,
            "EstimatorReport" | "CrossValidationReport" | "ComparisonReport" | "evaluate"
        )
    {
        return true;
    }
    if module.starts_with("skrub") && symbol == "tabular_pipeline" {
        return true;
    }
    if module.starts_with("pymc")
        && matches!(
            symbol,
            "Model" | "HSGP" | "HSGPPeriodic" | "Marginal" | "Latent"
        )
    {
        return true;
    }
    (module.starts_with("xgboost")
        && matches!(
            symbol,
            "XGBClassifier" | "XGBRegressor" | "XGBRanker" | "XGBRFClassifier" | "XGBRFRegressor"
        ))
        || (module.starts_with("lightgbm")
            && matches!(symbol, "LGBMClassifier" | "LGBMRegressor" | "LGBMRanker"))
}

fn model_constructor(call: &Node<'_>, scope: &Node<'_>) -> Option<String> {
    let name = constructor_key(call)?;
    if matches!(
        name.as_str(),
        "sklearn.pipeline.Pipeline" | "sklearn.pipeline.make_pipeline"
    ) {
        let contains_estimator = call.dfs().any(|node| {
            if node.kind() == "call" {
                return constructor_key(&node).is_some_and(|name| estimator(&name));
            }
            let Some(name) = identifier(&node) else {
                return false;
            };
            local_nodes(scope)
                .filter_map(|node| assignments(&node))
                .any(|(left, right)| {
                    left.text() == name
                        && same_local_binding(&node, &name, &left)
                        && constructor_key(&right).is_some_and(|name| estimator(&name))
                })
        });
        return contains_estimator.then_some(name);
    }
    (estimator(&name) && !dummy(&name)).then_some(name)
}

fn numeric(call: &Node<'_>, key: &str) -> Option<f64> {
    let value = keyword_arg(call, key)?;
    matches!(value.kind().as_ref(), "integer" | "float").then_some(())?;
    value.text().parse().ok()
}

fn literal(call: &Node<'_>, key: &str) -> Option<String> {
    string_literal(&keyword_arg(call, key)?)
}

fn positive_integer(call: &Node<'_>, name: &str) -> bool {
    keyword_arg(call, name).is_some_and(|node| {
        node.kind() == "integer" && node.text().parse::<u64>().is_ok_and(|value| value > 0)
    })
}

fn grouped_splitter(name: &str) -> bool {
    matches!(
        name,
        "GroupKFold"
            | "StratifiedGroupKFold"
            | "GroupShuffleSplit"
            | "LeaveOneGroupOut"
            | "LeavePGroupsOut"
    )
}

fn local_assignment_value<'t>(node: &Node<'t>) -> Option<Node<'t>> {
    let name = identifier(node)?;
    local_nodes(&enclosing_scope(node)?)
        .filter_map(|item| assignments(&item))
        .find_map(|(left, right)| {
            (left.text() == name && same_local_binding(node, &name, &left)).then_some(right)
        })
}

fn has_argument_unpacking(call: &Node<'_>) -> bool {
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
        for update in local_nodes(&enclosing_scope(fit)?).filter(|node| {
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

fn split_conflict(call: &Node<'_>, nodes: &[Node<'_>]) -> bool {
    if keyword_arg(call, "shuffle").is_some_and(|value| value.kind() != "true")
        || positional_call_args(call)
            .iter()
            .any(|arg| arg.kind().ends_with("splat"))
    {
        return false;
    }
    let Some(original) = pair(&positional_call_args(call)) else {
        return false;
    };
    nodes
        .iter()
        .filter(|other| called_method_name(other).as_deref() == Some("split"))
        .any(|other| {
            let Some(splitter) = call_receiver(other) else {
                return false;
            };
            let argument = positional_call_args(other);
            if pair(&argument).is_some_and(|pair| pair != original)
                || argument.first().and_then(identifier).as_deref() != Some(original.0.as_str())
                || (argument.get(1).is_some() && pair(&argument).is_none())
            {
                return false;
            }
            let split_name = if let Some(name) = identifier(&splitter) {
                nodes
                    .iter()
                    .filter_map(assignments)
                    .find_map(|(left, right)| {
                        (left.text() == name && same_local_binding(&splitter, &name, &left))
                            .then(|| resolved_call(&right))
                            .flatten()
                    })
            } else {
                resolved_call(&splitter)
            };
            let Some(split_name) = split_name else {
                return false;
            };
            if let Some(kind) = split_name.strip_prefix("sklearn.model_selection.") {
                return kind == "TimeSeriesSplit"
                    || (grouped_splitter(kind)
                        && (keyword_arg(other, "groups").or_else(|| argument.get(2).cloned()))
                            .is_some_and(|groups| groups.kind() == "identifier"));
            }
            if let Some(kind) = split_name.strip_prefix("sklego.model_selection.") {
                return matches!(
                    kind,
                    "TimeGapSplit" | "GroupTimeSeriesSplit" | "ClusterFoldValidation"
                );
            }
            if let Some(kind) = split_name.strip_prefix("skfolio.model_selection.") {
                return matches!(
                    kind,
                    "WalkForward" | "CombinatorialPurgedCV" | "MultipleRandomizedCV"
                );
            }
            false
        })
}

fn quantile_fit(call: &Node<'_>) -> Option<f64> {
    let key = match constructor_key(call)?.as_str() {
        "sklearn.ensemble.GradientBoostingRegressor"
            if literal(call, "loss")?.as_str() == "quantile" =>
        {
            "alpha"
        }
        "lightgbm.LGBMRegressor" | "lightgbm.sklearn.LGBMRegressor"
            if literal(call, "objective")?.as_str() == "quantile" =>
        {
            "alpha"
        }
        "xgboost.XGBRegressor" | "xgboost.sklearn.XGBRegressor"
            if literal(call, "objective")?.as_str() == "reg:quantileerror" =>
        {
            "quantile_alpha"
        }
        "quantile_forest.RandomForestQuantileRegressor"
        | "quantile_forest.ExtraTreesQuantileRegressor" => "default_quantiles",
        _ => return None,
    };
    numeric(call, key)
}

fn model_pair_prediction<'t>(
    value: &Node<'t>,
    nodes: &[Node<'t>],
) -> Option<(String, String, String)> {
    let prediction = if let Some(symbol) = identifier(value) {
        nodes
            .iter()
            .filter_map(assignments)
            .find_map(|(left, right)| {
                (left.text() == symbol && same_local_binding(value, &symbol, &left))
                    .then_some(right)
            })?
    } else {
        value.clone()
    };
    let method = called_method_name(&prediction)?;
    if !matches!(
        method.as_str(),
        "predict" | "predict_proba" | "decision_function"
    ) {
        return None;
    }
    let model = identifier(&call_receiver(&prediction)?)?;
    let features = identifier(positional_call_args(&prediction).first()?)?;
    Some((model, features, method))
}

fn metric_score<'t>(call: &Node<'t>, nodes: &[Node<'t>]) -> Option<(String, Pair, String)> {
    if called_method_name(call).as_deref() == Some("score") {
        return Some((
            identifier(&call_receiver(call)?)?,
            pair(&positional_call_args(call))?,
            "score".to_owned(),
        ));
    }
    let name = resolved_call(call)?;
    if !name.starts_with("sklearn.metrics.") {
        return None;
    }
    let args = positional_call_args(call);
    let target = identifier(args.first()?)?;
    let (model, features, method) = model_pair_prediction(args.get(1)?, nodes)?;
    let options: Vec<_> = call
        .field("arguments")?
        .named_children()
        .filter(|item| item.kind() == "keyword_argument")
        .map(|item| item.text().into_owned())
        .collect();
    Some((
        model,
        (features, target),
        format!("{name}/{method}/{options:?}"),
    ))
}

fn fitted_on(call: &Node<'_>, nodes: &[Node<'_>], model: &str, train: &Pair) -> bool {
    nodes.iter().any(|fit| {
        fit.kind() == "call"
            && fit.range().start < call.range().start
            && called_method_name(fit).as_deref() == Some("fit")
            && call_receiver(fit)
                .and_then(|node| identifier(&node))
                .as_deref()
                == Some(model)
            && pair(&positional_call_args(fit)).as_ref() == Some(train)
    })
}

struct LocalReview<'a, 't> {
    file: &'a str,
    nodes: Vec<Node<'t>>,
    findings: Vec<(LedgerFinding<Kind>, Option<String>)>,
}

impl<'t> LocalReview<'_, 't> {
    fn record(&mut self, node: &Node<'_>, kind: Kind, binding: Option<String>, evidence: String) {
        let mut place = FindingPlace::line(self.file, node.start_pos().line() + 1);
        place.column = Some(node.start_pos().column(node) + 1);
        let key = format!(
            "{}\n{}\n{evidence}",
            self.file,
            binding.as_deref().unwrap_or("")
        );
        self.findings.push((
            LedgerFinding {
                kind,
                key,
                places: vec![place],
                evidence,
                weight: 1,
            },
            binding,
        ));
    }

    fn scores(&mut self, call: &Node<'t>) {
        let Some((model, held, metric)) = metric_score(call, &self.nodes) else {
            return;
        };
        let constructor = self
            .nodes
            .iter()
            .filter_map(assignments)
            .find_map(|(left, right)| {
                (left.text() == model && same_local_binding(call, &model, &left)).then_some(right)
            });
        let Some(constructor) = constructor else {
            return;
        };
        let binding = scope_qualified_name(call, &model);
        if resolved_call(call).as_deref() == Some("sklearn.metrics.mean_pinball_loss")
            && let Some(alpha) = numeric(call, "alpha")
            && let Some(quantile) = quantile_fit(&constructor)
            && alpha.to_bits() != quantile.to_bits()
        {
            self.record(call, Kind::MetricLossMismatch, Some(binding.clone()),
                format!("mean_pinball_loss uses alpha {alpha} for {model}, trained at quantile {quantile}. Score the intended quantile."));
        }
        let Some(model_scope) = enclosing_scope(call) else {
            return;
        };
        if model_constructor(&constructor, &model_scope).is_none() {
            return;
        }
        let train = self
            .nodes
            .iter()
            .filter_map(assignments)
            .find_map(|(left, right)| {
                let (train, test) = split_pair(&left, &right)?;
                (test == held
                    && left.range().start < call.range().start
                    && same_local_binding(call, &test.0, &left)
                    && same_local_binding(call, &test.1, &left))
                .then_some(train)
            });
        let Some(train) = train else {
            return;
        };
        if !fitted_on(call, &self.nodes, &model, &train) {
            return;
        }
        let baseline = self.nodes.iter().any(|score| {
            let Some((other, test, scorer)) = metric_score(score, &self.nodes) else {
                return false;
            };
            test == held
                && scorer == metric
                && fitted_on(score, &self.nodes, &other, &train)
                && self
                    .nodes
                    .iter()
                    .filter_map(assignments)
                    .any(|(left, right)| {
                        left.text() == other
                            && same_local_binding(score, &other, &left)
                            && constructor_key(&right).is_some_and(|name| dummy(&name))
                    })
        });
        if !baseline {
            self.record(call, Kind::BaselineNotObserved, Some(binding),
                format!("{model} scores ({}, {}) with no local dummy comparison on the same fit rows, held-out rows and metric.", held.0, held.1));
        }
    }

    fn unscaled_fit(&mut self, call: &Node<'t>) {
        if called_method_name(call).as_deref() != Some("fit") {
            return;
        }
        let Some(target) = call_receiver(call) else {
            return;
        };
        let (binding, constructor_node, constructor_name) = if let Some(model) = identifier(&target)
        {
            let Some(constructor) = self
                .nodes
                .iter()
                .filter_map(assignments)
                .find_map(|(l, r)| {
                    (l.text() == model && same_local_binding(call, &model, &l)).then_some(r)
                })
            else {
                return;
            };
            let Some(name) = constructor_key(&constructor) else {
                return;
            };
            (Some(scope_qualified_name(call, &model)), constructor, name)
        } else {
            let Some(name) = constructor_key(&target) else {
                return;
            };
            (None, target, name)
        };
        if !scale_sensitive(&constructor_name) {
            return;
        }
        if constructor_name.starts_with("glum.")
            && keyword_arg(&constructor_node, "scale_predictors")
                .is_some_and(|value| value.kind() == "true")
        {
            return;
        }
        let scope_has_scaler = self.nodes.iter().any(|node| {
            node.kind() == "call" && resolved_call(node).is_some_and(|name| scaler_call(&name))
        });
        if !scope_has_scaler {
            let short = constructor_name
                .rsplit('.')
                .next()
                .unwrap_or(&constructor_name);
            self.record(
                call,
                Kind::UnscaledModel,
                binding,
                format!(
                    "{short} is fitted without a scaler in scope; wrap it in a Pipeline with StandardScaler or RobustScaler."
                ),
            );
        }
    }

    fn manual_cv_loop(&mut self, stmt: &Node<'t>) {
        if stmt.kind() != "for_statement" {
            return;
        }
        let (Some(left), Some(right), Some(body)) =
            (stmt.field("left"), stmt.field("right"), stmt.field("body"))
        else {
            return;
        };
        let (has_fit, has_eval, has_exempt) = loop_call_flags(&body);
        if !has_fit || has_exempt {
            return;
        }
        if let Some((split_call, train_var)) = split_loop_target(&left, &right) {
            let expanding_walk_forward = is_expanding_walk_forward(&split_call);
            let indexes_train = body.dfs().any(|node| {
                node.kind() == "subscript"
                    && node.field("subscript").is_some_and(|sub| {
                        sub.dfs()
                            .any(|n| n.kind() == "identifier" && n.text() == train_var)
                    })
            });
            if indexes_train && !expanding_walk_forward {
                self.record(
                    stmt,
                    Kind::CvOptimization,
                    None,
                    "Hand-rolled cross-validation loop over .split() calling .fit() per fold. Use cross_validate, cross_val_score, or a library CV helper instead.".to_owned(),
                );
                return;
            }
        }
        if has_eval
            && let Some(cutoff) = identifier(&left)
            && has_cutoff_split(&body, &cutoff)
        {
            self.record(
                stmt,
                Kind::CvOptimization,
                None,
                format!(
                    "Hand-rolled walk-forward loop splitting on {cutoff} and fitting per cutoff. Use TimeSeriesSplit(gap=...), TimeGapSplit, or WalkForward with cross_validate."
                ),
            );
        }
    }
}

fn loop_call_flags(body: &Node<'_>) -> (bool, bool, bool) {
    let mut has_fit = false;
    let mut has_eval = false;
    let mut has_exempt = false;
    for node in body.dfs() {
        if node.kind() != "call" {
            continue;
        }
        match called_method_name(&node).as_deref() {
            Some("fit" | "fit_transform") => has_fit = true,
            Some("predict" | "predict_proba" | "decision_function" | "score") => {
                has_eval = true;
            }
            Some(
                "report" | "should_prune" | "partial_fit" | "conformalize" | "fit_conformalize",
            ) => {
                has_exempt = true;
            }
            _ => {}
        }
    }
    (has_fit, has_eval, has_exempt)
}

fn split_loop_target<'t>(left: &Node<'t>, right: &Node<'t>) -> Option<(Node<'t>, String)> {
    if called_method_name(right).as_deref() == Some("split") {
        let names: Vec<_> = left.named_children().collect();
        let train = (names.len() == 2)
            .then(|| identifier(&names[0]))
            .flatten()?;
        return Some((right.clone(), train));
    }
    if right.kind() == "call"
        && right
            .field("function")
            .and_then(|f| identifier(&f))
            .as_deref()
            == Some("enumerate")
        && let Some(inner) = positional_call_args(right).into_iter().next()
        && called_method_name(&inner).as_deref() == Some("split")
    {
        let outer: Vec<_> = left.named_children().collect();
        let train = outer
            .get(1)
            .filter(|pair| matches!(pair.kind().as_ref(), "tuple_pattern" | "pattern_list"))
            .and_then(|pair| pair.named_children().next())
            .and_then(|node| identifier(&node))?;
        return Some((inner, train));
    }
    None
}

fn is_expanding_walk_forward(split_call: &Node<'_>) -> bool {
    call_receiver(split_call).is_some_and(|recv| {
        recv.kind() == "call"
            && recv.field("function").is_some_and(|f| {
                f.text().as_ref() == "WalkForward" || f.text().as_ref().ends_with(".WalkForward")
            })
            && keyword_arg(&recv, "expand_train").is_some_and(|value| value.kind() == "true")
    })
}

fn has_cutoff_split(body: &Node<'_>, cutoff: &str) -> bool {
    let mut has_past = false;
    let mut has_future = false;
    for node in body.dfs() {
        if node.kind() != "comparison_operator" {
            continue;
        }
        let mentions_cutoff = node
            .dfs()
            .any(|n| n.kind() == "identifier" && n.text() == cutoff);
        if !mentions_cutoff {
            continue;
        }
        let text = node.text();
        if text.contains("<=") || text.contains('<') {
            has_past = true;
        }
        if text.contains(">=") || text.contains('>') {
            has_future = true;
        }
    }
    has_past && has_future
}

pub(super) struct ModelStaticReview {
    pub(super) bindings: BTreeMap<String, Vec<usize>>,
    pub(super) findings: Vec<(LedgerFinding<Kind>, Option<String>)>,
}

pub(super) fn inspect_models(root: &Node<'_>, file: &str) -> ModelStaticReview {
    let mut bindings: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    let mut findings = Vec::new();
    for scope in root.dfs().filter(is_python_scope) {
        let mut review = LocalReview {
            file,
            nodes: local_nodes(&scope).collect(),
            findings: Vec::new(),
        };
        for item in review.nodes.clone() {
            if let Some((left, right)) = assignments(&item)
                && let Some(name) = identifier(&left)
                && model_constructor(&right, &scope).is_some()
            {
                bindings
                    .entry(scope_qualified_name(&item, &name))
                    .or_default()
                    .push(item.start_pos().line() + 1);
            }
            if item.kind() == "for_statement" {
                review.manual_cv_loop(&item);
                continue;
            }
            if item.kind() != "call" {
                continue;
            }
            if resolved_call(&item).as_deref() == Some("sklearn.model_selection.train_test_split")
                && split_conflict(&item, &review.nodes)
            {
                review.record(&item, Kind::SplitMismatch, None, "A shuffled holdout splits the same inputs as a forward or group-aware splitter in this scope.".to_owned());
            }
            review.scores(&item);
            review.unscaled_fit(&item);
        }
        findings.extend(review.findings);
    }
    ModelStaticReview { bindings, findings }
}

fn test_named(name: &str) -> bool {
    name.split(|letter: char| !letter.is_ascii_alphabetic())
        .any(|word| word.eq_ignore_ascii_case("test"))
        && !name.to_ascii_lowercase().contains("train")
}

fn evaluation_pair(fit: &Node<'_>, library: &str) -> Option<Pair> {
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
    let scope = enclosing_scope(fit)?;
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

pub(super) fn model_binding_at(root: &Node<'_>, line: usize, column: usize) -> Option<String> {
    let call = root.dfs().find(|node| {
        node.kind() == "call"
            && node.start_pos().line() + 1 == line
            && node.start_pos().column(node) + 1 == column
    })?;
    Some(scope_qualified_name(
        &call,
        &identifier(&call_receiver(&call)?)?,
    ))
}
