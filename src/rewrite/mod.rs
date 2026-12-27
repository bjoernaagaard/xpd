//! Single-file Python structural rewriters dispatched from YAML `metadata.structuralFix` keys.

pub(crate) mod algebra;
mod array_fixes;
mod bind;
pub(crate) mod call_edit;
mod loop_expand;
mod ml_fixes;
mod multi_site;
pub(crate) mod native_fixes;
mod pandas_fixes;
mod python_edit;
pub(crate) mod scope;

use ast_grep_core::{NodeMatch, tree_sitter::StrDoc};
use ast_grep_language::SupportLang;
use serde::Deserialize;
use xpd_python::PyNode;
use xpd_rules::fixers::{plotly, python, stats};

use bind::bind_call_arguments;
use loop_expand::{accumulator_target, inline_loop, rebase_multiline_indent, result_name};
use scope::{LambdaPolicy, enclosing_statement_with, replace_ranges};

use crate::names::FileIndex;
use crate::syntax::Node;
use crate::text_edit::Replacement;

/// Flat kebab-case registry of every structural single-file rewriter selectable from rule YAML.
#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum StructuralFix {
    BindArgument,
    SingleLoop,
    NestedLoop,
    MultiLineArgument,
    MergeDicts,
    UnpackDict,
    FrontInsert,
    Slots,
    Deprecated,
    ArrayDefault,
    Smallest,
    Largest,
    Ranks,
    RepeatedBlock,
    DeleteOrPassStatement,
    ShapLinearMasker,
    SkrubChooseLogLow,
    StatsmodelsOlsToWls,
    TslearnPerTimeseries,
    ChainPrecedingPandasOutput,
    MlforecastKnownInverse,
    ModelDiagKnownFunctional,
    PandasMergeLeftAnti,
    ArchRescaledUnits,
    ArchInsertCompute,
    DspyConfigureToContext,
    EbmZeroInteractions,
    MapieCollapsePredictInterval,
    NormalizeNumpyAlias,
    PlotlySentenceCaseTitle,
    PymooSeedMinimize,
    PythonPerfCounter,
    UnaliasImport,
    DataclassToNamedTuple,
    SetdefaultToDefaultdict,
    QuantilePercentToFraction,
    ScipyDropUnknownOption,
    SklegoSplinePositive,
    SkrubEvenMinhashComponents,
    StatsforecastAddFitted,
    XgboostQuantileRef,
    XgboostFreshEarlyStopping,
    NumpyAxisReduceLoop,
    NumpyIndexedSumLoop,
    NumpyFileRoundtrip,
    NumpyGrowthInLoop,
    NumpyMaskPerLabel,
    NumpyRandomDrawLoop,
    NumpyRngInLoop,
    NumpyElementLoop,
    NumpyRecurrenceLoop,
    PolarsCollectInLoop,
    PolarsConcatInLoop,
    PolarsGroupbyJoinOver,
    PolarsSequentialWithColumns,
    PolarsSqlFrameGlobals,
    PolarsRowIteration,
    ScipyLegacyInterpolate,
    ScipyLegacyOdeint,
    ScipyLegacyOptimize,
    ScipySolveInLoop,
    ScipyStatsInColumnLoop,
    PandasAggregateMergeBack,
    PandasAssignEchoKeywords,
    PandasColumnLoop,
    PandasColumnLoopToLong,
    PandasConcatInLoop,
    PandasCsvRoundTrip,
    PandasFilterBeforeFrame,
    PandasFilterLadder,
    PandasFrameColumnWrite,
    PandasFrameGrowthInLoop,
    PandasFrameRebuiltFromColumns,
    PandasGroupbyLoopCollects,
    PandasNestedNpWhere,
    PandasReassignLadder,
    PandasGroupbyApplyKey,
    PandasIndexLoop,
    PandasNamedAggLambda,
    PandasNumpyRoundTrip,
    PandasPickleHdfRoundtrip,
    PandasQueryString,
    PandasReadCsvConverters,
    PandasRepeatRowsCrossMerge,
    PandasRowLoop,
    PandasZipOverColumns,
    ArchForecastPerOrigin,
    SklearnShipsEncoder,
    EncodeBeforeSplit,
    WrapPrefitInPipeline,
    CvxpyMutateConstraints,
    CvxpySolveAsStatus,
    CvxpySqrtSquareToAbs,
    CvxpyCheckSolverStatus,
    HamiltonCopyMutatedParam,
    LightgbmManualCvLoop,
    MapieRefitPerConfidenceLevel,
    MlforecastIntervalsCalibration,
    PymooDeclareConstraints,
    PlotlySplitDualYAxis,
    PlotlyGaugeBullet,
    PlotlyPieToBar,
    PlotlyPolarBarToBar,
    SkfolioFitOnHoldout,
    SkfolioMetadataRouting,
    SkfolioGuardFailedPortfolio,
    SklearnCalibrateBalanced,
    SklearnMergeCrossValScore,
    SklearnManualCvLoop,
    SklearnManualImportanceLoop,
    SklearnPipelineFitParams,
    SklearnRefitWarmStart,
    SklearnTargetPipelineWeight,
    SklearnScaledTargetWrap,
    SklegoRegressionOutlierPos,
    SklegoSelectorToColumnTransformer,
    XgboostMoveFitKeywords,
    FeatureEngRollingShift,
    TimeSeriesRandomSplit,
    MatplotlibToPlotly,
    PlotlyMinimalBoxInk,
    PlotlySmallBarToTable,
    PlotlyDirectLineLabels,
    SkfolioGridToOnline,
    SklegoDictMapperToFunc,
    NumpySliceFillSearchsorted,
    PandasRepeatedResetIndex,
    CitationToReferences,
}

impl StructuralFix {
    fn statement(
        self,
        expr: &Node<'_>,
        source: &str,
        index: &FileIndex<'_>,
    ) -> Option<Replacement> {
        if matches!(self, Self::SingleLoop | Self::NestedLoop)
            && let Some(rep) = expand_for_iterable(self, expr, source, index)
        {
            return Some(rep);
        }
        let lambdas = if matches!(self, Self::BindArgument | Self::MultiLineArgument) {
            LambdaPolicy::Allow
        } else {
            LambdaPolicy::Forbid
        };
        let (statement, scope, indent) = enclosing_statement_with(expr, source, lambdas)?;
        let loops = matches!(self, Self::SingleLoop | Self::NestedLoop | Self::MergeDicts);
        if loops && scope.kind() == "module" {
            return None;
        }
        let returned = statement.named_children().next()?;
        let assignment = (returned.kind() == "assignment").then_some(&returned);
        let value = match assignment {
            Some(assign) => assign.field("right")?,
            None => returned.clone(),
        };
        let mut lines = Vec::new();
        let direct = expr.range() == value.range();
        let direct_target = assignment
            .filter(|_| direct && loops)
            .and_then(|assignment| accumulator_target(assignment, &statement, &scope));
        let collected = match &direct_target {
            Some(target) => target.text().into_owned(),
            None => result_name(expr, index)?,
        };
        let mut replacements = Vec::new();
        if !direct {
            bind_call_arguments(expr, &value, &statement, &collected, &mut replacements)?;
        } else if statement.kind() == "expression_statement" && assignment.is_none() {
            return None;
        }
        let text = match self {
            Self::BindArgument | Self::MultiLineArgument if !direct => {
                let raw = expr.text();
                let rebased = rebase_multiline_indent(&raw, source, expr.range().start, indent);
                let rhs = if expr.kind() == "generator_expression" && !rebased.starts_with('(') {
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
                let result = collected.clone();
                let init = match expr.kind().as_ref() {
                    "dictionary_comprehension" => "{}",
                    "set_comprehension" => "set()",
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
                lines.extend(inline_loop(
                    index, expr, source, &scope, &result, self, indent,
                )?);
                if direct_target.is_none() {
                    if direct {
                        replacements.push((expr.range(), collected));
                    }
                    lines.push(replace_ranges(source, statement.range(), &replacements));
                }
                lines.join(&format!("\n{indent}"))
            }
            _ => return None,
        };
        Some(Replacement {
            range: statement.range(),
            text,
        })
    }
}

fn is_supported_loop_expr(spec: StructuralFix, expr: &Node<'_>) -> bool {
    match spec {
        StructuralFix::MergeDicts => matches!(
            expr.kind().as_ref(),
            "list_comprehension" | "dictionary_comprehension"
        ),
        _ => {
            matches!(
                expr.kind().as_ref(),
                "list_comprehension" | "dictionary_comprehension" | "set_comprehension"
            ) || (expr.kind() == "generator_expression" && is_eager_generator_consumer(expr))
        }
    }
}

fn is_eager_generator_consumer(expr: &Node<'_>) -> bool {
    let outer = match expr.parent() {
        Some(p) if p.kind() == "parenthesized_expression" => p,
        _ => expr.clone(),
    };
    let call = match outer.parent() {
        Some(p)
            if p.kind() == "call"
                && p.field("arguments")
                    .is_some_and(|a| a.range() == outer.range()) =>
        {
            p
        }
        Some(args) if args.kind() == "argument_list" && args.named_children().count() == 1 => {
            match args.parent().filter(|p| p.kind() == "call") {
                Some(c) => c,
                None => return false,
            }
        }
        _ => return false,
    };
    let Some(func) = call.field("function") else {
        return false;
    };
    let leaf = match func.kind().as_ref() {
        "identifier" => func.text(),
        "attribute" => match func.field("attribute") {
            Some(attr) => attr.text(),
            None => return false,
        },
        _ => return false,
    };
    matches!(
        leaf.as_ref(),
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

fn expand_for_iterable(
    spec: StructuralFix,
    expr: &Node<'_>,
    source: &str,
    index: &FileIndex<'_>,
) -> Option<Replacement> {
    if !matches!(
        expr.kind().as_ref(),
        "list_comprehension" | "set_comprehension" | "generator_expression"
    ) {
        return None;
    }
    let outer = match expr.parent() {
        Some(p) if p.kind() == "parenthesized_expression" => p,
        _ => expr.clone(),
    };
    let for_stmt = outer.parent().filter(|p| p.kind() == "for_statement")?;
    if for_stmt.field("right")?.range() != outer.range() {
        return None;
    }
    let parent = for_stmt
        .parent()
        .filter(|parent| parent.kind() == "block")?;
    let scope = scope::enclosing_def_or_class(&parent)?;
    if scope.kind() != "function_definition" {
        return None;
    }
    scope::scope_allows_rewrite(&scope)?;
    if expr.dfs().any(|node| {
        matches!(
            node.kind().as_ref(),
            "lambda" | "named_expression" | "comment" | "async" | "await"
        )
    }) {
        return None;
    }
    let indent = scope::indent_of(source, &for_stmt)?;
    let collected = result_name(expr, index)?;
    let init = if expr.kind() == "set_comprehension" {
        "set()"
    } else {
        "[]"
    };
    let mut lines = vec![format!("{collected} = {init}")];
    lines.extend(inline_loop(
        index, expr, source, &scope, &collected, spec, indent,
    )?);
    let header_prefix = &source[for_stmt.range().start..outer.range().start];
    lines.push(format!("{header_prefix}{collected}"));
    Some(Replacement {
        range: for_stmt.range().start..outer.range().end,
        text: lines.join(&format!("\n{indent}")),
    })
}

fn is_core_async_guarded(spec: StructuralFix) -> bool {
    matches!(
        spec,
        StructuralFix::MultiLineArgument
            | StructuralFix::MergeDicts
            | StructuralFix::UnpackDict
            | StructuralFix::FrontInsert
            | StructuralFix::Slots
            | StructuralFix::Deprecated
            | StructuralFix::ArrayDefault
            | StructuralFix::Smallest
            | StructuralFix::Largest
            | StructuralFix::Ranks
            | StructuralFix::RepeatedBlock
    )
}

fn inside_async_function(matched: &Node<'_>) -> bool {
    matched
        .ancestors()
        .chain(std::iter::once(matched.clone()))
        .filter(|node| node.kind() == "function_definition")
        .any(|node| node.children().any(|child| child.kind() == "async"))
}

/// Applies one [`StructuralFix`] to `matched`, returning validated sorted non-overlapping edits.
#[expect(
    clippy::too_many_lines,
    reason = "Single flat dispatch table over every structural rewriter variant."
)]
pub(crate) fn build_fix(
    spec: StructuralFix,
    matched: &NodeMatch<'_, StrDoc<SupportLang>>,
    python_node: Option<PyNode<'_>>,
    source: &str,
    index: &FileIndex<'_>,
) -> Option<Vec<Replacement>> {
    if let Some(fixer) = python_fixer(spec) {
        return python_node
            .and_then(fixer)
            .map(|edits| algebra::replacements(&edits));
    }
    let node: &Node<'_> = matched;
    if is_core_async_guarded(spec) && inside_async_function(node) {
        return None;
    }
    let edits = match spec {
        StructuralFix::FrontInsert => multi_site::front_insert(matched, source),
        StructuralFix::Slots => multi_site::slots(matched, source),
        StructuralFix::Deprecated => multi_site::deprecated(matched, source),
        StructuralFix::ArrayDefault => multi_site::array_default(matched, source),
        StructuralFix::UnpackDict => loop_expand::unpack(matched, source, index),
        StructuralFix::Smallest | StructuralFix::Largest | StructuralFix::Ranks => {
            bind::sort(spec, matched, source, index)
        }
        StructuralFix::RepeatedBlock => crate::bloat::repeated_block_fix(matched, source),
        StructuralFix::BindArgument
        | StructuralFix::SingleLoop
        | StructuralFix::NestedLoop
        | StructuralFix::MultiLineArgument
        | StructuralFix::MergeDicts => Some(vec![spec.statement(matched, source, index)?]),

        StructuralFix::ChainPrecedingPandasOutput => {
            pandas_fixes::chain_preceding_pandas_output(node)
        }
        StructuralFix::PandasMergeLeftAnti => pandas_fixes::pandas_merge_left_anti(node, source),
        StructuralFix::PandasRepeatedResetIndex => {
            pandas_fixes::pandas_repeated_reset_index(node, source)
        }
        StructuralFix::PandasAggregateMergeBack => {
            pandas_fixes::pandas_aggregate_merge_back(matched)
        }
        StructuralFix::PandasAssignEchoKeywords => {
            pandas_fixes::pandas_assign_echo_keywords(matched, source)
        }
        StructuralFix::PandasColumnLoop => pandas_fixes::pandas_column_loop(matched, source),
        StructuralFix::PandasColumnLoopToLong => {
            pandas_fixes::pandas_column_loop_to_long(matched, source)
        }
        StructuralFix::PandasConcatInLoop => {
            pandas_fixes::pandas_concat_in_loop(matched, source, index)
        }
        StructuralFix::PandasCsvRoundTrip => pandas_fixes::pandas_csv_round_trip(matched),
        StructuralFix::PandasFilterBeforeFrame => {
            pandas_fixes::pandas_filter_before_frame(matched, source)
        }
        StructuralFix::PandasFilterLadder => pandas_fixes::pandas_filter_ladder(matched, source),
        StructuralFix::PandasFrameColumnWrite => {
            pandas_fixes::pandas_frame_column_write(matched, source, index)
        }
        StructuralFix::PandasFrameGrowthInLoop => {
            pandas_fixes::pandas_frame_growth_in_loop(matched, source, index)
        }
        StructuralFix::PandasFrameRebuiltFromColumns => {
            pandas_fixes::pandas_frame_rebuilt_from_columns(matched)
        }
        StructuralFix::PandasGroupbyLoopCollects => {
            pandas_fixes::pandas_groupby_loop_collects(matched, source)
        }
        StructuralFix::PandasNestedNpWhere => pandas_fixes::pandas_nested_np_where(matched),
        StructuralFix::PandasReassignLadder => {
            pandas_fixes::pandas_reassign_ladder(matched, source)
        }
        StructuralFix::PandasGroupbyApplyKey => pandas_fixes::pandas_groupby_apply_key(matched),
        StructuralFix::PandasIndexLoop => pandas_fixes::pandas_index_loop(matched, source),
        StructuralFix::PandasNamedAggLambda => {
            pandas_fixes::pandas_named_agg_lambda(matched, source, index)
        }
        StructuralFix::PandasNumpyRoundTrip => pandas_fixes::pandas_numpy_round_trip(matched),
        StructuralFix::PandasPickleHdfRoundtrip => {
            pandas_fixes::pandas_pickle_hdf_roundtrip(matched)
        }
        StructuralFix::PandasQueryString => pandas_fixes::pandas_query_string(matched, index),
        StructuralFix::PandasReadCsvConverters => {
            pandas_fixes::pandas_read_csv_converters(matched, source)
        }
        StructuralFix::PandasRepeatRowsCrossMerge => {
            pandas_fixes::pandas_repeat_rows_cross_merge(matched, index)
        }
        StructuralFix::PandasRowLoop => pandas_fixes::pandas_row_loop(matched, source),
        StructuralFix::PandasZipOverColumns => {
            pandas_fixes::pandas_zip_over_columns(matched, source)
        }

        StructuralFix::NormalizeNumpyAlias => array_fixes::normalize_numpy_alias(node, index),
        StructuralFix::ScipyDropUnknownOption => {
            array_fixes::scipy_drop_unknown_option(node, source)
        }
        StructuralFix::NumpySliceFillSearchsorted => {
            array_fixes::numpy_slice_fill_searchsorted(node, source, index)
        }
        StructuralFix::NumpyAxisReduceLoop => array_fixes::numpy_axis_reduce_loop(matched, source),
        StructuralFix::NumpyIndexedSumLoop => array_fixes::numpy_indexed_sum_loop(matched, index),
        StructuralFix::NumpyFileRoundtrip => array_fixes::numpy_file_roundtrip(matched),
        StructuralFix::NumpyGrowthInLoop => {
            array_fixes::numpy_growth_in_loop(matched, source, index)
        }
        StructuralFix::NumpyMaskPerLabel => array_fixes::numpy_mask_per_label(matched, source),
        StructuralFix::NumpyRandomDrawLoop => array_fixes::numpy_random_draw_loop(matched, source),
        StructuralFix::NumpyRngInLoop => array_fixes::numpy_rng_in_loop(matched, source, index),
        StructuralFix::NumpyElementLoop => array_fixes::numpy_element_loop(matched, source, index),
        StructuralFix::NumpyRecurrenceLoop => {
            array_fixes::numpy_recurrence_loop(matched, source, index)
        }
        StructuralFix::PolarsCollectInLoop => {
            array_fixes::polars_collect_in_loop(matched, source, index)
        }
        StructuralFix::PolarsConcatInLoop => {
            array_fixes::polars_concat_in_loop(matched, source, index)
        }
        StructuralFix::PolarsGroupbyJoinOver => {
            array_fixes::polars_groupby_join_over(matched, source)
        }
        StructuralFix::PolarsSequentialWithColumns => {
            array_fixes::polars_sequential_with_columns(matched, source)
        }
        StructuralFix::PolarsSqlFrameGlobals => {
            array_fixes::polars_sql_frame_globals(matched, source, index)
        }
        StructuralFix::PolarsRowIteration => array_fixes::polars_row_iteration(matched, source),
        StructuralFix::ScipyLegacyInterpolate => {
            array_fixes::scipy_legacy_interpolate(matched, source, index)
        }
        StructuralFix::ScipyLegacyOdeint => {
            array_fixes::scipy_legacy_odeint(matched, source, index)
        }
        StructuralFix::ScipyLegacyOptimize => {
            array_fixes::scipy_legacy_optimize(matched, source, index)
        }
        StructuralFix::ScipySolveInLoop => array_fixes::scipy_solve_in_loop(matched, source, index),
        StructuralFix::ScipyStatsInColumnLoop => {
            array_fixes::scipy_stats_in_column_loop(matched, source)
        }

        StructuralFix::ShapLinearMasker => ml_fixes::shap_linear_masker(node, source),
        StructuralFix::SkrubChooseLogLow => ml_fixes::skrub_choose_log_low(node),
        StructuralFix::TslearnPerTimeseries => ml_fixes::tslearn_per_timeseries(node, source),
        StructuralFix::MlforecastKnownInverse => {
            ml_fixes::mlforecast_known_inverse(node, source, index)
        }
        StructuralFix::DspyConfigureToContext => {
            ml_fixes::dspy_configure_to_context(node, source, index)
        }
        StructuralFix::EbmZeroInteractions => ml_fixes::ebm_zero_interactions(node, source),
        StructuralFix::MapieCollapsePredictInterval => {
            ml_fixes::mapie_collapse_predict_interval(node, source)
        }
        StructuralFix::PymooSeedMinimize => ml_fixes::pymoo_seed_minimize(node, source),
        StructuralFix::SklegoSplinePositive => ml_fixes::sklego_spline_positive(node, source),
        StructuralFix::SkrubEvenMinhashComponents => ml_fixes::skrub_even_minhash_components(node),
        StructuralFix::XgboostQuantileRef => ml_fixes::xgboost_quantile_ref(node, source),
        StructuralFix::XgboostFreshEarlyStopping => {
            ml_fixes::xgboost_fresh_early_stopping(node, source)
        }
        StructuralFix::SkfolioGridToOnline => ml_fixes::skfolio_grid_to_online(node),
        StructuralFix::SklegoDictMapperToFunc => ml_fixes::sklego_dict_mapper_to_func(node),
        StructuralFix::SklearnShipsEncoder => ml_fixes::sklearn_ships_encoder(node),
        StructuralFix::EncodeBeforeSplit => ml_fixes::encode_before_split(node, source, index),
        StructuralFix::WrapPrefitInPipeline => ml_fixes::wrap_prefit_in_pipeline(node, source),
        StructuralFix::CvxpyMutateConstraints => {
            ml_fixes::cvxpy_mutate_constraints(node, source, index)
        }
        StructuralFix::CvxpySolveAsStatus => ml_fixes::cvxpy_solve_as_status(node, source, index),
        StructuralFix::CvxpySqrtSquareToAbs => ml_fixes::cvxpy_sqrt_square_to_abs(node, index),
        StructuralFix::CvxpyCheckSolverStatus => {
            ml_fixes::cvxpy_check_solver_status(node, source, index)
        }
        StructuralFix::HamiltonCopyMutatedParam => {
            ml_fixes::hamilton_copy_mutated_param(node, source)
        }
        StructuralFix::LightgbmManualCvLoop => ml_fixes::lightgbm_manual_cv_loop(node, source),
        StructuralFix::MapieRefitPerConfidenceLevel => {
            ml_fixes::mapie_refit_per_confidence(node, source, index)
        }
        StructuralFix::MlforecastIntervalsCalibration => {
            ml_fixes::mlforecast_intervals_calibration(node, source)
        }
        StructuralFix::PymooDeclareConstraints => ml_fixes::pymoo_declare_constraints(node, source),
        StructuralFix::SkfolioFitOnHoldout => ml_fixes::skfolio_fit_on_holdout(node, source),
        StructuralFix::SkfolioMetadataRouting => {
            ml_fixes::skfolio_metadata_routing(node, source, index)
        }
        StructuralFix::SkfolioGuardFailedPortfolio => {
            ml_fixes::skfolio_guard_failed_portfolio(node, source)
        }
        StructuralFix::SklearnCalibrateBalanced => ml_fixes::sklearn_calibrate_balanced(node),
        StructuralFix::SklearnMergeCrossValScore => {
            ml_fixes::sklearn_merge_cross_val_score(node, source, index)
        }
        StructuralFix::SklearnManualCvLoop => ml_fixes::sklearn_manual_cv_loop(node, source),
        StructuralFix::SklearnManualImportanceLoop => {
            ml_fixes::sklearn_manual_importance_loop(node, source)
        }
        StructuralFix::SklearnPipelineFitParams => ml_fixes::sklearn_pipeline_fit_params(node),
        StructuralFix::SklearnRefitWarmStart => ml_fixes::sklearn_refit_warm_start(node, source),
        StructuralFix::SklearnTargetPipelineWeight => {
            ml_fixes::sklearn_target_pipeline_weight(node, source)
        }
        StructuralFix::SklearnScaledTargetWrap => {
            ml_fixes::sklearn_scaled_target_wrap(node, source)
        }
        StructuralFix::SklegoRegressionOutlierPos => ml_fixes::sklego_regression_outlier_pos(node),
        StructuralFix::SklegoSelectorToColumnTransformer => {
            ml_fixes::sklego_selector_to_column_transformer(node)
        }
        StructuralFix::XgboostMoveFitKeywords => ml_fixes::xgboost_move_fit_keywords(node),
        StructuralFix::FeatureEngRollingShift => ml_fixes::feature_eng_rolling_shift(node, source),
        StructuralFix::TimeSeriesRandomSplit => ml_fixes::time_series_random_split(node, source),

        StructuralFix::CitationToReferences => {
            crate::reference_rules::docstring_citation_fix(node, source)
        }
        StructuralFix::DeleteOrPassStatement
        | StructuralFix::PythonPerfCounter
        | StructuralFix::UnaliasImport
        | StructuralFix::DataclassToNamedTuple
        | StructuralFix::SetdefaultToDefaultdict
        | StructuralFix::PlotlySentenceCaseTitle
        | StructuralFix::PlotlySplitDualYAxis
        | StructuralFix::PlotlyGaugeBullet
        | StructuralFix::PlotlyPieToBar
        | StructuralFix::PlotlyPolarBarToBar
        | StructuralFix::MatplotlibToPlotly
        | StructuralFix::PlotlyMinimalBoxInk
        | StructuralFix::PlotlySmallBarToTable
        | StructuralFix::PlotlyDirectLineLabels
        | StructuralFix::StatsmodelsOlsToWls
        | StructuralFix::ModelDiagKnownFunctional
        | StructuralFix::ArchRescaledUnits
        | StructuralFix::ArchInsertCompute
        | StructuralFix::QuantilePercentToFraction
        | StructuralFix::StatsforecastAddFitted
        | StructuralFix::ArchForecastPerOrigin => unreachable!("handled by python_fixer"),
    }?;
    python_edit::validate_edits(edits)
}

type PythonFixer = fn(PyNode<'_>) -> Option<Vec<xpd_fix::Edit>>;

/// Returns the [`xpd_rules::fixers`] implementation for a migrated [`StructuralFix`], or `None`
/// when `spec` still uses the legacy ast-grep path.
fn python_fixer(spec: StructuralFix) -> Option<PythonFixer> {
    Some(match spec {
        StructuralFix::DeleteOrPassStatement => python::delete_or_pass_statement,
        StructuralFix::PythonPerfCounter => python::python_perf_counter,
        StructuralFix::UnaliasImport => python::unalias_import,
        StructuralFix::DataclassToNamedTuple => python::dataclass_to_namedtuple,
        StructuralFix::SetdefaultToDefaultdict => python::setdefault_to_defaultdict,
        StructuralFix::PlotlySentenceCaseTitle => plotly::plotly_sentence_case_title,
        StructuralFix::PlotlySplitDualYAxis => plotly::plotly_split_dual_y_axis,
        StructuralFix::PlotlyGaugeBullet => plotly::plotly_gauge_bullet,
        StructuralFix::PlotlyPieToBar => plotly::plotly_pie_to_bar,
        StructuralFix::PlotlyPolarBarToBar => plotly::plotly_polar_bar_to_bar,
        StructuralFix::MatplotlibToPlotly => plotly::matplotlib_to_plotly,
        StructuralFix::PlotlyMinimalBoxInk => plotly::plotly_minimal_box_ink,
        StructuralFix::PlotlySmallBarToTable => plotly::plotly_small_bar_to_table,
        StructuralFix::PlotlyDirectLineLabels => plotly::plotly_direct_line_labels,
        StructuralFix::StatsmodelsOlsToWls => stats::statsmodels_ols_to_wls,
        StructuralFix::ModelDiagKnownFunctional => stats::model_diag_known_functional,
        StructuralFix::ArchRescaledUnits => stats::arch_rescaled_units,
        StructuralFix::ArchInsertCompute => stats::arch_insert_compute,
        StructuralFix::QuantilePercentToFraction => stats::quantile_percent_to_fraction,
        StructuralFix::StatsforecastAddFitted => stats::statsforecast_add_fitted,
        StructuralFix::ArchForecastPerOrigin => stats::arch_forecast_per_origin,
        _ => return None,
    })
}
