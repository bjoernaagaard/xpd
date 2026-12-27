//! Single-file Python structural rewriters dispatched from YAML `metadata.structuralFix` keys.

pub(crate) mod algebra;
pub(crate) mod call_edit;
mod pandas_fixes;
mod python_edit;
pub(crate) mod scope;

use ast_grep_core::{NodeMatch, tree_sitter::StrDoc};
use ast_grep_language::SupportLang;
use serde::Deserialize;
use xpd_python::{PyNode, SynKind};
use xpd_rules::fixers::{array, core, ml, plotly, python, stats};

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

fn inside_async_function(matched: PyNode<'_>) -> bool {
    matched
        .ancestors()
        .chain(std::iter::once(matched))
        .filter(|node| node.kind() == SynKind::FunctionDefinition)
        .any(|node| {
            node.children()
                .any(|child| child.kind() == SynKind::TokenAsync)
        })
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
        let node = python_node?;
        if is_core_async_guarded(spec) && inside_async_function(node) {
            return None;
        }
        return fixer(node).map(|edits| algebra::replacements(&edits));
    }
    let node: &Node<'_> = matched;
    let edits = match spec {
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

        StructuralFix::BindArgument
        | StructuralFix::SingleLoop
        | StructuralFix::NestedLoop
        | StructuralFix::MultiLineArgument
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
        | StructuralFix::CitationToReferences
        | StructuralFix::NormalizeNumpyAlias
        | StructuralFix::ScipyDropUnknownOption
        | StructuralFix::NumpySliceFillSearchsorted
        | StructuralFix::NumpyAxisReduceLoop
        | StructuralFix::NumpyIndexedSumLoop
        | StructuralFix::NumpyFileRoundtrip
        | StructuralFix::NumpyGrowthInLoop
        | StructuralFix::NumpyMaskPerLabel
        | StructuralFix::NumpyRandomDrawLoop
        | StructuralFix::NumpyRngInLoop
        | StructuralFix::NumpyElementLoop
        | StructuralFix::NumpyRecurrenceLoop
        | StructuralFix::PolarsCollectInLoop
        | StructuralFix::PolarsConcatInLoop
        | StructuralFix::PolarsGroupbyJoinOver
        | StructuralFix::PolarsSequentialWithColumns
        | StructuralFix::PolarsSqlFrameGlobals
        | StructuralFix::PolarsRowIteration
        | StructuralFix::ScipyLegacyInterpolate
        | StructuralFix::ScipyLegacyOdeint
        | StructuralFix::ScipyLegacyOptimize
        | StructuralFix::ScipySolveInLoop
        | StructuralFix::ScipyStatsInColumnLoop
        | StructuralFix::DeleteOrPassStatement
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
        | StructuralFix::ArchForecastPerOrigin
        | StructuralFix::ShapLinearMasker
        | StructuralFix::SkrubChooseLogLow
        | StructuralFix::TslearnPerTimeseries
        | StructuralFix::MlforecastKnownInverse
        | StructuralFix::DspyConfigureToContext
        | StructuralFix::EbmZeroInteractions
        | StructuralFix::MapieCollapsePredictInterval
        | StructuralFix::PymooSeedMinimize
        | StructuralFix::SklegoSplinePositive
        | StructuralFix::SkrubEvenMinhashComponents
        | StructuralFix::XgboostQuantileRef
        | StructuralFix::XgboostFreshEarlyStopping
        | StructuralFix::SkfolioGridToOnline
        | StructuralFix::SklegoDictMapperToFunc
        | StructuralFix::SklearnShipsEncoder
        | StructuralFix::EncodeBeforeSplit
        | StructuralFix::WrapPrefitInPipeline
        | StructuralFix::CvxpyMutateConstraints
        | StructuralFix::CvxpySolveAsStatus
        | StructuralFix::CvxpySqrtSquareToAbs
        | StructuralFix::CvxpyCheckSolverStatus
        | StructuralFix::HamiltonCopyMutatedParam
        | StructuralFix::LightgbmManualCvLoop
        | StructuralFix::MapieRefitPerConfidenceLevel
        | StructuralFix::MlforecastIntervalsCalibration
        | StructuralFix::PymooDeclareConstraints
        | StructuralFix::SkfolioFitOnHoldout
        | StructuralFix::SkfolioMetadataRouting
        | StructuralFix::SkfolioGuardFailedPortfolio
        | StructuralFix::SklearnCalibrateBalanced
        | StructuralFix::SklearnMergeCrossValScore
        | StructuralFix::SklearnManualCvLoop
        | StructuralFix::SklearnManualImportanceLoop
        | StructuralFix::SklearnPipelineFitParams
        | StructuralFix::SklearnRefitWarmStart
        | StructuralFix::SklearnTargetPipelineWeight
        | StructuralFix::SklearnScaledTargetWrap
        | StructuralFix::SklegoRegressionOutlierPos
        | StructuralFix::SklegoSelectorToColumnTransformer
        | StructuralFix::XgboostMoveFitKeywords
        | StructuralFix::FeatureEngRollingShift
        | StructuralFix::TimeSeriesRandomSplit => unreachable!("handled by python_fixer"),
    }?;
    python_edit::validate_edits(edits)
}

type PythonFixer = fn(PyNode<'_>) -> Option<Vec<xpd_fix::Edit>>;

/// Returns the [`xpd_rules::fixers`] implementation for a migrated [`StructuralFix`], or `None`
/// when `spec` still uses the legacy ast-grep path.
fn python_fixer(spec: StructuralFix) -> Option<PythonFixer> {
    Some(match spec {
        StructuralFix::BindArgument | StructuralFix::MultiLineArgument => core::bind_argument,
        StructuralFix::SingleLoop => core::single_loop,
        StructuralFix::NestedLoop => core::nested_loop,
        StructuralFix::MergeDicts => core::merge_dicts,
        StructuralFix::UnpackDict => core::unpack_dict,
        StructuralFix::FrontInsert => core::front_insert,
        StructuralFix::Slots => core::slots,
        StructuralFix::Deprecated => core::deprecated,
        StructuralFix::ArrayDefault => core::array_default,
        StructuralFix::Smallest => core::smallest,
        StructuralFix::Largest => core::largest,
        StructuralFix::Ranks => core::ranks,
        StructuralFix::RepeatedBlock => core::repeated_block_fix,
        StructuralFix::CitationToReferences => core::docstring_citation_fix,
        StructuralFix::NormalizeNumpyAlias => array::normalize_numpy_alias,
        StructuralFix::ScipyDropUnknownOption => array::scipy_drop_unknown_option,
        StructuralFix::NumpySliceFillSearchsorted => array::numpy_slice_fill_searchsorted,
        StructuralFix::NumpyAxisReduceLoop => array::numpy_axis_reduce_loop,
        StructuralFix::NumpyIndexedSumLoop => array::numpy_indexed_sum_loop,
        StructuralFix::NumpyFileRoundtrip => array::numpy_file_roundtrip,
        StructuralFix::NumpyGrowthInLoop => array::numpy_growth_in_loop,
        StructuralFix::NumpyMaskPerLabel => array::numpy_mask_per_label,
        StructuralFix::NumpyRandomDrawLoop => array::numpy_random_draw_loop,
        StructuralFix::NumpyRngInLoop => array::numpy_rng_in_loop,
        StructuralFix::NumpyElementLoop => array::numpy_element_loop,
        StructuralFix::NumpyRecurrenceLoop => array::numpy_recurrence_loop,
        StructuralFix::PolarsCollectInLoop => array::polars_collect_in_loop,
        StructuralFix::PolarsConcatInLoop => array::polars_concat_in_loop,
        StructuralFix::PolarsGroupbyJoinOver => array::polars_groupby_join_over,
        StructuralFix::PolarsSequentialWithColumns => array::polars_sequential_with_columns,
        StructuralFix::PolarsSqlFrameGlobals => array::polars_sql_frame_globals,
        StructuralFix::PolarsRowIteration => array::polars_row_iteration,
        StructuralFix::ScipyLegacyInterpolate => array::scipy_legacy_interpolate,
        StructuralFix::ScipyLegacyOdeint => array::scipy_legacy_odeint,
        StructuralFix::ScipyLegacyOptimize => array::scipy_legacy_optimize,
        StructuralFix::ScipySolveInLoop => array::scipy_solve_in_loop,
        StructuralFix::ScipyStatsInColumnLoop => array::scipy_stats_in_column_loop,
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
        StructuralFix::ShapLinearMasker => ml::shap_linear_masker,
        StructuralFix::SkrubChooseLogLow => ml::skrub_choose_log_low,
        StructuralFix::TslearnPerTimeseries => ml::tslearn_per_timeseries,
        StructuralFix::MlforecastKnownInverse => ml::mlforecast_known_inverse,
        StructuralFix::DspyConfigureToContext => ml::dspy_configure_to_context,
        StructuralFix::EbmZeroInteractions => ml::ebm_zero_interactions,
        StructuralFix::MapieCollapsePredictInterval => ml::mapie_collapse_predict_interval,
        StructuralFix::PymooSeedMinimize => ml::pymoo_seed_minimize,
        StructuralFix::SklegoSplinePositive => ml::sklego_spline_positive,
        StructuralFix::SkrubEvenMinhashComponents => ml::skrub_even_minhash_components,
        StructuralFix::XgboostQuantileRef => ml::xgboost_quantile_ref,
        StructuralFix::XgboostFreshEarlyStopping => ml::xgboost_fresh_early_stopping,
        StructuralFix::SkfolioGridToOnline => ml::skfolio_grid_to_online,
        StructuralFix::SklegoDictMapperToFunc => ml::sklego_dict_mapper_to_func,
        StructuralFix::SklearnShipsEncoder => ml::sklearn_ships_encoder,
        StructuralFix::EncodeBeforeSplit => ml::encode_before_split,
        StructuralFix::WrapPrefitInPipeline => ml::wrap_prefit_in_pipeline,
        StructuralFix::CvxpyMutateConstraints => ml::cvxpy_mutate_constraints,
        StructuralFix::CvxpySolveAsStatus => ml::cvxpy_solve_as_status,
        StructuralFix::CvxpySqrtSquareToAbs => ml::cvxpy_sqrt_square_to_abs,
        StructuralFix::CvxpyCheckSolverStatus => ml::cvxpy_check_solver_status,
        StructuralFix::HamiltonCopyMutatedParam => ml::hamilton_copy_mutated_param,
        StructuralFix::LightgbmManualCvLoop => ml::lightgbm_manual_cv_loop,
        StructuralFix::MapieRefitPerConfidenceLevel => ml::mapie_refit_per_confidence,
        StructuralFix::MlforecastIntervalsCalibration => ml::mlforecast_intervals_calibration,
        StructuralFix::PymooDeclareConstraints => ml::pymoo_declare_constraints,
        StructuralFix::SkfolioFitOnHoldout => ml::skfolio_fit_on_holdout,
        StructuralFix::SkfolioMetadataRouting => ml::skfolio_metadata_routing,
        StructuralFix::SkfolioGuardFailedPortfolio => ml::skfolio_guard_failed_portfolio,
        StructuralFix::SklearnCalibrateBalanced => ml::sklearn_calibrate_balanced,
        StructuralFix::SklearnMergeCrossValScore => ml::sklearn_merge_cross_val_score,
        StructuralFix::SklearnManualCvLoop => ml::sklearn_manual_cv_loop,
        StructuralFix::SklearnManualImportanceLoop => ml::sklearn_manual_importance_loop,
        StructuralFix::SklearnPipelineFitParams => ml::sklearn_pipeline_fit_params,
        StructuralFix::SklearnRefitWarmStart => ml::sklearn_refit_warm_start,
        StructuralFix::SklearnTargetPipelineWeight => ml::sklearn_target_pipeline_weight,
        StructuralFix::SklearnScaledTargetWrap => ml::sklearn_scaled_target_wrap,
        StructuralFix::SklegoRegressionOutlierPos => ml::sklego_regression_outlier_pos,
        StructuralFix::SklegoSelectorToColumnTransformer => {
            ml::sklego_selector_to_column_transformer
        }
        StructuralFix::XgboostMoveFitKeywords => ml::xgboost_move_fit_keywords,
        StructuralFix::FeatureEngRollingShift => ml::feature_eng_rolling_shift,
        StructuralFix::TimeSeriesRandomSplit => ml::time_series_random_split,
        _ => return None,
    })
}
