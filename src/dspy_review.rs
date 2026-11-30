//! `xpd dspy`: Duroxide-backed review ledger for `DSPy` 3.5 programs, signatures, concurrency,
//! optimizers, and offline latency gates.

mod static_review;

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context as _, Result};
use ast_grep_language::SupportLang;
use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::catalog::Filters;
use crate::ledger::gix_source::Listing;
use crate::ledger::{
    self, AdapterPolicy, FindingPlace, Goal, LedgerFinding, QuestionCatalog, Select, SurveyOutput,
    Tree, WorkflowId, WorkflowPackages,
};
use crate::output::Format;
use crate::syntax::{self, Node};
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
pub(crate) struct DspyReviewArgs {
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
    Ok(ledger::AuditSurvey::from_output(survey_programs(
        paths,
        tree,
        top,
        commit,
        None,
        AdapterPolicy::BestEffort,
    )?))
}

impl DspyReviewArgs {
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
    let cwd = std::env::current_dir().unwrap_or_default();
    let packages = WorkflowPackages::probe(WorkflowId::Dspy, &cwd);
    if matches!(format, Format::Json) {
        #[derive(Serialize)]
        struct DspyCatalogOutput<'a> {
            #[serde(flatten)]
            catalog: &'a DspyCatalog,
            #[serde(skip_serializing_if = "Option::is_none")]
            packages: Option<WorkflowPackages>,
        }
        println!(
            "{}",
            serde_json::to_string(&DspyCatalogOutput {
                catalog: &catalog,
                packages,
            })?
        );
        return Ok(ExitCode::SUCCESS);
    }
    let _ = catalog.checklist.print(format)?;
    println!(
        "Rules\n  {}",
        catalog
            .rules
            .keys()
            .cloned()
            .collect::<Vec<_>>()
            .join("\n  ")
    );
    if let Some(packages) = packages {
        let mut text = String::new();
        packages.write_text(&mut text);
        print!("{text}");
    }
    Ok(ExitCode::SUCCESS)
}

fn scan_pack_findings(
    workspace: &Workspace,
    catalog: &DspyCatalog,
    parsed: &Node<'_>,
    file: &str,
    shown: &str,
    absolute: &Path,
    text: &str,
) -> Vec<(LedgerFinding<Kind>, String)> {
    let linted = workspace.analyze(
        crate::source::File {
            path: Path::new(file),
            disk: Some(absolute),
        },
        text,
    );
    linted
        .found
        .into_iter()
        .filter_map(|found| {
            let range = found.range.clone();
            let issue = found.into_issue();
            let rule = issue.id.to_string();
            let kind = *catalog.rules.get(&rule)?;
            let anchor = parsed
                .dfs()
                .find(|node| node.range() == range && node.is_named())
                .map_or_else(
                    || text[range.clone()].to_owned(),
                    |node| {
                        let syntax = node
                            .dfs()
                            .filter(|part| part.children().len() == 0 && part.kind() != "comment")
                            .map(|part| part.text().into_owned())
                            .collect::<Vec<_>>()
                            .join(" ");
                        ledger::python_ast::scope_qualified_name(&node, &syntax)
                    },
                );
            let mut place = FindingPlace::file(shown);
            if let Some(position) = issue.position {
                place.line = Some(position.line);
                place.column = Some(position.column);
            }
            let finding = LedgerFinding {
                kind,
                key: format!("{file}\n{rule}\n{anchor}"),
                places: vec![place],
                evidence: issue.message,
                weight: 2,
            };
            Some((finding, rule))
        })
        .collect()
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

fn survey_programs(
    paths: &[PathBuf],
    tree: Tree<'_>,
    top: Option<&Path>,
    commit: &str,
    adapter: Option<&str>,
    policy: AdapterPolicy,
) -> Result<SurveyOutput<Kind, DspyRead>> {
    let catalog: DspyCatalog = serde_saphyr::from_str(DSPY_CATALOG)?;
    let listing = Listing::of(paths, tree, top, commit)?;
    let cwd = std::env::current_dir()?;
    let root = tree.top.unwrap_or(&cwd);
    let workspace = Workspace::open(
        root.to_path_buf(),
        None,
        &Filters {
            rules: catalog.rules.keys().cloned().collect(),
            severity: None,
        },
    )?;
    let mut files = 0usize;
    let mut modules = Vec::new();
    let mut signatures = Vec::new();
    let mut findings = Vec::new();
    let mut source_rules = BTreeMap::new();
    let mut tracked = BTreeMap::new();
    for (path, language) in &listing.files {
        if *language != SupportLang::Python {
            continue;
        }
        let (Some(text), Some(absolute)) = (listing.text(path), listing.absolute(path)) else {
            continue;
        };
        if !text.contains("dspy") {
            continue;
        }
        let parsed = syntax::parse(&text);
        if !static_review::file_imports_dspy(&parsed.root()) {
            continue;
        }
        files += 1;
        let shown = tree.shown(path);
        let file = tree
            .tracked(&absolute)
            .or_else(|| {
                absolute
                    .strip_prefix(root)
                    .ok()
                    .map(|rel| rel.to_string_lossy().into_owned())
            })
            .unwrap_or_else(|| shown.clone());
        tracked.insert(shown.clone(), file.clone());
        let (file_modules, file_signatures) = static_review::inventory_file(&parsed.root(), &file);
        modules.extend(file_modules);
        signatures.extend(file_signatures);
        findings.extend(static_review::scan_ast_findings(
            &parsed.root(),
            &file,
            &shown,
        ));
        for (finding, rule) in scan_pack_findings(
            &workspace,
            &catalog,
            &parsed.root(),
            &file,
            &shown,
            &absolute,
            &text,
        ) {
            source_rules.insert(finding.key.clone(), rule);
            findings.push(finding);
        }
    }
    let (facts, adapter_error) = run_adapter(adapter, root, policy)?;
    let read = DspyRead {
        files,
        modules,
        signatures,
        facts,
        adapter_error,
    };
    let mut output = catalog
        .checklist
        .modules(read, findings, |path| tracked.get(path).cloned());
    for entry in &mut output.findings {
        if let Some(rule) = source_rules.get(&entry.finding.key) {
            entry.source_rule = Some(rule.clone());
        }
    }
    Ok(output)
}
