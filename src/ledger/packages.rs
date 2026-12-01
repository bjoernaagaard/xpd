//! Installed versus missing recommended packages for recorded data-science workflows.

use std::fmt::Write as _;
use std::path::Path;

use serde::Serialize;

use super::workflow_registry::WorkflowId;
use crate::venv::Venv;

/// Standing guidance emitted alongside every workflow package inventory.
pub(crate) const MISSING_PACKAGE_POLICY: &str = "Distinguish installed packages from missing ones before choosing an implementation. If a missing recommended package fits the task, ask the user whether to install it (for example with `uv add <package>`) before falling back to hand-rolled manual code.";

/// One optional Python package a workflow's checklist or playbook recommends.
#[derive(Debug, Clone, Copy)]
pub(crate) struct RecommendedPackage {
    /// `PyPI` distribution name to install (for example `optuna-integration`).
    pub(crate) package: &'static str,
    /// Importable module name (for example `optuna_integration`).
    pub(crate) import: &'static str,
    /// Short role explaining when the workflow recommends this package.
    pub(crate) purpose: &'static str,
}

/// An installed recommended package with its resolved version.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct InstalledPackage {
    pub(crate) package: &'static str,
    pub(crate) import: &'static str,
    pub(crate) version: String,
    pub(crate) purpose: &'static str,
}

/// A recommended package that is absent from the project's virtual environment.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct MissingPackage {
    pub(crate) package: &'static str,
    pub(crate) import: &'static str,
    pub(crate) purpose: &'static str,
}

/// Installed versus missing recommended packages for one workflow run.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct WorkflowPackages {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) venv: Option<String>,
    pub(crate) installed: Vec<InstalledPackage>,
    pub(crate) missing: Vec<MissingPackage>,
    pub(crate) policy: &'static str,
}

const CHARTS_PACKAGES: &[RecommendedPackage] = &[
    RecommendedPackage {
        package: "plotly",
        import: "plotly",
        purpose: "interactive statistical charts with Warm Editorial styling",
    },
    RecommendedPackage {
        package: "matplotlib",
        import: "matplotlib",
        purpose: "static publication figures",
    },
    RecommendedPackage {
        package: "seaborn",
        import: "seaborn",
        purpose: "statistical graphics on matplotlib",
    },
];

const TABLES_PACKAGES: &[RecommendedPackage] = &[
    RecommendedPackage {
        package: "great-tables",
        import: "great_tables",
        purpose: "publication-grade summary tables",
    },
    RecommendedPackage {
        package: "plotly",
        import: "plotly",
        purpose: "interactive go.Table presentation tables",
    },
    RecommendedPackage {
        package: "dash-ag-grid",
        import: "dash_ag_grid",
        purpose: "structured Dash data grids",
    },
];

const VIEWS_PACKAGES: &[RecommendedPackage] = &[
    RecommendedPackage {
        package: "plotly",
        import: "plotly",
        purpose: "small multiples, subplots, choropleths, and Sankey or hierarchy displays",
    },
    RecommendedPackage {
        package: "dash",
        import: "dash",
        purpose: "interactive multi-view web dashboards",
    },
    RecommendedPackage {
        package: "matplotlib",
        import: "matplotlib",
        purpose: "multi-panel publication figure layouts",
    },
    RecommendedPackage {
        package: "seaborn",
        import: "seaborn",
        purpose: "FacetGrid, relplot, catplot, and pairplot small multiples",
    },
];

const DATA_PREP_PACKAGES: &[RecommendedPackage] = &[
    RecommendedPackage {
        package: "pandas",
        import: "pandas",
        purpose: "tabular data preparation and time-index operations",
    },
    RecommendedPackage {
        package: "polars",
        import: "polars",
        purpose: "fast lazy DataFrame transformations",
    },
    RecommendedPackage {
        package: "pyarrow",
        import: "pyarrow",
        purpose: "fast Parquet I/O and Arrow-backed strings",
    },
    RecommendedPackage {
        package: "bottleneck",
        import: "bottleneck",
        purpose: "accelerated pandas nanops reductions",
    },
    RecommendedPackage {
        package: "scikit-learn",
        import: "sklearn",
        purpose: "Pipeline, ColumnTransformer, imputers, and scalers",
    },
    RecommendedPackage {
        package: "skrub",
        import: "skrub",
        purpose: "Cleaner, TableReport, TableVectorizer, SquashingScaler, and fuzzy joins",
    },
    RecommendedPackage {
        package: "feature-engine",
        import: "feature_engine",
        purpose: "Winsorizer, imputers, RareLabelEncoder, and schema alignment",
    },
    RecommendedPackage {
        package: "scipy",
        import: "scipy",
        purpose: "distribution skewness, kurtosis, and statistical tests",
    },
];

const FEATURE_ENGINEERING_PACKAGES: &[RecommendedPackage] = &[
    RecommendedPackage {
        package: "scikit-learn",
        import: "sklearn",
        purpose: "Pipeline, SplineTransformer, TargetEncoder, TransformedTargetRegressor",
    },
    RecommendedPackage {
        package: "skrub",
        import: "skrub",
        purpose: "TableVectorizer, GapEncoder, MinHashEncoder, DatetimeEncoder, SquashingScaler",
    },
    RecommendedPackage {
        package: "feature-engine",
        import: "feature_engine",
        purpose: "cyclical, relative, lag/window forecasting, encoding, and selection transformers",
    },
    RecommendedPackage {
        package: "scikit-lego",
        import: "sklego",
        purpose: "MonotonicSplineTransformer, IntervalEncoder, GroupedTransformer, DecayEstimator",
    },
    RecommendedPackage {
        package: "optbinning",
        import: "optbinning",
        purpose: "OptimalBinning, ContinuousOptimalBinning, and BinningProcess for constrained monotonic binning and WoE/mean linearization",
    },
    RecommendedPackage {
        package: "interpret",
        import: "interpret",
        purpose: "EBMPreprocessor and glassbox EBM shape curves and interaction screening",
    },
    RecommendedPackage {
        package: "category-encoders",
        import: "category_encoders",
        purpose: "CatBoostEncoder, GLMMEncoder, QuantileEncoder, and NestedCVWrapper",
    },
    RecommendedPackage {
        package: "utilsforecast",
        import: "utilsforecast",
        purpose: "Fourier, time features, and future_exog_to_historic panel transforms",
    },
    RecommendedPackage {
        package: "coreforecast",
        import: "coreforecast",
        purpose: "panel lag transforms and LocalBoxCoxScaler / LocalRobustScaler",
    },
    RecommendedPackage {
        package: "mlforecast",
        import: "mlforecast",
        purpose: "panel lag_transforms, target_transforms, and weight_col routing",
    },
    RecommendedPackage {
        package: "formulaic",
        import: "formulaic",
        purpose: "formula-based interaction and basis matrices",
    },
    RecommendedPackage {
        package: "fippy",
        import: "fippy",
        purpose: "held-out feature and feature-group predictive importance (LOCO, CFI, SAGE)",
    },
    RecommendedPackage {
        package: "effector",
        import: "effector",
        purpose: "ALE/RHALE feature-response curves and heterogeneous operating-regime discovery",
    },
    RecommendedPackage {
        package: "tslearn",
        import: "tslearn",
        purpose: "time-series resampling, curve scaling, synchronization, SAX/PAA representations, and DTW analog retrieval",
    },
];

const MATH_OPT_PACKAGES: &[RecommendedPackage] = &[
    RecommendedPackage {
        package: "cvxpy",
        import: "cvxpy",
        purpose: "disciplined convex programming formulations and solver diagnostics",
    },
    RecommendedPackage {
        package: "pymoo",
        import: "pymoo",
        purpose: "multi-objective optimization and Pareto hypervolume tracking",
    },
    RecommendedPackage {
        package: "skfolio",
        import: "skfolio",
        purpose: "portfolio optimization, purged cross-validation, and online search",
    },
    RecommendedPackage {
        package: "scipy",
        import: "scipy",
        purpose: "numerical optimization and linear algebra conditioning",
    },
    RecommendedPackage {
        package: "pymc",
        import: "pymc",
        purpose: "Bayesian posterior predictive scenario generation (pymc[nutpie]) for stochastic programming, CVaR, and chance-constrained optimization",
    },
];

const MODELING_PACKAGES: &[RecommendedPackage] = &[
    RecommendedPackage {
        package: "scikit-learn",
        import: "sklearn",
        purpose: "cross-validation splitters, grid and randomized search, successive halving, calibration, and threshold tuning",
    },
    RecommendedPackage {
        package: "glum",
        import: "glum",
        purpose: "regularized GLMs (Tweedie/Poisson/Gamma) with offsets and monotonic constraints",
    },
    RecommendedPackage {
        package: "interpret",
        import: "interpret",
        purpose: "ExplainableBoostingClassifier/Regressor, APLR*, and glassbox/blackbox explainers with monotonic constraints",
    },
    RecommendedPackage {
        package: "optbinning",
        import: "optbinning",
        purpose: "monotonic BinningProcess, Scorecard, ScorecardMonitoring, and Counterfactual recourse",
    },
    RecommendedPackage {
        package: "scikit-lego",
        import: "sklego",
        purpose: "GroupedRegressor, HierarchicalRegressor, TimeGapSplit, and asymmetric linear losses",
    },
    RecommendedPackage {
        package: "quantile-forest",
        import: "quantile_forest",
        purpose: "RandomForestQuantileRegressor and ExtraTreesQuantileRegressor",
    },
    RecommendedPackage {
        package: "skrub",
        import: "skrub",
        purpose: "tabular_pipeline baselines and DataOp grid, randomized, and Optuna search",
    },
    RecommendedPackage {
        package: "skore",
        import: "skore",
        purpose: "EstimatorReport, CrossValidationReport, and ComparisonReport",
    },
    RecommendedPackage {
        package: "model-diagnostics",
        import: "model_diagnostics",
        purpose: "score decomposition (miscalibration/discrimination/uncertainty), Murphy diagrams, auto-calibration reliability diagrams, and conditional bias plots",
    },
    RecommendedPackage {
        package: "optuna",
        import: "optuna",
        purpose: "seeded Bayesian hyperparameter search and trial pruning",
    },
    RecommendedPackage {
        package: "optuna-integration",
        import: "optuna_integration",
        purpose: "OptunaSearchCV, LightGBM tuners, and LightGBM, XGBoost, and CatBoost pruning callbacks",
    },
    RecommendedPackage {
        package: "mapie",
        import: "mapie",
        purpose: "conformal prediction intervals, prediction sets, CQR, ACI, and VennAbersCalibrator",
    },
    RecommendedPackage {
        package: "venn-abers",
        import: "venn_abers",
        purpose: "standalone Venn-Abers probability calibration",
    },
    RecommendedPackage {
        package: "pymc",
        import: "pymc",
        purpose: "Bayesian hierarchical models, Gaussian processes (HSGP), MCMC/NUTS (pymc[nutpie]), and posterior predictive uncertainty via ArviZ DataTree",
    },
    RecommendedPackage {
        package: "skfolio",
        import: "skfolio",
        purpose: "WalkForward, CombinatorialPurgedCV, MultipleRandomizedCV, and online search",
    },
    RecommendedPackage {
        package: "lightgbm",
        import: "lightgbm",
        purpose: "gradient boosted trees with custom objectives and CV",
    },
    RecommendedPackage {
        package: "xgboost",
        import: "xgboost",
        purpose: "gradient boosted trees with quantile/custom objectives and CV",
    },
    RecommendedPackage {
        package: "mlforecast",
        import: "mlforecast",
        purpose: "panel forecasting models and AutoMLForecast",
    },
    RecommendedPackage {
        package: "statsforecast",
        import: "statsforecast",
        purpose: "statistical Auto* forecasting baselines and conformal intervals",
    },
    RecommendedPackage {
        package: "hierarchicalforecast",
        import: "hierarchicalforecast",
        purpose: "hierarchical forecast reconciliation",
    },
    RecommendedPackage {
        package: "linearmodels",
        import: "linearmodels",
        purpose: "panel fixed and random effects models",
    },
    RecommendedPackage {
        package: "statsmodels",
        import: "statsmodels",
        purpose: "statistical GLMs, mixed-effects, and inference",
    },
    RecommendedPackage {
        package: "utilsforecast",
        import: "utilsforecast",
        purpose: "forecasting metrics (MASE, RMSSE, linex, Winkler, CRPS)",
    },
    RecommendedPackage {
        package: "shap",
        import: "shap",
        purpose: "TreeSHAP signed per-prediction waterfall and beeswarm explanations",
    },
    RecommendedPackage {
        package: "fippy",
        import: "fippy",
        purpose: "held-out predictive feature and group importance via LOCO, CFI, and SAGE",
    },
    RecommendedPackage {
        package: "effector",
        import: "effector",
        purpose: "ALE/RHALE/PDP feature-response curves and find_regions() regime discovery",
    },
    RecommendedPackage {
        package: "tslearn",
        import: "tslearn",
        purpose: "DTW/Soft-DTW k-nearest neighbors time-series regression/classification, TimeSeriesSVC/SVR, and curve clustering",
    },
];

const TIME_SERIES_PACKAGES: &[RecommendedPackage] = &[
    RecommendedPackage {
        package: "statsmodels",
        import: "statsmodels",
        purpose: "ADF/KPSS stationarity tests, ARCH tests, MSTL, and SARIMAX",
    },
    RecommendedPackage {
        package: "arch",
        import: "arch",
        purpose: "GARCH volatility and variance modeling",
    },
    RecommendedPackage {
        package: "statsforecast",
        import: "statsforecast",
        purpose: "intermittent demand (Croston/TSB/ADIDA) and statistical forecasting",
    },
    RecommendedPackage {
        package: "mlforecast",
        import: "mlforecast",
        purpose: "global panel ML forecasting with lags and cross-validation",
    },
    RecommendedPackage {
        package: "hierarchicalforecast",
        import: "hierarchicalforecast",
        purpose: "coherence-checked hierarchical reconciliation",
    },
    RecommendedPackage {
        package: "utilsforecast",
        import: "utilsforecast",
        purpose: "MASE, RMSSE, and pinball evaluation",
    },
    RecommendedPackage {
        package: "scikit-learn",
        import: "sklearn",
        purpose: "profile clustering and time-ordered splitters",
    },
    RecommendedPackage {
        package: "tslearn",
        import: "tslearn",
        purpose: "DTW/Soft-DTW curve alignment, analog-day neighbor retrieval, time-series clustering, and resampling",
    },
    RecommendedPackage {
        package: "pymc",
        import: "pymc",
        purpose: "Bayesian state-space, random-walk, AR/GARCH11, HSGP, changepoint, and hierarchically pooled probabilistic time-series models (pymc[nutpie])",
    },
];

const DSPY_PACKAGES: &[RecommendedPackage] = &[
    RecommendedPackage {
        package: "dspy",
        import: "dspy",
        purpose: "DSPy 3.5 modules, typed signatures, adapters, Parallel, Evaluate, and GEPA/MIPROv2 optimizers",
    },
    RecommendedPackage {
        package: "pydantic",
        import: "pydantic",
        purpose: "typed BaseModel output schemas for dspy.Signature and JSONAdapter",
    },
    RecommendedPackage {
        package: "mlflow",
        import: "mlflow",
        purpose: "DSPy tracing, experiment tracking, and registered program artifacts",
    },
    RecommendedPackage {
        package: "dspy-monty-interpreter",
        import: "dspy_monty_interpreter",
        purpose: "sandboxed Rust/WASM Python interpreter for dspy.RLM and dspy.Flex",
    },
    RecommendedPackage {
        package: "optuna",
        import: "optuna",
        purpose: "Bayesian hyperparameter search used by MIPROv2",
    },
];

/// Recommended optional Python packages for `workflow`, or empty for pure code-quality tracks.
pub(crate) const fn recommended(workflow: WorkflowId) -> &'static [RecommendedPackage] {
    match workflow {
        WorkflowId::Charts => CHARTS_PACKAGES,
        WorkflowId::Tables => TABLES_PACKAGES,
        WorkflowId::Views => VIEWS_PACKAGES,
        WorkflowId::DataPrep => DATA_PREP_PACKAGES,
        WorkflowId::Dspy => DSPY_PACKAGES,
        WorkflowId::FeatureEngineering => FEATURE_ENGINEERING_PACKAGES,
        WorkflowId::MathOpt => MATH_OPT_PACKAGES,
        WorkflowId::Modeling => MODELING_PACKAGES,
        WorkflowId::TimeSeries => TIME_SERIES_PACKAGES,
        WorkflowId::Discover | WorkflowId::Harden | WorkflowId::Optimize | WorkflowId::Untangle => {
            &[]
        }
    }
}

impl WorkflowPackages {
    /// Probes the project virtual environment for `workflow`'s recommended packages without
    /// spawning Python. Returns `None` for workflows that do not recommend Python libraries.
    pub(crate) fn probe(workflow: WorkflowId, project_dir: &Path) -> Option<Self> {
        let catalog = recommended(workflow);
        if catalog.is_empty() {
            return None;
        }
        let venv = Venv::find_from(project_dir);
        let distributions = venv.as_ref().map(Venv::distributions);
        let mut installed = Vec::new();
        let mut missing = Vec::new();
        for item in catalog {
            let version = distributions.as_ref().and_then(|dists| {
                dists
                    .version(item.package)
                    .or_else(|| dists.version(item.import))
            });
            match version {
                Some(version) => installed.push(InstalledPackage {
                    package: item.package,
                    import: item.import,
                    version: version.to_string(),
                    purpose: item.purpose,
                }),
                None => missing.push(MissingPackage {
                    package: item.package,
                    import: item.import,
                    purpose: item.purpose,
                }),
            }
        }
        Some(Self {
            venv: venv.map(|v| {
                v.root()
                    .strip_prefix(project_dir)
                    .unwrap_or_else(|_| v.root())
                    .display()
                    .to_string()
            }),
            installed,
            missing,
            policy: MISSING_PACKAGE_POLICY,
        })
    }

    /// Formats a concise summary block for text ledger output.
    pub(crate) fn write_text(&self, out: &mut String) {
        match &self.venv {
            Some(venv) => {
                let _ = writeln!(out, "\nPackages ({venv})");
            }
            None => {
                let _ = writeln!(out, "\nPackages (no virtual environment detected)");
            }
        }
        if self.installed.is_empty() {
            let _ = writeln!(out, "  Installed: none");
        } else {
            let names: Vec<String> = self
                .installed
                .iter()
                .map(|pkg| format!("{} {}", pkg.package, pkg.version))
                .collect();
            let _ = writeln!(out, "  Installed: {}", names.join(", "));
        }
        if !self.missing.is_empty() {
            let names: Vec<&str> = self.missing.iter().map(|pkg| pkg.package).collect();
            let _ = writeln!(out, "  Missing: {}", names.join(", "));
        }
        let _ = writeln!(out, "  Policy: {}", self.policy);
    }
}
