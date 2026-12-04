mod harden_javascript;
mod harden_native;
mod harden_python;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Result;
use ast_grep_language::SupportLang;
use clap::ValueEnum;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::catalog::LocalRuleLanguages;
use crate::ledger::fact_cache::{CachedFinding, TrackFileCache};
use crate::ledger::survey_snapshot::{SurveyFile, SurveySnapshot};
use crate::ledger::{
    self, FindingPlace, Ledger, QuestionCatalog, Select, SurveyOutput, Tree, WorkflowId,
};
use crate::output::Format;
use crate::pack::{self, TrackRuleSet};
use crate::scan::{ReportMode, ScanCache};
use crate::severity::Severity;
use crate::workspace::Workspace;
use crate::{javascript, native_code, source, syntax};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Group {
    SilentFailure,
    WaitsAndRetries,
    UnreliableTests,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, ValueEnum,
)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Kind {
    DualKeyFallback,
    FallbackOnException,
    RuleIssue,
    SleepOrRetry,
    DisabledTest,
    FlakyTest,
}

impl ledger::LedgerKind for Kind {
    type Group = Group;

    const WORKFLOW: WorkflowId = WorkflowId::Harden;
    const GOALS: &'static [ledger::Goal] = &[ledger::Goal::Design];
    const GROUPS: &'static [Group] = &[
        Group::SilentFailure,
        Group::WaitsAndRetries,
        Group::UnreliableTests,
    ];

    fn group(self) -> Group {
        match self {
            Self::DualKeyFallback | Self::FallbackOnException | Self::RuleIssue => {
                Group::SilentFailure
            }
            Self::SleepOrRetry => Group::WaitsAndRetries,
            Self::DisabledTest | Self::FlakyTest => Group::UnreliableTests,
        }
    }

    /// The kinds that relay a lint rule block, because the samples of the rule prove them.
    /// No oracle has measured a wait, a retry or a test that can fail by chance.
    fn blocks(self) -> bool {
        matches!(
            self,
            Self::DualKeyFallback | Self::FallbackOnException | Self::RuleIssue
        )
    }

    fn heading(group: Group) -> &'static str {
        match group {
            Group::SilentFailure => "Silent failure and reliability errors",
            Group::WaitsAndRetries => "Fixed waits and retries",
            Group::UnreliableTests => "Disabled or unreliable tests",
        }
    }
}

impl Kind {
    fn of_rule(rule: &str, severity: Severity) -> Option<Self> {
        match rule {
            "python/dual-key-fallback" => Some(Self::DualKeyFallback),
            "python/fallback-on-exception" => Some(Self::FallbackOnException),
            "python/test-skip" => Some(Self::DisabledTest),
            "python/test-sleep"
            | "python/test-rerun"
            | "python/test-suppressed-health-check"
            | "python/mock-import" => Some(Self::FlakyTest),
            "python/import-fallback"
            | "python/pass-through-function"
            | "python/vague-module-name"
            | "python/symbol-alias"
            | "python/getattr-shim"
            | "python/parameter-alias"
            | "python/defensive-type-coercion"
            | "python/import-alias"
            | "python/wildcard-import"
            | "python/hasattr-probe" => None,
            _ if severity == Severity::Error => Some(Self::RuleIssue),
            _ => None,
        }
    }
}

#[derive(Debug, Serialize)]
struct Read {
    files: usize,
}

/// Find silent failures, fixed waits, retries and unreliable tests.
#[derive(Debug, clap::Args)]
pub(crate) struct HardenArgs {
    #[command(flatten)]
    select: Select<Kind>,
    #[arg(long)]
    questions: bool,
}

impl HardenArgs {
    pub(crate) fn run(self, default: Format) -> Result<ExitCode> {
        let catalog = QuestionCatalog::load(include_str!("../rules/xpd/harden.yml"))?;
        if self.questions {
            return catalog.print(self.select.format_override().unwrap_or(default));
        }
        self.select.print_with(
            default,
            None,
            |paths, tree, top, commit, _, _| {
                let snapshot = SurveySnapshot::load(paths, tree, top, commit)?;
                survey_snapshot(paths, tree, &snapshot, &catalog)
            },
            |ledger: &Ledger<Kind, Read>| {
                format!(
                    "xpd harden: {} in {} files\n",
                    ledger.count(),
                    ledger.read.files
                )
            },
        )
    }
}

/// Runs a static harden survey for `xpd audit`.
pub(crate) fn audit_survey(
    paths: &[PathBuf],
    tree: Tree<'_>,
    top: Option<&std::path::Path>,
    commit: &str,
) -> Result<ledger::AuditSurvey> {
    let catalog = QuestionCatalog::load(include_str!("../rules/xpd/harden.yml"))?;
    let snapshot = SurveySnapshot::load(paths, tree, top, commit)?;
    Ok(ledger::AuditSurvey::from_output(survey_snapshot(
        paths, tree, &snapshot, &catalog,
    )?))
}

/// Opens the persistent file-fact cache for `harden`.
pub(crate) fn open_cache(paths: &[PathBuf], tree: Tree<'_>) -> TrackFileCache<CachedFileOutcome> {
    TrackFileCache::open(paths, tree, TrackRuleSet::Harden)
}

/// Opens the narrowed harden rule workspace for `needed` Python modules.
pub(crate) fn open_workspace(
    paths: &[PathBuf],
    tree: Tree<'_>,
    needed: &HashSet<&str>,
) -> Result<Workspace> {
    ledger::track_rules_workspace(paths, tree, TrackRuleSet::Harden, Some(needed))
}

/// Serializable cached per-file harden findings.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct CachedFileOutcome {
    shown: String,
    named: String,
    findings: Vec<CachedFinding<Kind>>,
}

/// Per-file harden survey output collected in parallel and folded in deterministic file order.
pub(crate) struct FileOutcome {
    shown: String,
    named: String,
    findings: Vec<ledger::LedgerFinding<Kind>>,
}

impl FileOutcome {
    pub(crate) fn to_cached(&self) -> CachedFileOutcome {
        CachedFileOutcome {
            shown: self.shown.clone(),
            named: self.named.clone(),
            findings: self.findings.iter().map(CachedFinding::from).collect(),
        }
    }

    pub(crate) fn from_cached(cached: CachedFileOutcome) -> Self {
        Self {
            shown: cached.shown,
            named: cached.named,
            findings: cached.findings.into_iter().map(Into::into).collect(),
        }
    }
}

/// Extracts harden findings from one already-parsed file in `snapshot`.
pub(crate) fn survey_file_parsed(
    file: &SurveyFile,
    root: &syntax::Root,
    rules: Option<(&Workspace, &ScanCache<'_>)>,
) -> FileOutcome {
    let path = file.path.as_path();
    let language = file.language;
    let text = file.text.as_ref();
    let shown = file.shown.clone();
    let named = file.named.clone();
    let mut findings = Vec::new();
    if let Some(evidence) = source_evidence_parsed(path, language, root) {
        findings.extend(
            evidence
                .into_iter()
                .map(|(kind, line, evidence)| ledger::LedgerFinding {
                    kind,
                    key: format!("{named}\n{evidence}"),
                    places: vec![FindingPlace::line(&shown, line)],
                    evidence,
                    weight: 1,
                }),
        );
        return FileOutcome {
            shown,
            named,
            findings,
        };
    }
    let is_python = language == SupportLang::Python;
    let in_test = source::is_test(path);
    let mut seen = HashSet::new();
    let mut emit = |kind, line, key, evidence, pattern, weight| {
        let scope = if is_python && kind == Kind::FlakyTest && in_test {
            harden_python::test_scope(root, line)
        } else {
            line
        };
        if seen.insert((kind, pattern, scope)) {
            findings.push(ledger::LedgerFinding {
                kind,
                key,
                places: vec![FindingPlace::line(&shown, line)],
                evidence,
                weight,
            });
        }
    };
    if let Some((workspace, cache)) = rules
        && LocalRuleLanguages::Ledger.allows(language)
        && (is_python || workspace.catalog.project.is_some())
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
            let rule = issue.id.to_string();
            let Some(kind) = Kind::of_rule(&rule, issue.severity) else {
                continue;
            };
            let line = issue.position.map_or(1, |position| position.line);
            let message = issue.message;
            let (key, evidence) = match kind {
                Kind::RuleIssue => (
                    format!("{named}\n{rule}\n{message}"),
                    format!("`{rule}`: {message}"),
                ),
                Kind::DualKeyFallback | Kind::FallbackOnException => {
                    let code = text.lines().nth(line - 1).unwrap_or_default().trim();
                    (
                        format!("{named}\n{rule}\n{code}"),
                        format!("`{rule}`: {message}"),
                    )
                }
                Kind::FlakyTest => (format!("{named}\n{rule}"), format!("`{rule}`: {message}")),
                _ => (format!("{named}\n{message}"), message),
            };
            let pattern = harden_python::rule_pattern(&rule)
                .unwrap_or(&rule)
                .to_owned();
            emit(kind, line, key, evidence, pattern, 1);
        }
    }
    if is_python {
        for (line, (kind, evidence, weight), pattern) in harden_python::findings(root, path) {
            let key = format!("{named}\n{evidence}");
            emit(kind, line, key, evidence, pattern.to_owned(), weight);
        }
    }
    FileOutcome {
        shown,
        named,
        findings,
    }
}

/// Aggregates per-file harden outcomes into an [`ledger::AuditSurvey`] for `xpd enhance`.
pub(crate) fn finish_audit(outcomes: Vec<FileOutcome>) -> Result<ledger::AuditSurvey> {
    let catalog = QuestionCatalog::load(include_str!("../rules/xpd/harden.yml"))?;
    Ok(ledger::AuditSurvey::from_output(finish_survey(
        outcomes, &catalog,
    )))
}

fn finish_survey(
    outcomes: Vec<FileOutcome>,
    catalog: &QuestionCatalog,
) -> SurveyOutput<Kind, Read> {
    let mut findings = Vec::new();
    let mut tracked = HashMap::with_capacity(outcomes.len());
    for outcome in outcomes {
        findings.extend(outcome.findings);
        tracked.insert(outcome.shown, outcome.named);
    }
    catalog.modules(
        Read {
            files: tracked.len(),
        },
        findings,
        |path| tracked.get(path).cloned(),
    )
}

fn survey_snapshot(
    paths: &[PathBuf],
    tree: Tree<'_>,
    snapshot: &SurveySnapshot,
    catalog: &QuestionCatalog,
) -> Result<SurveyOutput<Kind, Read>> {
    let mut cache = open_cache(paths, tree);
    let active: Vec<&SurveyFile> = snapshot
        .files
        .iter()
        .filter(|file| !file.skip_mechanical())
        .collect();
    let mut slots: Vec<Option<FileOutcome>> = Vec::with_capacity(active.len());
    let mut misses: Vec<(usize, &SurveyFile, String)> = Vec::new();
    for (idx, file) in active.iter().enumerate() {
        let key = file.cache_key();
        if let Some(cached) = cache.get(&key) {
            slots.push(Some(FileOutcome::from_cached(cached.clone())));
        } else {
            slots.push(None);
            misses.push((idx, *file, key));
        }
    }
    if !misses.is_empty() {
        let has_ledger_local_lang = misses
            .iter()
            .any(|(_, file, _)| LocalRuleLanguages::Ledger.allows(file.language));
        let needed: HashSet<&str> = misses
            .par_iter()
            .filter(|(_, file, _)| file.language == SupportLang::Python)
            .flat_map_iter(|(_, file, _)| pack::source_modules(&file.text))
            .collect();
        let workspace = has_ledger_local_lang
            .then(|| open_workspace(paths, tree, &needed))
            .transpose()?;
        let scan_cache = workspace.as_ref().map(Workspace::scan_cache);
        let lint = workspace.as_ref().zip(scan_cache.as_ref());
        let computed: Vec<(usize, String, FileOutcome)> = misses
            .into_par_iter()
            .map(|(idx, file, key)| {
                let root = syntax::parse_as(&file.text, file.language);
                (idx, key, survey_file_parsed(file, &root, lint))
            })
            .collect();
        let mut updates = Vec::with_capacity(computed.len());
        for (idx, key, outcome) in computed {
            updates.push((key, outcome.to_cached()));
            slots[idx] = Some(outcome);
        }
        cache.save_updates(updates);
    }
    let outcomes: Vec<FileOutcome> = slots.into_iter().flatten().collect();
    Ok(finish_survey(outcomes, catalog))
}

fn source_evidence_parsed(
    path: &std::path::Path,
    language: SupportLang,
    root: &syntax::Root,
) -> Option<Vec<(Kind, usize, String)>> {
    if javascript::is_js_ts(language) {
        Some(harden_javascript::findings(root, path))
    } else if native_code::is_go_rust(language) {
        Some(harden_native::findings(root, path, language))
    } else {
        None
    }
}
