//! `xpd dspy`: Duroxide-backed review ledger for `DSPy` 3.5 programs, signatures, concurrency,
//! optimizers, and offline latency gates.

mod static_review;

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::OnceLock;

use anyhow::{Context as _, Result};
use ast_grep_language::SupportLang;
use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ledger::fact_cache::CachedFinding;
use crate::ledger::survey_engine::{self, WorkflowSurvey};
use crate::ledger::survey_snapshot::{SurveyFile, SurveySnapshot};
use crate::ledger::{
    self, AdapterPolicy, Goal, LedgerFinding, PackScanTarget, QuestionCatalog, Select,
    SurveyOutput, Tree, WorkflowId,
};
use crate::output::Format;
use crate::pack::{RuleCandidate, WorkflowRuleSelection};
use crate::scan::ScanCache;
use crate::syntax;
use crate::workspace::Workspace;

use static_review::{ModuleSummary, SignatureSummary};

const DSPY_CATALOG: &str = include_str!("../rules/xpd/dspy.yml");
const DSPY_FACTS: &str = include_str!("../py/dspy_facts.py");

#[derive(Deserialize, Serialize)]
struct DspyCatalog {
    #[serde(flatten)]
    checklist: QuestionCatalog,
    rules: BTreeMap<String, Kind>,
}

impl DspyCatalog {
    fn cached() -> Result<&'static Self> {
        static CACHED: OnceLock<DspyCatalog> = OnceLock::new();
        if let Some(catalog) = CACHED.get() {
            return Ok(catalog);
        }
        let parsed: DspyCatalog = serde_saphyr::from_str(DSPY_CATALOG)?;
        Ok(CACHED.get_or_init(|| parsed))
    }
}

/// Grouping for `DSPy` workflow findings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Group {
    ModuleSelection,
    Correctness,
    Performance,
    PackRules,
}

/// Finding kinds reported by `xpd dspy`.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize, Serialize, ValueEnum,
)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Kind {
    LmBoundInModule,
    ThreadpoolLosesContext,
    ConfigureInForward,
    DirectForwardCall,
    MissingSuperInit,
    PredictorInForward,
    SequentialPredictorLoop,
    SingleThreadedEval,
    CacheDisabledInModule,
    UnboundedReactIters,
    JsonLoadsOnPrediction,
    PackRule,
}

impl ledger::LedgerKind for Kind {
    type Group = Group;
    const WORKFLOW: WorkflowId = WorkflowId::Dspy;
    const GROUPS: &[Group] = &[
        Group::ModuleSelection,
        Group::Correctness,
        Group::Performance,
        Group::PackRules,
    ];
    const GOALS: &[Goal] = &[Goal::Design, Goal::Faster, Goal::Shorter, Goal::Both];

    fn group(self) -> Group {
        match self {
            Self::JsonLoadsOnPrediction => Group::ModuleSelection,
            Self::LmBoundInModule
            | Self::ThreadpoolLosesContext
            | Self::ConfigureInForward
            | Self::DirectForwardCall
            | Self::MissingSuperInit
            | Self::PredictorInForward => Group::Correctness,
            Self::SequentialPredictorLoop
            | Self::SingleThreadedEval
            | Self::CacheDisabledInModule
            | Self::UnboundedReactIters => Group::Performance,
            Self::PackRule => Group::PackRules,
        }
    }

    fn heading(group: Group) -> &'static str {
        match group {
            Group::ModuleSelection => "Module and signature selection",
            Group::Correctness => "Correctness and state hygiene",
            Group::Performance => "Concurrency and latency",
            Group::PackRules => "DSPy pack rules",
        }
    }
}

/// Review `DSPy` 3.5 programs, signatures, adapters, concurrency, and optimizers.
#[derive(Debug, clap::Args)]
#[command(after_long_help = "Examples:
  xpd dspy src/ --format json
  xpd dspy src/ --group-by module --all-modules --format json
  xpd dspy start src/ --all-modules --check \"uv run pytest\" --bench \"python bench.py\"
  xpd dspy --questions --format json")]
pub(crate) struct DspyArgs {
    #[command(flatten)]
    select: Select<Kind>,
    /// Optional Python adapter or command emitting zero-LLM `DSPy` predictor facts.
    #[arg(long, value_name = "ADAPTER")]
    adapter: Option<String>,
    /// Print the `DSPy` evidence and review question catalog without surveying files.
    #[arg(long)]
    questions: bool,
}

#[derive(Debug, Serialize)]
struct DspyRead {
    files: usize,
    modules: Vec<ModuleSummary>,
    signatures: Vec<SignatureSummary>,
    facts: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    adapter_error: Option<String>,
}

/// Returns whether a Python source string imports `dspy`.
pub(crate) fn imports_dspy(text: &str) -> bool {
    if !text.contains("dspy") {
        return false;
    }
    let parsed = syntax::parse(text);
    static_review::file_imports_dspy(&parsed.root())
}

/// Runs a static `xpd dspy` survey without runtime adapters for `xpd audit`.
pub(crate) fn audit_survey(
    paths: &[PathBuf],
    tree: Tree<'_>,
    top: Option<&Path>,
    commit: &str,
) -> Result<ledger::AuditSurvey> {
    ledger::audit_survey_with(paths, tree, top, commit, survey_programs)
}

/// Runs a static `xpd dspy` survey on an already-loaded `xpd audit` snapshot.
pub(crate) fn audit_survey_on_snapshot(
    paths: &[PathBuf],
    tree: Tree<'_>,
    snapshot: &SurveySnapshot,
    parsed_roots: Option<&survey_engine::SharedParsedRoots>,
) -> Result<ledger::AuditSurvey> {
    Ok(ledger::AuditSurvey::from_output(
        survey_programs_on_snapshot(
            paths,
            tree,
            snapshot,
            parsed_roots,
            None,
            AdapterPolicy::BestEffort,
        )?,
    ))
}

impl DspyArgs {
    /// Runs `xpd dspy` in catalog, survey, or recorded ledger stage mode.
    pub(crate) fn run(self, default: Format) -> Result<ExitCode> {
        if self.questions {
            return print_questions(self.select.format_override().unwrap_or(default));
        }
        self.select.print_with(
            default,
            self.adapter.as_deref(),
            survey_programs,
            |ledger| {
                let mut text = format!(
                    "xpd dspy: {}, {} files, {} modules, {} signatures, {} checklist items\n",
                    ledger.count(),
                    ledger.read.files,
                    ledger.read.modules.len(),
                    ledger.read.signatures.len(),
                    ledger.checklist.len(),
                );
                for module in &ledger.read.modules {
                    let _ = writeln!(
                        text,
                        "  {}  {}:{}  {} ({} predictors)",
                        module.id, module.file, module.line, module.name, module.predictors
                    );
                }
                if let Some(error) = &ledger.read.adapter_error {
                    let _ = writeln!(text, "Adapter error: {error}");
                }
                text
            },
        )
    }
}

fn print_questions(format: Format) -> Result<ExitCode> {
    let catalog: DspyCatalog = serde_saphyr::from_str(DSPY_CATALOG)?;
    ledger::print_catalog_questions(
        WorkflowId::Dspy,
        &catalog,
        &catalog.checklist,
        catalog.rules.keys(),
        format,
    )
}

fn run_adapter(
    adapter: Option<&str>,
    root: &Path,
    policy: AdapterPolicy,
) -> Result<(Value, Option<String>)> {
    let Some(adapter) = adapter else {
        return Ok((Value::Null, None));
    };
    match ledger::adapter_runner::invoke_adapter(adapter, root, DSPY_FACTS)
        .with_context(|| format!("dspy adapter `{adapter}` failed"))
    {
        Ok(document) => Ok((document, None)),
        Err(error) if policy == AdapterPolicy::BestEffort => {
            Ok((Value::Null, Some(format!("{error:#}"))))
        }
        Err(error) => Err(error),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct DspyFileFacts {
    imports_dspy: bool,
    shown: String,
    file: String,
    modules: Vec<ModuleSummary>,
    signatures: Vec<SignatureSummary>,
    findings: Vec<(CachedFinding<Kind>, Option<String>)>,
}

fn matches_dspy_rule(candidate: RuleCandidate<'_>) -> bool {
    let Ok(catalog) = DspyCatalog::cached() else {
        return false;
    };
    let qualified = format!("{}/{}", candidate.module, candidate.public_id);
    catalog.rules.contains_key(&qualified)
}

fn keep_all_compiled(_rule: &crate::rule::Rule) -> bool {
    true
}

struct DspyWorkflow<'a> {
    root: PathBuf,
    catalog: &'static DspyCatalog,
    adapter: Option<&'a str>,
    policy: AdapterPolicy,
}

impl WorkflowSurvey for DspyWorkflow<'_> {
    type FileFacts = DspyFileFacts;
    type RuntimeFacts = (Value, Option<String>);
    type Output = SurveyOutput<Kind, DspyRead>;

    fn workflow(&self) -> WorkflowId {
        WorkflowId::Dspy
    }

    fn accepts_file(&self, file: &SurveyFile) -> bool {
        file.language == SupportLang::Python && file.text.contains("dspy")
    }

    fn rule_selection(&self) -> Option<WorkflowRuleSelection<'_>> {
        Some(WorkflowRuleSelection {
            workflow: WorkflowId::Dspy,
            matches_source: &matches_dspy_rule,
            matches_compiled: &keep_all_compiled,
        })
    }

    fn uses_scope_index(&self) -> bool {
        true
    }

    fn survey_file(
        &self,
        file: &SurveyFile,
        root: &syntax::Root,
        lint: Option<(&Workspace, &ScanCache<'_>)>,
    ) -> Self::FileFacts {
        if !static_review::file_imports_dspy(&root.root()) {
            return DspyFileFacts {
                imports_dspy: false,
                shown: file.shown.clone(),
                file: file.named.clone(),
                modules: Vec::new(),
                signatures: Vec::new(),
                findings: Vec::new(),
            };
        }
        let rel = file
            .tracked
            .clone()
            .or_else(|| {
                file.absolute
                    .strip_prefix(&self.root)
                    .ok()
                    .map(|path| path.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| file.shown.clone());
        let (modules, signatures) = static_review::inventory_file(&root.root(), &rel);
        let mut findings: Vec<(CachedFinding<Kind>, Option<String>)> =
            static_review::scan_ast_findings(&root.root(), &rel, &file.shown)
                .iter()
                .map(|finding| (CachedFinding::from(finding), None))
                .collect();
        if let Some((workspace, scan_cache)) = lint {
            let target = PackScanTarget {
                file: &rel,
                shown: &file.shown,
                absolute: &file.absolute,
                text: &file.text,
                weight: 2,
            };
            for (finding, rule) in ledger::scan_pack_rule_findings(
                workspace,
                scan_cache,
                &self.catalog.rules,
                root,
                &target,
            ) {
                findings.push((CachedFinding::from(&finding), Some(rule)));
            }
        }
        DspyFileFacts {
            imports_dspy: true,
            shown: file.shown.clone(),
            file: rel,
            modules,
            signatures,
            findings,
        }
    }

    fn run_runtime(&self) -> Result<Self::RuntimeFacts> {
        run_adapter(self.adapter, &self.root, self.policy)
    }

    fn aggregate(
        &self,
        _snapshot: &SurveySnapshot,
        entries: Vec<(&SurveyFile, Self::FileFacts)>,
        (facts, adapter_error): Self::RuntimeFacts,
    ) -> Result<Self::Output> {
        let mut files = 0usize;
        let mut modules = Vec::new();
        let mut signatures = Vec::new();
        let mut findings = Vec::new();
        let mut source_rules = BTreeMap::new();
        let mut tracked = BTreeMap::new();
        for (_, outcome) in entries {
            if !outcome.imports_dspy {
                continue;
            }
            files += 1;
            tracked.insert(outcome.shown, outcome.file);
            modules.extend(outcome.modules);
            signatures.extend(outcome.signatures);
            for (finding, rule) in outcome.findings {
                let finding = LedgerFinding::from(finding);
                if let Some(rule) = rule {
                    source_rules.insert(finding.key.clone(), rule);
                }
                findings.push(finding);
            }
        }
        let read = DspyRead {
            files,
            modules,
            signatures,
            facts,
            adapter_error,
        };
        let mut output = self
            .catalog
            .checklist
            .modules(read, findings, |path| tracked.get(path).cloned());
        for entry in &mut output.findings {
            if let Some(rule) = source_rules.get(&entry.finding.key) {
                entry.source_rule = Some(rule.clone());
            }
        }
        Ok(output)
    }
}

fn survey_programs(
    paths: &[PathBuf],
    tree: Tree<'_>,
    top: Option<&Path>,
    commit: &str,
    adapter: Option<&str>,
    policy: AdapterPolicy,
) -> Result<SurveyOutput<Kind, DspyRead>> {
    let snapshot = SurveySnapshot::load_python(paths, tree, top, commit)?;
    survey_programs_on_snapshot(paths, tree, &snapshot, None, adapter, policy)
}

fn survey_programs_on_snapshot(
    paths: &[PathBuf],
    tree: Tree<'_>,
    snapshot: &SurveySnapshot,
    parsed_roots: Option<&survey_engine::SharedParsedRoots>,
    adapter: Option<&str>,
    policy: AdapterPolicy,
) -> Result<SurveyOutput<Kind, DspyRead>> {
    let catalog = DspyCatalog::cached()?;
    let cwd = std::env::current_dir()?;
    let root = tree.top.unwrap_or(&cwd).to_path_buf();
    let workflow = DspyWorkflow {
        root,
        catalog,
        adapter,
        policy,
    };
    survey_engine::run_on_snapshot(paths, tree, snapshot, parsed_roots, &workflow)
}
