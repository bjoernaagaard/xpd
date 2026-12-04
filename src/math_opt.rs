mod static_review;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::OnceLock;

use anyhow::{Context as _, Result, ensure};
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
use crate::syntax::{self, Node};
use crate::workspace::Workspace;

const OPT_CATALOG: &str = include_str!("../rules/xpd/math-opt.yml");
const SOLVER_FACTS: &str = include_str!("../py/solver_facts.py");
const OPT_KEYWORDS: &[&str] = &["cvxpy", "pymc", "pymoo", "skfolio"];

#[derive(Deserialize, Serialize)]
struct OptCatalog {
    #[serde(flatten)]
    checklist: QuestionCatalog,
    rules: BTreeMap<String, Kind>,
}

impl OptCatalog {
    fn cached() -> Result<&'static Self> {
        static CACHED: OnceLock<OptCatalog> = OnceLock::new();
        if let Some(catalog) = CACHED.get() {
            return Ok(catalog);
        }
        let parsed: OptCatalog = serde_saphyr::from_str(OPT_CATALOG)?;
        Ok(CACHED.get_or_init(|| parsed))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Group {
    Formulation,
    Solving,
    PortfolioValidation,
    PackRules,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize, Serialize, ValueEnum,
)]
#[serde(rename_all = "kebab-case")]
enum Kind {
    NonDcpProblem,
    UncheckedSolverStatus,
    ConstraintUnitMismatch,
    FitOnHoldout,
    PackRule,
}

impl ledger::LedgerKind for Kind {
    type Group = Group;
    const WORKFLOW: WorkflowId = WorkflowId::MathOpt;
    const GROUPS: &[Group] = &[
        Group::Formulation,
        Group::Solving,
        Group::PortfolioValidation,
        Group::PackRules,
    ];
    const GOALS: &[Goal] = &[Goal::Design];

    fn group(self) -> Group {
        match self {
            Self::NonDcpProblem | Self::ConstraintUnitMismatch => Group::Formulation,
            Self::UncheckedSolverStatus => Group::Solving,
            Self::FitOnHoldout => Group::PortfolioValidation,
            Self::PackRule => Group::PackRules,
        }
    }

    fn heading(group: Group) -> &'static str {
        match group {
            Group::Formulation => "Formulation",
            Group::Solving => "Solving",
            Group::PortfolioValidation => "Portfolio validation",
            Group::PackRules => "Pack rules",
        }
    }
}

pub(crate) fn opt_rule_detector(
    package: &str,
    rule: &str,
) -> Option<for<'a, 't> fn(&'a Node<'t>) -> Option<Node<'t>>> {
    match (package, rule) {
        ("cvxpy", "non-dcp-problem") => Some(static_review::non_dcp),
        ("cvxpy", "unchecked-solver-status") => Some(static_review::unchecked_status),
        ("cvxpy", "constraint-unit-mismatch") => Some(static_review::unit_mismatch),
        ("skfolio", "skfolio-fit-on-holdout") => Some(static_review::fit_on_holdout),
        _ => None,
    }
}

/// Review numerical optimization and portfolio problems.
#[derive(Debug, clap::Args)]
pub(crate) struct MathOptArgs {
    #[command(flatten)]
    select: Select<Kind>,
    /// Project Python adapter or shell command that emits solver facts.
    #[arg(long, value_name = "ADAPTER")]
    adapter: Option<String>,
    /// Print the evidence catalog without surveying files.
    #[arg(long)]
    questions: bool,
}

/// Runs a static math-opt survey without runtime adapters for `xpd audit`.
pub(crate) fn audit_survey(
    paths: &[PathBuf],
    tree: Tree<'_>,
    top: Option<&Path>,
    commit: &str,
) -> Result<ledger::AuditSurvey> {
    ledger::audit_survey_with(paths, tree, top, commit, survey_problems)
}

/// Runs a static math-opt survey on an already-loaded `xpd audit` snapshot.
pub(crate) fn audit_survey_on_snapshot(
    paths: &[PathBuf],
    tree: Tree<'_>,
    snapshot: &SurveySnapshot,
    parsed_roots: Option<&survey_engine::SharedParsedRoots>,
) -> Result<ledger::AuditSurvey> {
    Ok(ledger::AuditSurvey::from_output(
        survey_problems_on_snapshot(
            paths,
            tree,
            snapshot,
            parsed_roots,
            None,
            AdapterPolicy::BestEffort,
        )?,
    ))
}

impl MathOptArgs {
    pub(crate) fn run(self, default: Format) -> Result<ExitCode> {
        if self.questions {
            let catalog: OptCatalog = serde_saphyr::from_str(OPT_CATALOG)?;
            let format = self.select.format_override().unwrap_or(default);
            return ledger::print_catalog_questions(
                WorkflowId::MathOpt,
                &catalog,
                &catalog.checklist,
                catalog.rules.keys(),
                format,
            );
        }
        self.select.print_with(
            default,
            self.adapter.as_deref(),
            survey_problems,
            |ledger| {
                let mut text = format!(
                    "xpd math-opt: {}, {} problems, {} checklist items\n",
                    ledger.count(),
                    ledger.read.problems.len(),
                    ledger.checklist.len(),
                );
                for problem in &ledger.read.problems {
                    let _ = writeln!(
                        text,
                        "  {}  {}:{}  {}  {}",
                        problem.id, problem.file, problem.line, problem.kind, problem.name
                    );
                }
                if !ledger.read.facts.is_null() {
                    let _ = writeln!(text, "Solver facts:\n{}", ledger.read.facts);
                }
                text
            },
        )
    }
}

#[derive(Debug, Serialize)]
struct Problem {
    id: String,
    file: String,
    line: usize,
    kind: &'static str,
    name: String,
    #[serde(skip)]
    front: bool,
}

#[derive(Debug, Serialize)]
struct OptRead {
    problems: Vec<Problem>,
    facts: Value,
}

fn validate_solver_facts(
    mut document: Value,
    problems: &[Problem],
    catalog: &QuestionCatalog,
) -> Result<Value> {
    let entries = document["problems"]
        .as_array_mut()
        .context("expected a problems array")?;
    let mut expected: BTreeMap<_, _> = problems.iter().map(|p| (p.id.as_str(), p.kind)).collect();
    for entry in &*entries {
        let id = entry["id"].as_str().context("problem entry has no ID")?;
        let kind = expected
            .remove(id)
            .with_context(|| format!("unknown or repeated problem ID {id}"))?;
        ensure!(
            entry["library"] == kind,
            "problem {id} must name library {kind}"
        );
        if let Some(reason) = entry.get("unmeasured") {
            ensure!(
                reason
                    .as_str()
                    .is_some_and(|reason| !reason.trim().is_empty())
                    && entry.get("facts").is_none(),
                "problem {id} must provide either facts or an unmeasured reason"
            );
            continue;
        }
        let facts = entry["facts"]
            .as_object()
            .with_context(|| format!("problem {id} has no facts object"))?;
        ensure!(!facts.is_empty(), "problem {id} has no facts");
        for (key, metric) in facts {
            ensure!(catalog.has_fact(key), "unknown solver fact {key} on {id}");
            ensure!(
                metric.get("value").is_some()
                    && metric["method"]
                        .as_str()
                        .is_some_and(|method| !method.trim().is_empty())
                    && (!metric["value"].is_null()
                        || metric["reason"]
                            .as_str()
                            .is_some_and(|reason| !reason.trim().is_empty())),
                "invalid solver fact {key} on {id}: expected value, method and a reason when unavailable"
            );
        }
    }
    ensure!(
        expected.is_empty(),
        "missing problem IDs: {}",
        expected.keys().copied().collect::<Vec<_>>().join(", ")
    );
    entries.sort_by(|left, right| left["id"].as_str().cmp(&right["id"].as_str()));
    Ok(document)
}

fn inventory_file(root: &Node<'_>, file: &str) -> Vec<Problem> {
    let mut occurrences = BTreeMap::new();
    root.dfs()
        .filter(|node| node.kind() == "call")
        .filter_map(|call| {
            let kind = static_review::problem_kind(&call)?;
            let name = static_review::definition_name(&call);
            let count = occurrences.entry((kind, name.clone())).or_insert(0);
            *count += 1;
            Some(Problem {
                id: ledger::finding_id(kind, &format!("{file}\n{name}"), *count),
                file: file.to_owned(),
                line: call.start_pos().line() + 1,
                kind,
                name,
                front: kind == "pymoo" && static_review::front_applies(&call),
            })
        })
        .collect()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedProblem {
    id: String,
    file: String,
    line: usize,
    kind: String,
    name: String,
    front: bool,
}

impl From<&Problem> for CachedProblem {
    fn from(problem: &Problem) -> Self {
        Self {
            id: problem.id.clone(),
            file: problem.file.clone(),
            line: problem.line,
            kind: problem.kind.to_owned(),
            name: problem.name.clone(),
            front: problem.front,
        }
    }
}

impl CachedProblem {
    fn into_problem(self) -> Option<Problem> {
        let kind = match self.kind.as_str() {
            "cvxpy" => "cvxpy",
            "pymoo" => "pymoo",
            "skfolio" => "skfolio",
            _ => return None,
        };
        Some(Problem {
            id: self.id,
            file: self.file,
            line: self.line,
            kind,
            name: self.name,
            front: self.front,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct OptFileFacts {
    problems: Vec<CachedProblem>,
    findings: Vec<(CachedFinding<Kind>, String)>,
}

fn matches_math_opt_rule(candidate: RuleCandidate<'_>) -> bool {
    let Ok(catalog) = OptCatalog::cached() else {
        return false;
    };
    let qualified = format!("{}/{}", candidate.module, candidate.public_id);
    catalog.rules.contains_key(&qualified)
}

fn keep_all_compiled(_rule: &crate::rule::Rule) -> bool {
    true
}

struct MathOptWorkflow<'a> {
    root: PathBuf,
    catalog: &'static OptCatalog,
    adapter: Option<&'a str>,
}

impl WorkflowSurvey for MathOptWorkflow<'_> {
    type FileFacts = OptFileFacts;
    type RuntimeFacts = Option<Value>;
    type Output = SurveyOutput<Kind, OptRead>;

    fn workflow(&self) -> WorkflowId {
        WorkflowId::MathOpt
    }

    fn accepts_file(&self, file: &SurveyFile) -> bool {
        file.language == SupportLang::Python
            && OPT_KEYWORDS
                .iter()
                .any(|keyword| file.text.contains(keyword))
    }

    fn rule_selection(&self) -> Option<WorkflowRuleSelection<'_>> {
        Some(WorkflowRuleSelection {
            workflow: WorkflowId::MathOpt,
            matches_source: &matches_math_opt_rule,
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
        let problems: Vec<CachedProblem> = inventory_file(&root.root(), &rel)
            .iter()
            .map(CachedProblem::from)
            .collect();
        let findings = lint.map_or_else(Vec::new, |(workspace, scan_cache)| {
            let target = PackScanTarget {
                file: &rel,
                shown: &rel,
                absolute: &file.absolute,
                text: &file.text,
                weight: 1,
            };
            ledger::scan_pack_rule_findings(
                workspace,
                scan_cache,
                &self.catalog.rules,
                root,
                &target,
            )
            .into_iter()
            .map(|(finding, rule)| (CachedFinding::from(&finding), rule))
            .collect()
        });
        OptFileFacts { problems, findings }
    }

    fn run_runtime(&self) -> Result<Self::RuntimeFacts> {
        self.adapter
            .map(|adapter| {
                ledger::adapter_runner::invoke_adapter(adapter, &self.root, SOLVER_FACTS)
                    .with_context(|| format!("math-opt adapter `{adapter}` failed"))
            })
            .transpose()
    }

    fn aggregate(
        &self,
        _snapshot: &SurveySnapshot,
        entries: Vec<(&SurveyFile, Self::FileFacts)>,
        runtime: Self::RuntimeFacts,
    ) -> Result<Self::Output> {
        let mut problems = Vec::new();
        let mut findings = Vec::new();
        let mut source_rules = BTreeMap::new();
        for (_, outcome) in entries {
            problems.extend(
                outcome
                    .problems
                    .into_iter()
                    .filter_map(CachedProblem::into_problem),
            );
            for (finding, rule) in outcome.findings {
                let finding = LedgerFinding::from(finding);
                source_rules.insert(finding.key.clone(), rule);
                findings.push(finding);
            }
        }
        let facts = match (self.adapter, runtime) {
            (Some(adapter), Some(document)) => {
                validate_solver_facts(document, &problems, &self.catalog.checklist)
                    .with_context(|| format!("math-opt adapter `{adapter}` failed"))?
            }
            _ => Value::Null,
        };
        let mut checklist = Vec::new();
        for problem in &problems {
            checklist.extend(
                self.catalog
                    .checklist
                    .checklist(
                        BTreeSet::from([(problem.id.clone(), problem.file.clone())]),
                        problem.kind,
                    )
                    .into_iter()
                    .filter(|item| match item.question.as_str() {
                        "portfolio-validation"
                        | "portfolio-implementation"
                        | "development-evidence" => problem.kind == "skfolio",
                        "front-quality" => problem.front,
                        _ => true,
                    }),
            );
        }
        let mut findings = ledger::named(findings);
        for entry in &mut findings {
            entry.source_rule = source_rules.get(&entry.finding.key).cloned();
        }
        Ok(SurveyOutput {
            advice: Vec::new(),
            read: OptRead { problems, facts },
            findings,
            checklist,
        })
    }
}

fn survey_problems(
    paths: &[PathBuf],
    tree: Tree<'_>,
    top: Option<&Path>,
    commit: &str,
    adapter: Option<&str>,
    policy: AdapterPolicy,
) -> Result<SurveyOutput<Kind, OptRead>> {
    let snapshot = SurveySnapshot::load_python(paths, tree, top, commit)?;
    survey_problems_on_snapshot(paths, tree, &snapshot, None, adapter, policy)
}

fn survey_problems_on_snapshot(
    paths: &[PathBuf],
    tree: Tree<'_>,
    snapshot: &SurveySnapshot,
    parsed_roots: Option<&survey_engine::SharedParsedRoots>,
    adapter: Option<&str>,
    _policy: AdapterPolicy,
) -> Result<SurveyOutput<Kind, OptRead>> {
    let catalog = OptCatalog::cached()?;
    let cwd = std::env::current_dir()?;
    let root = tree.top.unwrap_or(&cwd).to_path_buf();
    let workflow = MathOptWorkflow {
        root,
        catalog,
        adapter,
    };
    survey_engine::run_on_snapshot(paths, tree, snapshot, parsed_roots, &workflow)
}
