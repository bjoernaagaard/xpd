mod model_runtime;
mod model_static;

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::process::ExitCode;
use std::sync::OnceLock;

use anyhow::Result;
use clap::ValueEnum;
use serde::{Deserialize, Serialize};

use crate::ledger::{self, Goal, QuestionCatalog, Select, WorkflowId, WorkflowPackages};
use crate::output::Format;

const MODEL_CATALOG: &str = include_str!("../rules/xpd/modeling.yml");

#[derive(Deserialize, Serialize)]
struct ModelCatalog {
    #[serde(flatten)]
    checklist: QuestionCatalog,
    mcp_gates: Vec<String>,
    rules: BTreeMap<String, Kind>,
}

impl ModelCatalog {
    fn load() -> Result<Self> {
        Ok(serde_saphyr::from_str(MODEL_CATALOG)?)
    }

    fn cached() -> Result<&'static Self> {
        static CACHED: OnceLock<ModelCatalog> = OnceLock::new();
        if let Some(catalog) = CACHED.get() {
            return Ok(catalog);
        }
        let parsed = Self::load()?;
        Ok(CACHED.get_or_init(|| parsed))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Group {
    ModelDesign,
    Validation,
    Comparison,
    Calibration,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize, Serialize, ValueEnum,
)]
#[serde(rename_all = "kebab-case")]
enum Kind {
    UnscaledModel,
    GroupedPredictor,
    CvOptimization,
    ModelConfiguration,
    SplitMismatch,
    TestSetTuning,
    BaselineNotObserved,
    MetricLossMismatch,
    ConformalLeakage,
    ValidationLeakage,
    MetricResponse,
    ValidationReproducibility,
    ConformalConfiguration,
    BoostingValidation,
    ModelExplanation,
}

impl ledger::LedgerKind for Kind {
    type Group = Group;
    const WORKFLOW: WorkflowId = WorkflowId::Modeling;
    const GROUPS: &[Group] = &[
        Group::ModelDesign,
        Group::Validation,
        Group::Comparison,
        Group::Calibration,
    ];
    const GOALS: &[Goal] = &[Goal::Design];

    fn group(self) -> Group {
        match self {
            Self::UnscaledModel
            | Self::GroupedPredictor
            | Self::CvOptimization
            | Self::ModelConfiguration => Group::ModelDesign,
            Self::SplitMismatch
            | Self::TestSetTuning
            | Self::ValidationLeakage
            | Self::ValidationReproducibility
            | Self::BoostingValidation => Group::Validation,
            Self::BaselineNotObserved
            | Self::MetricLossMismatch
            | Self::MetricResponse
            | Self::ModelExplanation => Group::Comparison,
            Self::ConformalLeakage | Self::ConformalConfiguration => Group::Calibration,
        }
    }

    fn heading(group: Group) -> &'static str {
        match group {
            Group::ModelDesign => "Model design, grouping and tuning",
            Group::Validation => "Validation and selection",
            Group::Comparison => "Comparisons and metrics",
            Group::Calibration => "Calibration and uncertainty",
        }
    }
}

/// Review the validation design, comparisons and calibration of named models.
#[derive(Debug, clap::Args)]
pub(crate) struct ModelingArgs {
    #[command(flatten)]
    select: Select<Kind>,
    /// Project Python adapter or shell command that emits model facts.
    #[arg(long, value_name = "ADAPTER")]
    adapter: Option<String>,
    /// Print the evidence catalog without surveying files.
    #[arg(long)]
    questions: bool,
}

/// Runs a static modeling survey without runtime adapters for `xpd audit`.
pub(crate) fn audit_survey(
    paths: &[std::path::PathBuf],
    tree: ledger::Tree<'_>,
    top: Option<&std::path::Path>,
    commit: &str,
) -> Result<ledger::AuditSurvey> {
    Ok(ledger::AuditSurvey::from_output(
        model_runtime::survey_models(
            paths,
            tree,
            top,
            commit,
            None,
            ledger::AdapterPolicy::BestEffort,
        )?,
    ))
}

/// Runs a static modeling survey on an already-loaded `xpd audit` snapshot.
pub(crate) fn audit_survey_on_snapshot(
    paths: &[std::path::PathBuf],
    tree: ledger::Tree<'_>,
    snapshot: &ledger::survey_snapshot::SurveySnapshot,
    parsed_roots: Option<&ledger::survey_engine::SharedParsedRoots>,
) -> Result<ledger::AuditSurvey> {
    Ok(ledger::AuditSurvey::from_output(
        model_runtime::survey_models_on_snapshot(
            paths,
            tree,
            snapshot,
            parsed_roots,
            None,
            ledger::AdapterPolicy::BestEffort,
        )?,
    ))
}

impl ModelingArgs {
    pub(crate) fn run(self, default: Format) -> Result<ExitCode> {
        if self.questions {
            let catalog = ModelCatalog::load()?;
            let cwd = std::env::current_dir().unwrap_or_default();
            let packages = WorkflowPackages::probe(WorkflowId::Modeling, &cwd);
            return match self.select.format_override().unwrap_or(default) {
                Format::Json => {
                    #[derive(Serialize)]
                    struct ModelCatalogOutput<'a> {
                        #[serde(flatten)]
                        catalog: &'a ModelCatalog,
                        #[serde(skip_serializing_if = "Option::is_none")]
                        packages: Option<WorkflowPackages>,
                    }
                    println!(
                        "{}",
                        serde_json::to_string(&ModelCatalogOutput {
                            catalog: &catalog,
                            packages,
                        })?
                    );
                    Ok(ExitCode::SUCCESS)
                }
                Format::Text => {
                    let _ = catalog.checklist.print(Format::Text)?;
                    println!("MCP gates\n  {}", catalog.mcp_gates.join("\n  "));
                    if let Some(packages) = packages {
                        let mut text = String::new();
                        packages.write_text(&mut text);
                        print!("{text}");
                    }
                    Ok(ExitCode::SUCCESS)
                }
            };
        }
        self.select.print_with(
            default,
            self.adapter.as_deref(),
            model_runtime::survey_models,
            |ledger| {
                let mut text = format!(
                    "xpd modeling: {}, {} models, {} checklist items\n",
                    ledger.count(),
                    ledger.read.models.len(),
                    ledger.checklist.len(),
                );
                if ledger.read.models.is_empty() {
                    text.push_str("No models found in the selected Python files.\n");
                }
                for ambiguity in &ledger.read.ambiguities {
                    let _ = writeln!(text, "{ambiguity}");
                }
                for model in &ledger.read.models {
                    let _ = writeln!(text, "  {}  {}  {}", model.id, model.file, model.binding);
                }
                if let Some(error) = ledger.read.facts["error"].as_str() {
                    let _ = writeln!(text, "Adapter error: {error}");
                } else if !ledger.read.facts.is_null() {
                    let _ = writeln!(
                        text,
                        "Model facts:\n{}",
                        serde_json::to_string_pretty(&ledger.read.facts).unwrap_or_default()
                    );
                }
                text
            },
        )
    }
}

pub(crate) use model_static::{early_stop_test_pair, optuna_search_cv_missing_groups};
