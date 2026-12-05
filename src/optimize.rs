mod optimize_javascript;
mod optimize_native;
mod optimize_python;
pub(crate) mod pytest_capture;
pub(crate) mod pytest_comparison;
pub(crate) mod runtime;

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::Result;
use ast_grep_language::SupportLang;
use clap::ValueEnum;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::catalog::LocalRuleLanguages;
use crate::ledger::fact_cache::TrackFileCache;
use crate::ledger::survey_snapshot::{SurveyFile, SurveySnapshot};
use crate::ledger::{
    self, AdapterPolicy, FindingPlace, Ledger, QuestionCatalog, Select, SurveyOutput, Tree,
    WorkflowId,
};
use crate::output::Format;
use crate::pack::{self, TrackRuleSet};
use crate::scan::{ReportMode, ScanCache};
use crate::source;
use crate::syntax;
use crate::workspace::Workspace;
use crate::{javascript, native_code};

type Finding = ledger::LedgerFinding<Kind>;
pub(crate) const PERFORMANCE_RULES: &[&str] = &[
    "arch/fit-output-in-loop",
    "arch/forecast-per-origin",
    "category_encoders/sklearn-ships-encoder",
    "cvxpy/dense-identity-quad-form",
    "mapie/refit-per-confidence-level",
    "numpy/eig-on-symmetric",
    "numpy/einsum-optimize",
    "numpy/element-loop",
    "numpy/file-roundtrip",
    "numpy/growth-in-loop",
    "numpy/inv-then-multiply",
    "numpy/mask-per-label",
    "numpy/mergesort-kind",
    "numpy/needless-copy",
    "numpy/np-vectorize",
    "numpy/per-value-comprehension",
    "numpy/random-draw-loop",
    "numpy/recurrence-loop",
    "numpy/rng-in-loop",
    "numpy/slice-fill-loop",
    "numpy/sort-then-select",
    "pandas/aggregate-then-merge-back",
    "pandas/apply-arithmetic",
    "pandas/apply-axis-1",
    "pandas/apply-cast",
    "pandas/apply-comparison",
    "pandas/apply-condition",
    "pandas/apply-date-expression",
    "pandas/apply-date-method",
    "pandas/apply-date-part",
    "pandas/apply-known-function",
    "pandas/apply-math-function",
    "pandas/apply-on-dates",
    "pandas/apply-parse-date",
    "pandas/apply-pd-series",
    "pandas/apply-recomputes-aggregate",
    "pandas/apply-text-method",
    "pandas/chunked-csv-concat",
    "pandas/column-loop",
    "pandas/column-loop-to-long",
    "pandas/concat-in-loop",
    "pandas/copy-after-indexing",
    "pandas/copy-in-chain",
    "pandas/frame-growth-in-loop",
    "pandas/groupby-apply",
    "pandas/groupby-filter-lambda",
    "pandas/groupby-lambda",
    "pandas/groupby-lambda-arithmetic",
    "pandas/groupby-lambda-window",
    "pandas/groupby-loop-collects",
    "pandas/groupby-then-reset-index",
    "pandas/index-loop",
    "pandas/list-over-column",
    "pandas/lookup-per-row",
    "pandas/named-agg-lambda",
    "pandas/numpy-round-trip",
    "pandas/read-csv-converters",
    "pandas/read-json-lines-engine",
    "pandas/read-then-head",
    "pandas/repeated-reset-index",
    "pandas/rolling-apply",
    "pandas/row-loop",
    "pandas/sort-then-head",
    "pandas/strftime-date-part",
    "pandas/strftime-round-trip",
    "pandas/zip-over-columns",
    "polars/polars-collect-in-loop",
    "polars/polars-concat-in-loop",
    "polars/polars-eager-read-before-query",
    "polars/polars-groupby-join-over",
    "polars/polars-sort-then-head",
    "pymoo/unread-history",
    "python/counting-loop-without-counter",
    "python/front-insert-in-loop",
    "python/setdefault-without-defaultdict",
    "scipy/callable-metric",
    "scipy/distance-per-pair",
    "scipy/per-value-scipy-call",
    "scipy/query-per-point",
    "scipy/solve-in-loop",
    "scipy/sparse-inv-then-multiply",
    "sklearn/cross-val-score-per-metric",
    "sklearn/predict-and-predict-proba",
    "sklearn/predict-per-row",
    "sklearn/refit-per-n-estimators",
    "sklearn/vectorizer-fit-then-transform",
    "sklego/group-time-series-split-folds",
    "xgboost/dmatrix-rebuilt-for-predict",
];

/// The kinds of work that code does for nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Group {
    Rulekit,
    DoneAgain,
    LargerThanTheAnswer,
}

/// What a finding is.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, ValueEnum,
)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Kind {
    /// A rule of `xpd check` or the project's own rule pack fires on this line.
    RuleIssue,
    /// A function computes the same call more than once, with nothing changed in between.
    RepeatedCall,
    /// A function computes the same boolean mask or masked slice more than once.
    RepeatedMask,
    /// A join validation or a uniqueness test scans a key that an earlier line already made
    /// unique.
    RedundantKeyCheck,
    /// A loop or comprehension computes a call on every pass and changes nothing it reads.
    LoopInvariantCall,
    /// A matrix of every element against every other is built and then reduced or contracted.
    MatrixReduced,
    /// A full diff, sort or cumulative sum is built only to read one element or a short head.
    MaterializedForOne,
    /// A loop scans a list for membership or filters a whole frame on every pass.
    LinearScanInLoop,
}

impl ledger::LedgerKind for Kind {
    type Group = Group;

    const GOALS: &'static [ledger::Goal] = &[
        ledger::Goal::Faster,
        ledger::Goal::Both,
        ledger::Goal::Design,
    ];

    const WORKFLOW: WorkflowId = WorkflowId::Optimize;

    const GROUPS: &'static [Group] =
        &[Group::Rulekit, Group::DoneAgain, Group::LargerThanTheAnswer];

    fn group(self) -> Group {
        match self {
            Self::RuleIssue => Group::Rulekit,
            Self::RepeatedCall
            | Self::RepeatedMask
            | Self::RedundantKeyCheck
            | Self::LoopInvariantCall => Group::DoneAgain,
            Self::MatrixReduced | Self::MaterializedForOne | Self::LinearScanInLoop => {
                Group::LargerThanTheAnswer
            }
        }
    }

    fn heading(group: Group) -> &'static str {
        match group {
            Group::Rulekit => {
                "Rulekit: issues that `xpd check` and the project's own rules already report"
            }
            Group::DoneAgain => {
                "Done again: a value computed more than once, which one computation serves"
            }
            Group::LargerThanTheAnswer => {
                "Larger than the answer: work or storage that is much larger than the result"
            }
        }
    }
}

/// What a run read.
#[derive(Debug, Serialize)]
struct Read {
    /// The files of code.
    files: usize,
    /// The Python files among them.
    python: usize,
    /// Total lines across the files of code.
    lines: usize,
    workloads: Vec<runtime::Workload>,
    #[serde(skip_serializing_if = "Option::is_none")]
    environment: Option<runtime::Environment>,
    #[serde(skip_serializing_if = "Option::is_none")]
    adapter_error: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    bench_hints: Vec<String>,
}

/// Find work that spends CPU, memory or I/O the result does not need.
#[derive(Debug, clap::Args)]
#[command(after_long_help = "Examples:
  xpd optimize
  xpd optimize src/ --format json
  xpd optimize --kind repeated-call,matrix-reduced --limit 0
  xpd optimize --since main
  xpd optimize src/ --pytest-capture capture/manifest.json --format json")]
pub(crate) struct OptimizeArgs {
    #[command(flatten)]
    select: Select<Kind>,
    #[arg(long)]
    questions: bool,
    #[arg(long, value_name = "ADAPTER")]
    adapter: Option<String>,
    /// A version 1 pytest capture manifest whose `JUnit` XML, relative to the manifest, xpd reads
    /// and digest-checks without running pytest or importing the project.
    #[arg(long, value_name = "MANIFEST")]
    pytest_capture: Option<PathBuf>,
}

impl OptimizeArgs {
    pub(crate) fn run(self, default: Format) -> Result<ExitCode> {
        let catalog = QuestionCatalog::load(include_str!("../rules/xpd/optimize.yml"))?;
        if self.questions {
            return catalog.print(self.select.format_override().unwrap_or(default));
        }
        let pytest = (self.pytest_capture.as_deref())
            .map(|manifest| {
                let mut roots: Vec<PathBuf> = self.select.paths().to_vec();
                if let Some(top) = crate::ledger::git_repository(&self.select.paths()[0]) {
                    roots.push(top);
                }
                pytest_capture::read_pytest_capture(manifest, &roots)
            })
            .transpose()?;
        let header = |ledger: &Ledger<Kind, Read>| {
            let Read {
                files,
                python,
                lines,
                ..
            } = &ledger.read;
            let files = if *files == 1 {
                "1 file".to_owned()
            } else {
                format!("{files} files")
            };
            let capture = ledger.pytest.as_ref().map_or_else(String::new, |capture| {
                let elapsed = match (
                    capture.suite_elapsed_seconds,
                    capture.suite_elapsed_source.as_deref(),
                ) {
                    (Some(secs), Some(source)) => format!(", elapsed {secs:.2}s ({source})"),
                    _ => String::new(),
                };
                format!(
                    "pytest capture at {} ({}): {} cases, {:.2}s case total{elapsed}\n",
                    capture.revision,
                    capture.mode.as_str(),
                    capture.total_cases,
                    capture.total_case_seconds,
                )
            });
            format!(
                "xpd optimize: {} in {files} ({lines} lines), {python} of them Python\n{capture}",
                ledger.count()
            )
        };
        let survey = |paths: &[PathBuf],
                      tree: Tree<'_>,
                      top: Option<&Path>,
                      commit: &str,
                      adapter: Option<&str>,
                      policy: AdapterPolicy| {
            let snapshot = SurveySnapshot::load(paths, tree, top, commit)?;
            let work_dir = tree
                .top
                .map_or_else(std::env::current_dir, |top| Ok(top.to_path_buf()))?;
            let (workloads, environment, adapter_error) = match adapter
                .map(|adapter| runtime::measure(adapter, &work_dir))
                .transpose()
            {
                Ok(Some(report)) => (report.workloads, report.environment, None),
                Ok(None) => (Vec::new(), None, None),
                Err(error) if policy == AdapterPolicy::BestEffort => {
                    (Vec::new(), None, Some(error.to_string()))
                }
                Err(error) => return Err(error),
            };
            survey_snapshot(
                paths,
                tree,
                &snapshot,
                workloads,
                environment,
                adapter_error,
                &catalog,
            )
        };
        match pytest {
            Some(pytest) => self.select.print_with_pytest_capture(
                default,
                self.adapter.as_deref(),
                survey,
                header,
                pytest,
            ),
            None => self
                .select
                .print_with(default, self.adapter.as_deref(), survey, header),
        }
    }
}

/// Runs a static optimize survey without executing runtime workloads for `xpd audit`.
pub(crate) fn audit_survey(
    paths: &[PathBuf],
    tree: Tree<'_>,
    top: Option<&Path>,
    commit: &str,
) -> Result<ledger::AuditSurvey> {
    let catalog = QuestionCatalog::load(include_str!("../rules/xpd/optimize.yml"))?;
    let snapshot = SurveySnapshot::load(paths, tree, top, commit)?;
    Ok(ledger::AuditSurvey::from_output(survey_snapshot(
        paths,
        tree,
        &snapshot,
        Vec::new(),
        None,
        None,
        &catalog,
    )?))
}

/// Opens the persistent file-fact cache for `optimize`.
pub(crate) fn open_cache(paths: &[PathBuf], tree: Tree<'_>) -> TrackFileCache<Surveyed> {
    TrackFileCache::open(paths, tree, TrackRuleSet::Optimize)
}

/// Opens the narrowed optimize rule workspace for `needed` Python modules.
pub(crate) fn open_workspace(
    paths: &[PathBuf],
    tree: Tree<'_>,
    needed: &HashSet<&str>,
) -> Result<Workspace> {
    ledger::track_rules_workspace(paths, tree, TrackRuleSet::Optimize, Some(needed))
}

/// A source finding from a native syntax survey.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct SourceFinding {
    kind: Kind,
    line: usize,
    function: Option<String>,
    expression: String,
    evidence: Cow<'static, str>,
}

/// What one file gives the ledger.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Surveyed {
    shown: String,
    /// The path that names the file in the key of a finding, which is the same at another
    /// commit.
    named: String,
    lines: usize,
    python: Option<optimize_python::Facts>,
    source_findings: Vec<SourceFinding>,
    rules: Vec<(usize, String, String)>,
}

/// Extracts optimize findings from one already-parsed file in a shared [`SurveySnapshot`].
pub(crate) fn survey_file_parsed(
    file: &SurveyFile,
    root: &syntax::Root,
    rules: Option<(&Workspace, &ScanCache<'_>)>,
) -> Surveyed {
    let language = file.language;
    let text = file.text.as_ref();
    let path = file.path.as_path();
    let mut rule_hits = Vec::new();
    if let Some((workspace, cache)) = rules
        && LocalRuleLanguages::Ledger.allows(language)
        && (language == SupportLang::Python || workspace.catalog.project.is_some())
    {
        let linted = cache.report_parsed(
            source::File::on_disk(path),
            text,
            root,
            &workspace.settings,
            ReportMode::FindingsOnly,
        );
        for found in &linted.found {
            let issue = found.issue();
            let line = issue.position.map_or(1, |at| at.line);
            let rule = issue.id.to_string();
            if issue.severity != crate::severity::Severity::Error
                && PERFORMANCE_RULES.contains(&rule.as_str())
            {
                rule_hits.push((line, rule, issue.message));
            }
        }
    }
    Surveyed {
        named: file.named.clone(),
        shown: file.shown.clone(),
        lines: text.lines().count(),
        python: (language == SupportLang::Python).then(|| optimize_python::facts(path, root)),
        source_findings: if javascript::is_js_ts(language) {
            optimize_javascript::findings(root)
        } else if native_code::is_go_rust(language) {
            optimize_native::findings(root, language)
        } else {
            Vec::new()
        },
        rules: rule_hits,
    }
}

/// Aggregates per-file optimize outcomes into an [`ledger::AuditSurvey`] for `xpd enhance`.
pub(crate) fn finish_audit(surveyed: &[Surveyed]) -> Result<ledger::AuditSurvey> {
    let catalog = QuestionCatalog::load(include_str!("../rules/xpd/optimize.yml"))?;
    Ok(ledger::AuditSurvey::from_output(finish_survey(
        surveyed,
        Vec::new(),
        None,
        None,
        &catalog,
    )))
}

fn python_findings(surveyed: &[Surveyed]) -> Vec<Finding> {
    let mut findings = Vec::new();
    for file in surveyed {
        let Some(facts) = &file.python else {
            continue;
        };
        for local in &facts.local {
            findings.push(Finding {
                kind: local.kind,
                key: format!("{}\n{}", file.named, local.key),
                places: (local.lines.iter().collect::<BTreeSet<_>>().into_iter())
                    .map(|line| FindingPlace::line(&file.shown, *line))
                    .collect(),
                evidence: local.evidence.clone(),
                weight: local.weight,
            });
        }
    }
    findings
}

/// The rule issues from `xpd check` and any project rule packs on the surveyed files.
fn rule_findings(surveyed: &[Surveyed]) -> Vec<Finding> {
    let mut findings = Vec::new();
    for file in surveyed {
        for (line, rule, message) in &file.rules {
            findings.push(Finding {
                kind: Kind::RuleIssue,
                key: format!("{}\n{rule}\n{message}", file.named),
                places: vec![FindingPlace::line(&file.shown, *line)],
                evidence: format!("`{rule}`: {message}"),
                weight: 1,
            });
        }
    }
    findings
}

/// What was read and every finding of the files under `paths`, which `snapshot` lists and reads.
fn survey_snapshot(
    paths: &[PathBuf],
    tree: Tree<'_>,
    snapshot: &SurveySnapshot,
    workloads: Vec<runtime::Workload>,
    environment: Option<runtime::Environment>,
    adapter_error: Option<String>,
    catalog: &QuestionCatalog,
) -> Result<SurveyOutput<Kind, Read>> {
    let mut cache = open_cache(paths, tree);
    let active: Vec<&SurveyFile> = snapshot
        .files
        .iter()
        .filter(|file| !file.skip_mechanical())
        .collect();
    let mut slots: Vec<Option<Surveyed>> = Vec::with_capacity(active.len());
    let mut misses: Vec<(usize, &SurveyFile, String)> = Vec::new();
    for (idx, file) in active.iter().enumerate() {
        let key = file.cache_key();
        if let Some(cached) = cache.get(&key) {
            slots.push(Some(cached.clone()));
        } else {
            slots.push(None);
            misses.push((idx, *file, key));
        }
    }
    if !misses.is_empty() {
        let has_python = misses
            .iter()
            .any(|(_, file, _)| file.language == SupportLang::Python);
        let needed: HashSet<&str> = misses
            .par_iter()
            .filter(|(_, file, _)| file.language == SupportLang::Python)
            .flat_map_iter(|(_, file, _)| pack::source_modules(&file.text))
            .collect();
        let workspace = has_python
            .then(|| open_workspace(paths, tree, &needed))
            .transpose()?;
        let scan_cache = workspace.as_ref().map(Workspace::scan_cache);
        let lint = workspace.as_ref().zip(scan_cache.as_ref());
        let computed: Vec<(usize, String, Surveyed)> = misses
            .into_par_iter()
            .map(|(idx, file, key)| {
                let root = syntax::parse_as(&file.text, file.language);
                (idx, key, survey_file_parsed(file, &root, lint))
            })
            .collect();
        let mut updates = Vec::with_capacity(computed.len());
        for (idx, key, item) in computed {
            updates.push((key, item.clone()));
            slots[idx] = Some(item);
        }
        cache.save_updates(updates);
    }
    let surveyed: Vec<Surveyed> = slots.into_iter().flatten().collect();
    Ok(finish_survey(
        &surveyed,
        workloads,
        environment,
        adapter_error,
        catalog,
    ))
}

fn finish_survey(
    surveyed: &[Surveyed],
    workloads: Vec<runtime::Workload>,
    environment: Option<runtime::Environment>,
    adapter_error: Option<String>,
    catalog: &QuestionCatalog,
) -> SurveyOutput<Kind, Read> {
    let mut findings = rule_findings(surveyed);
    findings.extend(python_findings(surveyed));
    let by_path: BTreeMap<_, _> = surveyed
        .iter()
        .map(|file| (file.shown.as_str(), file))
        .collect();
    let mut entities = BTreeSet::new();
    for file in surveyed {
        for local in &file.source_findings {
            let function = local.function.as_deref().unwrap_or("<module>");
            let entity = format!("{}:{function}", file.named);
            entities.insert((entity.clone(), file.named.clone()));
            findings.push(Finding {
                kind: local.kind,
                key: format!("{entity}\n{}", local.expression),
                places: vec![FindingPlace::line(&file.shown, local.line)],
                evidence: local.evidence.as_ref().to_owned(),
                weight: 1,
            });
        }
    }
    for place in findings.iter().flat_map(|finding| &finding.places) {
        let Some(file) = by_path.get(place.path.as_str()) else {
            continue;
        };
        let Some(line) = place.line else { continue };
        let Some(facts) = &file.python else { continue };
        if let Some((name, _, _)) = facts
            .functions
            .iter()
            .filter(|(_, start, end)| (*start..=*end).contains(&line))
            .min_by_key(|(_, start, end)| end - start)
        {
            entities.insert((format!("{}:{name}", file.named), file.named.clone()));
        }
    }
    for function in workloads.iter().flat_map(|workload| &workload.functions) {
        if function.cpu_share >= 0.05
            && !Path::new(&function.file).is_absolute()
            && !function.file.starts_with(['<', '~'])
        {
            let file = function.file.clone();
            entities.insert((format!("{file}:{}", function.name), file));
        }
    }
    let bench_hints = std::env::current_dir()
        .map(|cwd| crate::doctor::bench_hints(&cwd))
        .unwrap_or_default();
    SurveyOutput::new(
        Read {
            files: surveyed.len(),
            python: surveyed.iter().filter(|file| file.python.is_some()).count(),
            lines: surveyed.iter().map(|file| file.lines).sum(),
            workloads,
            environment,
            adapter_error,
            bench_hints,
        },
        ledger::named(findings),
        catalog.checklist(entities, "function"),
    )
}
