//! Canonical 15-role workflow taxonomy shared between `build.rs` and runtime discovery.

use std::fmt;

/// Functional workflow role of a library symbol in data-science and ML pipelines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum WorkflowRole {
    Splitters,
    HyperparameterSearch,
    Scalers,
    FeatureEngineering,
    MetaEstimators,
    LinearModels,
    Regression,
    Classification,
    Cleaning,
    FeatureSelection,
    Unsupervised,
    Calibration,
    Explanation,
    Forecasting,
    Evaluation,
}

impl WorkflowRole {
    pub(crate) const ALL: &[Self] = &[
        Self::Splitters,
        Self::HyperparameterSearch,
        Self::Scalers,
        Self::FeatureEngineering,
        Self::MetaEstimators,
        Self::LinearModels,
        Self::Regression,
        Self::Classification,
        Self::Cleaning,
        Self::FeatureSelection,
        Self::Unsupervised,
        Self::Calibration,
        Self::Explanation,
        Self::Forecasting,
        Self::Evaluation,
    ];

    /// Snake-case identifier used in `indexes/coverage/workflow-roles.json` and JSON output.
    pub(crate) const fn as_slug(self) -> &'static str {
        match self {
            Self::Splitters => "splitters",
            Self::HyperparameterSearch => "hyperparameter_search",
            Self::Scalers => "scalers",
            Self::FeatureEngineering => "feature_engineering",
            Self::MetaEstimators => "meta_estimators",
            Self::LinearModels => "linear_models",
            Self::Regression => "regression",
            Self::Classification => "classification",
            Self::Cleaning => "cleaning",
            Self::FeatureSelection => "feature_selection",
            Self::Unsupervised => "unsupervised",
            Self::Calibration => "calibration",
            Self::Explanation => "explanation",
            Self::Forecasting => "forecasting",
            Self::Evaluation => "evaluation",
        }
    }

    /// Kebab-case identifier accepted by CLI flags such as `xpd find --role`.
    pub(crate) const fn cli_name(self) -> &'static str {
        match self {
            Self::Splitters => "splitters",
            Self::HyperparameterSearch => "hyperparameter-search",
            Self::Scalers => "scalers",
            Self::FeatureEngineering => "feature-engineering",
            Self::MetaEstimators => "meta-estimators",
            Self::LinearModels => "linear-models",
            Self::Regression => "regression",
            Self::Classification => "classification",
            Self::Cleaning => "cleaning",
            Self::FeatureSelection => "feature-selection",
            Self::Unsupervised => "unsupervised",
            Self::Calibration => "calibration",
            Self::Explanation => "explanation",
            Self::Forecasting => "forecasting",
            Self::Evaluation => "evaluation",
        }
    }

    /// Parse either the JSON snake-case slug or the CLI kebab-case name.
    pub(crate) fn parse(text: &str) -> Option<Self> {
        match text {
            "splitters" => Some(Self::Splitters),
            "hyperparameter_search" | "hyperparameter-search" => Some(Self::HyperparameterSearch),
            "scalers" => Some(Self::Scalers),
            "feature_engineering" | "feature-engineering" => Some(Self::FeatureEngineering),
            "meta_estimators" | "meta-estimators" => Some(Self::MetaEstimators),
            "linear_models" | "linear-models" => Some(Self::LinearModels),
            "regression" => Some(Self::Regression),
            "classification" => Some(Self::Classification),
            "cleaning" => Some(Self::Cleaning),
            "feature_selection" | "feature-selection" => Some(Self::FeatureSelection),
            "unsupervised" => Some(Self::Unsupervised),
            "calibration" => Some(Self::Calibration),
            "explanation" => Some(Self::Explanation),
            "forecasting" => Some(Self::Forecasting),
            "evaluation" => Some(Self::Evaluation),
            _ => None,
        }
    }

    /// Detect when a query explicitly asks for a specific workflow role by its role noun.
    pub(crate) fn from_query_token(token: &str) -> Option<Self> {
        match token {
            "splitter" => Some(Self::Splitters),
            "scaler" => Some(Self::Scalers),
            _ => None,
        }
    }
}

impl fmt::Display for WorkflowRole {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.cli_name())
    }
}
