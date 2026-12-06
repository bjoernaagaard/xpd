//! `xpd feature-engineering`: review ledger for cutoff-safe feature creation and fold lift.

mod fold_facts;
mod static_survey;

use std::path::Path;
use std::process::ExitCode;

use anyhow::Result;
use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ledger::{self, QuestionCatalog, Select, WorkflowId};
use crate::output::Format;

const CATALOG: &str = include_str!("../rules/xpd/feature-engineering.yml");

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Group {
    CutoffAndFolds,
    Computation,
    Pipeline,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, ValueEnum,
)]
#[serde(rename_all = "kebab-case")]
enum Kind {
    ColsLeftToDtype,
    EncodeBeforeSplit,
    EncoderNoiseWithoutSeed,
    HashingDefaultComponents,
    InvalidHandleOption,
    NamedColsAfterArrayStep,
    NanIntoPipeline,
    OrdinalMappingPairs,
    OrdinalMappingUnknown,
    SupervisedEncoderWithoutTarget,
    TransformWithTestTarget,
    WrapperFitReturnsNone,
    ZeroRegularization,
    NodeMutatesInput,
    PredictDisabledShapeCheck,
    AucFromLabels,
    CrossValOnFittedData,
    FitBeforeSplit,
    FitOnTest,
    GroupsIgnored,
    LeaveOneOutScore,
    MetadataRouting,
    MetricArgumentsSwapped,
    MissingGroups,
    MissingRandomState,
    PandasOutputSparse,
    PipelineFitParams,
    PrefitBeforeCrossValidation,
    ScaledTargetWithoutInverse,
    ScalerFitBeforeSplit,
    ScoreOnTrainingRows,
    StatefulFunctionTransformer,
    TransformedTargetPair,
    TransformedTargetPipelineWeight,
    TuneOnTest,
    UnknownScoringName,
    AddLagsPositive,
    ColumnCapperFraction,
    DatasetFrameAndXy,
    DecayOnShuffledRows,
    DecayWithoutSampleWeight,
    DictMapperNotInt,
    EstimatorTransformerProba,
    GroupedShrinkageArguments,
    IntervalEncoderIgnoredSpan,
    MonotonicSplineWithoutPositive,
    OutlierRemoverBeforeModel,
    OutlierThreshold,
    PcaOutlierAfterScaler,
    RegressionOutlierColumnName,
    ScorerCalledAsMetric,
    SelectorWithoutFeatureNames,
    UnseededRandomEstimator,
    NativePredictAfterEarlyStopping,
    QuantileEvalWithoutTrainRef,
    ReusedEarlyStoppingCallback,
    FrameColumnWrite,
    IndptrMissingZero,
    LocalRobustInvalidScale,
    BoxcoxGuerreroWithoutSeasonLength,
    GlobalTargetWithoutInverse,
    TargetRobustInvalidScale,
    WeightColOnPipeline,
    FutureExogZeroHorizon,
    MaseWithoutTrainDf,
    ChooseLogNonpositiveLow,
    JoinerConflictingKeys,
    MinhashMurmurWithMinmax,
    MinhashOddComponentsMinmax,
    StringEncoderHashingVocabulary,
    UnfittedKeepSubsampling,
    ArbitraryOutlierCapperEmpty,
    DecisionTreeEncoderUnseenNoFill,
    ForecastingNonpositivePeriods,
    QuantilesCappingInvalidFold,
    SmartCorrMissingValuesRaise,
    SmartCorrModelPerformanceNoEstimator,
    FippyImportanceOnTrainingRows,
    FippyScalarLossFunction,
    FippyConditionalWithoutSampler,
    FippyLocoMissingSetYTrain,
    OptbinningBinningBeforeSplit,
    OptbinningInvalidMonotonicTrend,
    OptbinningUserSplitsFixedWithoutUserSplits,
    OptbinningInvalidBinSize,
    OptbinningContinuousBinningWoeMetric,
    InterpretEbmMonotonizeWithInteractions,
    InterpretEbmInvalidMonotonizeArgs,
    InterpretEbmUnseededRandomState,
    TslearnDtwConflictingConstraints,
    TslearnDtwMismatchedConstraint,
    TslearnSoftDtwNegativeGamma,
    TslearnKmeansUnseededRandomState,
    TslearnKmeansMetricParamsMismatch,
    TslearnDbscanUnnormalizedSoftdtw,
    TslearnScalerInversePerTimeseries,
    TslearnImputerConstantMissingValue,
    RollingIncludesCurrent,
    RollingCrossesGroups,
    TargetEncoderBeforeOuterCv,
    DuplicateFeatureComputation,
}

impl Kind {
    fn source_rule(self) -> &'static str {
        self.core_source_rule()
            .unwrap_or_else(|| self.extended_source_rule())
    }

    fn core_source_rule(self) -> Option<&'static str> {
        Some(match self {
            Self::ColsLeftToDtype => "category_encoders/cols-left-to-dtype",
            Self::EncodeBeforeSplit => "category_encoders/encode-before-split",
            Self::EncoderNoiseWithoutSeed => "category_encoders/encoder-noise-without-seed",
            Self::HashingDefaultComponents => "category_encoders/hashing-default-components",
            Self::InvalidHandleOption => "category_encoders/invalid-handle-option",
            Self::NamedColsAfterArrayStep => "category_encoders/named-cols-after-array-step",
            Self::NanIntoPipeline => "category_encoders/nan-into-pipeline",
            Self::OrdinalMappingPairs => "category_encoders/ordinal-mapping-pairs",
            Self::OrdinalMappingUnknown => "category_encoders/ordinal-mapping-unknown",
            Self::SupervisedEncoderWithoutTarget => {
                "category_encoders/supervised-encoder-without-target"
            }
            Self::TransformWithTestTarget => "category_encoders/transform-with-test-target",
            Self::WrapperFitReturnsNone => "category_encoders/wrapper-fit-returns-none",
            Self::ZeroRegularization => "category_encoders/zero-regularization",
            Self::NodeMutatesInput => "hamilton/node-mutates-input",
            Self::PredictDisabledShapeCheck => "lightgbm/predict-disabled-shape-check",
            Self::AucFromLabels => "sklearn/auc-from-labels",
            Self::CrossValOnFittedData => "sklearn/cross-val-on-fitted-data",
            Self::FitBeforeSplit => "sklearn/fit-before-split",
            Self::FitOnTest => "sklearn/fit-on-test",
            Self::GroupsIgnored => "sklearn/groups-ignored",
            Self::LeaveOneOutScore => "sklearn/leave-one-out-score",
            Self::MetadataRouting => "sklearn/metadata-routing",
            Self::MetricArgumentsSwapped => "sklearn/metric-arguments-swapped",
            Self::MissingGroups => "sklearn/missing-groups",
            Self::MissingRandomState => "sklearn/missing-random-state",
            Self::PandasOutputSparse => "sklearn/pandas-output-sparse",
            Self::PipelineFitParams => "sklearn/pipeline-fit-params",
            Self::PrefitBeforeCrossValidation => "sklearn/prefit-before-cross-validation",
            Self::ScaledTargetWithoutInverse => "sklearn/scaled-target-without-inverse",
            Self::ScalerFitBeforeSplit => "sklearn/scaler-fit-before-split",
            Self::ScoreOnTrainingRows => "sklearn/score-on-training-rows",
            Self::StatefulFunctionTransformer => "sklearn/stateful-function-transformer",
            Self::TransformedTargetPair => "sklearn/transformed-target-pair",
            Self::TransformedTargetPipelineWeight => "sklearn/transformed-target-pipeline-weight",
            Self::TuneOnTest => "sklearn/tune-on-test",
            Self::UnknownScoringName => "sklearn/unknown-scoring-name",
            Self::AddLagsPositive => "sklego/add-lags-positive",
            Self::ColumnCapperFraction => "sklego/column-capper-fraction",
            Self::DatasetFrameAndXy => "sklego/dataset-frame-and-xy",
            Self::DecayOnShuffledRows => "sklego/decay-on-shuffled-rows",
            Self::DecayWithoutSampleWeight => "sklego/decay-without-sample-weight",
            Self::DictMapperNotInt => "sklego/dict-mapper-not-int",
            Self::EstimatorTransformerProba => "sklego/estimator-transformer-proba",
            Self::GroupedShrinkageArguments => "sklego/grouped-shrinkage-arguments",
            Self::IntervalEncoderIgnoredSpan => "sklego/interval-encoder-ignored-span",
            Self::MonotonicSplineWithoutPositive => "sklego/monotonic-spline-without-positive",
            Self::OutlierRemoverBeforeModel => "sklego/outlier-remover-before-model",
            Self::OutlierThreshold => "sklego/outlier-threshold",
            Self::PcaOutlierAfterScaler => "sklego/pca-outlier-after-scaler",
            Self::RegressionOutlierColumnName => "sklego/regression-outlier-column-name",
            Self::ScorerCalledAsMetric => "sklego/scorer-called-as-metric",
            Self::SelectorWithoutFeatureNames => "sklego/selector-without-feature-names",
            Self::UnseededRandomEstimator => "sklego/unseeded-random-estimator",
            Self::NativePredictAfterEarlyStopping => "xgboost/native-predict-after-early-stopping",
            Self::QuantileEvalWithoutTrainRef => "xgboost/quantile-eval-without-train-ref",
            Self::ReusedEarlyStoppingCallback => "xgboost/reused-early-stopping-callback",
            Self::FrameColumnWrite => "pandas/frame-column-write",
            _ => return None,
        })
    }

    fn extended_source_rule(self) -> &'static str {
        match self {
            Self::IndptrMissingZero => "coreforecast/indptr-missing-zero",
            Self::LocalRobustInvalidScale => "coreforecast/local-robust-invalid-scale",
            Self::BoxcoxGuerreroWithoutSeasonLength => {
                "coreforecast/boxcox-guerrero-without-season-length"
            }
            Self::GlobalTargetWithoutInverse => "mlforecast/global-target-without-inverse",
            Self::TargetRobustInvalidScale => "mlforecast/target-robust-invalid-scale",
            Self::WeightColOnPipeline => "mlforecast/weight-col-on-pipeline",
            Self::FutureExogZeroHorizon => "utilsforecast/future-exog-zero-horizon",
            Self::MaseWithoutTrainDf => "utilsforecast/mase-without-train-df",
            Self::ChooseLogNonpositiveLow => "skrub/choose-log-nonpositive-low",
            Self::JoinerConflictingKeys => "skrub/joiner-conflicting-keys",
            Self::MinhashMurmurWithMinmax => "skrub/minhash-murmur-with-minmax",
            Self::MinhashOddComponentsMinmax => "skrub/minhash-odd-components-minmax",
            Self::StringEncoderHashingVocabulary => "skrub/string-encoder-hashing-vocabulary",
            Self::UnfittedKeepSubsampling => "skrub/unfitted-keep-subsampling",
            Self::ArbitraryOutlierCapperEmpty => "feature_engine/arbitrary-outlier-capper-empty",
            Self::DecisionTreeEncoderUnseenNoFill => {
                "feature_engine/decision-tree-encoder-unseen-no-fill"
            }
            Self::ForecastingNonpositivePeriods => "feature_engine/forecasting-nonpositive-periods",
            Self::QuantilesCappingInvalidFold => "feature_engine/quantiles-capping-invalid-fold",
            Self::SmartCorrMissingValuesRaise => "feature_engine/smart-corr-missing-values-raise",
            Self::SmartCorrModelPerformanceNoEstimator => {
                "feature_engine/smart-corr-model-performance-no-estimator"
            }
            Self::FippyImportanceOnTrainingRows => "fippy/importance-on-training-rows",
            Self::FippyScalarLossFunction => "fippy/scalar-loss-function",
            Self::FippyConditionalWithoutSampler => "fippy/conditional-without-sampler",
            Self::FippyLocoMissingSetYTrain => "fippy/loco-missing-set-y-train",
            Self::OptbinningBinningBeforeSplit => "optbinning/binning-before-split",
            Self::OptbinningInvalidMonotonicTrend => "optbinning/invalid-monotonic-trend",
            Self::OptbinningUserSplitsFixedWithoutUserSplits => {
                "optbinning/user-splits-fixed-without-user-splits"
            }
            Self::OptbinningInvalidBinSize => "optbinning/invalid-bin-size",
            Self::OptbinningContinuousBinningWoeMetric => {
                "optbinning/continuous-binning-woe-metric"
            }
            Self::InterpretEbmMonotonizeWithInteractions => {
                "interpret/ebm-monotonize-with-interactions"
            }
            Self::InterpretEbmInvalidMonotonizeArgs => "interpret/ebm-invalid-monotonize-args",
            Self::InterpretEbmUnseededRandomState => "interpret/ebm-unseeded-random-state",
            Self::TslearnDtwConflictingConstraints => "tslearn/dtw-conflicting-constraints",
            Self::TslearnDtwMismatchedConstraint => "tslearn/dtw-mismatched-constraint",
            Self::TslearnSoftDtwNegativeGamma => "tslearn/soft-dtw-negative-gamma",
            Self::TslearnKmeansUnseededRandomState => "tslearn/kmeans-unseeded-random-state",
            Self::TslearnKmeansMetricParamsMismatch => "tslearn/kmeans-metric-params-mismatch",
            Self::TslearnDbscanUnnormalizedSoftdtw => "tslearn/dbscan-unnormalized-softdtw",
            Self::TslearnScalerInversePerTimeseries => "tslearn/scaler-inverse-per-timeseries",
            Self::TslearnImputerConstantMissingValue => "tslearn/imputer-constant-missing-value",
            Self::RollingIncludesCurrent => "feature-engineering/rolling-includes-current",
            Self::RollingCrossesGroups => "feature-engineering/rolling-crosses-groups",
            Self::TargetEncoderBeforeOuterCv => {
                "feature-engineering/target-encoder-before-outer-cv"
            }
            Self::DuplicateFeatureComputation => {
                "feature-engineering/duplicate-feature-computation"
            }
            _ => unreachable!(
                "every Kind variant is handled in core_source_rule or extended_source_rule"
            ),
        }
    }
    fn pipeline_group(self) -> Option<Group> {
        match self {
            Self::ColsLeftToDtype
            | Self::EncoderNoiseWithoutSeed
            | Self::HashingDefaultComponents
            | Self::InvalidHandleOption
            | Self::NamedColsAfterArrayStep
            | Self::NanIntoPipeline
            | Self::OrdinalMappingPairs
            | Self::OrdinalMappingUnknown
            | Self::WrapperFitReturnsNone
            | Self::ZeroRegularization
            | Self::PredictDisabledShapeCheck
            | Self::LeaveOneOutScore
            | Self::MetadataRouting
            | Self::MetricArgumentsSwapped
            | Self::PipelineFitParams
            | Self::TransformedTargetPipelineWeight
            | Self::DecayWithoutSampleWeight
            | Self::EstimatorTransformerProba
            | Self::GroupedShrinkageArguments
            | Self::MonotonicSplineWithoutPositive
            | Self::ScorerCalledAsMetric
            | Self::UnseededRandomEstimator
            | Self::MaseWithoutTrainDf
            | Self::WeightColOnPipeline
            | Self::ChooseLogNonpositiveLow
            | Self::UnfittedKeepSubsampling
            | Self::DecisionTreeEncoderUnseenNoFill
            | Self::SmartCorrMissingValuesRaise
            | Self::SmartCorrModelPerformanceNoEstimator
            | Self::FippyScalarLossFunction
            | Self::FippyConditionalWithoutSampler
            | Self::FippyLocoMissingSetYTrain
            | Self::OptbinningInvalidMonotonicTrend
            | Self::OptbinningUserSplitsFixedWithoutUserSplits
            | Self::InterpretEbmMonotonizeWithInteractions
            | Self::InterpretEbmInvalidMonotonizeArgs
            | Self::InterpretEbmUnseededRandomState
            | Self::TslearnDtwConflictingConstraints
            | Self::TslearnDtwMismatchedConstraint
            | Self::TslearnSoftDtwNegativeGamma
            | Self::TslearnKmeansUnseededRandomState
            | Self::TslearnKmeansMetricParamsMismatch
            | Self::TslearnDbscanUnnormalizedSoftdtw => Some(Group::Pipeline),
            _ => None,
        }
    }

    fn non_pipeline_group(self) -> Group {
        match self {
            Self::EncodeBeforeSplit
            | Self::SupervisedEncoderWithoutTarget
            | Self::TransformWithTestTarget
            | Self::CrossValOnFittedData
            | Self::FitBeforeSplit
            | Self::FitOnTest
            | Self::GroupsIgnored
            | Self::MissingGroups
            | Self::ScaledTargetWithoutInverse
            | Self::ScalerFitBeforeSplit
            | Self::ScoreOnTrainingRows
            | Self::FippyImportanceOnTrainingRows
            | Self::OptbinningBinningBeforeSplit
            | Self::TransformedTargetPair
            | Self::TuneOnTest
            | Self::NativePredictAfterEarlyStopping
            | Self::QuantileEvalWithoutTrainRef
            | Self::ReusedEarlyStoppingCallback
            | Self::ForecastingNonpositivePeriods
            | Self::RollingIncludesCurrent
            | Self::RollingCrossesGroups
            | Self::TargetEncoderBeforeOuterCv => Group::CutoffAndFolds,
            Self::NodeMutatesInput
            | Self::AucFromLabels
            | Self::MissingRandomState
            | Self::PandasOutputSparse
            | Self::PrefitBeforeCrossValidation
            | Self::StatefulFunctionTransformer
            | Self::UnknownScoringName
            | Self::AddLagsPositive
            | Self::ColumnCapperFraction
            | Self::DatasetFrameAndXy
            | Self::DecayOnShuffledRows
            | Self::DictMapperNotInt
            | Self::OutlierRemoverBeforeModel
            | Self::OutlierThreshold
            | Self::PcaOutlierAfterScaler
            | Self::RegressionOutlierColumnName
            | Self::SelectorWithoutFeatureNames
            | Self::FrameColumnWrite
            | Self::IndptrMissingZero
            | Self::LocalRobustInvalidScale
            | Self::BoxcoxGuerreroWithoutSeasonLength
            | Self::GlobalTargetWithoutInverse
            | Self::TargetRobustInvalidScale
            | Self::IntervalEncoderIgnoredSpan
            | Self::FutureExogZeroHorizon
            | Self::JoinerConflictingKeys
            | Self::MinhashMurmurWithMinmax
            | Self::MinhashOddComponentsMinmax
            | Self::StringEncoderHashingVocabulary
            | Self::ArbitraryOutlierCapperEmpty
            | Self::QuantilesCappingInvalidFold
            | Self::OptbinningInvalidBinSize
            | Self::OptbinningContinuousBinningWoeMetric
            | Self::TslearnScalerInversePerTimeseries
            | Self::TslearnImputerConstantMissingValue
            | Self::DuplicateFeatureComputation => Group::Computation,
            _ => unreachable!(
                "every Kind variant is handled in pipeline_group or non_pipeline_group"
            ),
        }
    }
}

impl ledger::LedgerKind for Kind {
    type Group = Group;
    const GROUPS: &[Group] = &[Group::CutoffAndFolds, Group::Computation, Group::Pipeline];
    const WORKFLOW: WorkflowId = WorkflowId::FeatureEngineering;
    const GOALS: &[ledger::Goal] = &[ledger::Goal::Design];

    fn source_rule(self) -> Option<&'static str> {
        Some(self.source_rule())
    }

    fn group(self) -> Group {
        self.pipeline_group()
            .unwrap_or_else(|| self.non_pipeline_group())
    }

    fn heading(group: Group) -> &'static str {
        match group {
            Group::CutoffAndFolds => "Cutoff and fold integrity",
            Group::Computation => "Feature computation",
            Group::Pipeline => "Pipeline evidence",
        }
    }
}

#[derive(Debug, clap::Args)]
pub(crate) struct FeatureEngineeringArgs {
    #[command(flatten)]
    select: Select<Kind>,
    /// A Python adapter file or shell command that emits development-fold evidence.
    #[arg(long, value_name = "ADAPTER")]
    adapter: Option<String>,
    /// Print the facts and questions catalog without scanning files.
    #[arg(long)]
    questions: bool,
}

/// Runs a static feature-engineering survey without runtime adapters for `xpd audit`.
pub(crate) fn audit_survey(
    paths: &[std::path::PathBuf],
    tree: ledger::Tree<'_>,
    top: Option<&Path>,
    commit: &str,
) -> Result<ledger::AuditSurvey> {
    Ok(ledger::AuditSurvey::from_output(static_survey::survey(
        paths,
        tree,
        top,
        commit,
        None,
        ledger::AdapterPolicy::BestEffort,
    )?))
}

/// Runs a static feature-engineering survey on an already-loaded `xpd audit` snapshot.
pub(crate) fn audit_survey_on_snapshot(
    paths: &[std::path::PathBuf],
    tree: ledger::Tree<'_>,
    snapshot: &ledger::survey_snapshot::SurveySnapshot,
    parsed_roots: Option<&ledger::survey_engine::SharedParsedRoots>,
) -> Result<ledger::AuditSurvey> {
    Ok(ledger::AuditSurvey::from_output(
        static_survey::survey_on_snapshot(
            paths,
            tree,
            snapshot,
            parsed_roots,
            None,
            ledger::AdapterPolicy::BestEffort,
        )?,
    ))
}

impl FeatureEngineeringArgs {
    pub(crate) fn run(self, default: Format) -> Result<ExitCode> {
        if self.questions {
            return QuestionCatalog::load(CATALOG)?.print_for_workflow(
                WorkflowId::FeatureEngineering,
                self.select.format_override().unwrap_or(default),
            );
        }
        self.select.print_with(
            default,
            self.adapter.as_deref(),
            static_survey::survey,
            |ledger| {
                let runtime = fold_facts::facts_text(&ledger.read.facts);
                let manifest = if ledger.read.has_manifest() {
                    ""
                } else {
                    "No feature-engineering.json at the Git root, so only the pack and encoder rules ran. \
                     Commit one with the target, prediction cutoff, baseline and candidates to add \
                     the rolling and duplicate checks and the questions for each feature. \
                     https://xpd-docs.aagaardbs.workers.dev/commands/feature-engineering/\n"
                };
                format!(
                    "xpd feature-engineering: {}, {} checklist items\n{manifest}{runtime}",
                    ledger.count(),
                    ledger.checklist.len()
                )
            },
        )
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
struct Manifest {
    target: String,
    prediction_cutoff: String,
    development: Value,
    baseline: Vec<String>,
    features: Vec<Feature>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pipeline: Option<PipelineSpec>,
    #[serde(flatten)]
    inputs: std::collections::BTreeMap<String, Value>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
struct PipelineSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    owner: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    group_cols: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
struct Feature {
    id: String,
    name: String,
    kind: FeatureKind,
    owner: String,
    #[serde(alias = "output")]
    column: Option<String>,
    #[serde(alias = "graph_node")]
    node: Option<String>,
    rolling: Option<Rolling>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
enum FeatureKind {
    Feature,
    Hypothesis,
}

impl FeatureKind {
    fn name(self) -> &'static str {
        match self {
            Self::Feature => "feature",
            Self::Hypothesis => "hypothesis",
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
struct Rolling {
    source: String,
    #[serde(default)]
    group_keys: Vec<String>,
    #[serde(default)]
    prior_only: bool,
}

fn repo_relative(path: &Path) -> bool {
    !path.as_os_str().is_empty()
        && path
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(_)))
}
