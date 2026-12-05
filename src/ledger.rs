//! The ledger that `xpd untangle` and `xpd optimize` print: the findings of a codebase by group
//! and kind, each with an id that it keeps at another commit, and the count of each kind, which
//! measures a round of work.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ffi::OsStr;
use std::fmt::Write as _;
use std::fs;
use std::hash::{Hash, Hasher as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use anyhow::{Context, Result};
use ast_grep_core::Language;
use ast_grep_language::SupportLang;
use clap::ValueEnum;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use siphasher::sip::SipHasher13;

use crate::catalog::LocalRuleLanguages;
use crate::git;
use crate::style::Style;
use crate::workspace::Workspace;

pub(crate) mod adapter_runner;
mod chart_evidence;
pub(crate) use chart_evidence::{MIN_REASON_LEN, MIN_WRONG_EXCEPTION_LEN, is_substantive_reason};
pub(crate) mod durable;
mod durable_store;
pub(crate) mod fact_cache;
mod feature_evidence;
pub(crate) mod gate_judge;
pub(crate) mod gix_source;
mod model_evidence;
mod orchestration;
mod packages;
pub(crate) mod packets;
pub(crate) use packages::{MISSING_PACKAGE_POLICY, WorkflowPackages};
pub(crate) mod python_ast;
mod question_catalog;
mod run_journal;
mod run_probes;
pub(crate) mod run_stage;
pub(crate) use durable_store::{RecordedDebt, recorded_ledger_debt};
pub(crate) use question_catalog::QuestionCatalog;
pub(crate) use run_journal::Goal;
pub(crate) mod salsa_db;
pub(crate) mod survey_engine;
pub(crate) mod survey_snapshot;
pub(crate) mod twins;
pub(crate) mod workflow_registry;
pub(crate) use workflow_registry::WorkflowId;

use crate::optimize::pytest_capture::PytestCapture;
use crate::output::Format;
use workflow_registry::{
    BlockingPolicy, ChecklistPolicy, FeatureEvidencePolicy, HeadMeasurementPolicy,
};

impl Serialize for WorkflowId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for WorkflowId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        raw.parse().map_err(serde::de::Error::custom)
    }
}

/// How many places of a finding the text shows. The JSON holds every place.
const PLACES_SHOWN: usize = 3;

/// What a finding of one command is. The kinds of a command are in groups, and the ledger
/// lists the groups in the order of `GROUPS`.
pub(crate) trait LedgerKind:
    Copy + Ord + Hash + std::fmt::Debug + Serialize + ValueEnum + Send + Sync + 'static
{
    type Group: Copy + Ord + std::fmt::Debug + Serialize + Send + Sync;

    const GROUPS: &'static [Self::Group];

    /// The registered workflow identity for findings of this kind.
    const WORKFLOW: WorkflowId;
    const GOALS: &'static [Goal] = &[Goal::Shorter, Goal::Faster, Goal::Both, Goal::Design];

    fn source_rule(self) -> Option<&'static str> {
        None
    }

    fn source_rule_for(self, _places: &[FindingPlace]) -> Option<&'static str> {
        self.source_rule()
    }

    fn tier(self) -> Option<&'static str> {
        None
    }

    fn group(self) -> Self::Group;

    /// Whether a finding of this kind may stop a recorded run and `xpd audit --strict-clean`.
    /// The workflow registry decides it for every kind, so no kind answers for itself.
    fn blocks(self) -> bool {
        Self::WORKFLOW.blocks(&self.name())
    }

    /// The line that the text prints above the kinds of `group`.
    fn heading(group: Self::Group) -> &'static str;

    fn name(self) -> String {
        self.to_possible_value()
            .expect("no kind is skipped")
            .get_name()
            .to_owned()
    }
}

/// One place of a finding. Lines count from 1.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) struct FindingPlace {
    pub(crate) path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) line: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) end_line: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) column: Option<usize>,
}

impl FindingPlace {
    pub(crate) fn file(path: &str) -> Self {
        Self {
            path: path.to_owned(),
            line: None,
            end_line: None,
            column: None,
        }
    }

    pub(crate) fn line(path: &str, line: usize) -> Self {
        Self {
            line: Some(line),
            ..Self::file(path)
        }
    }

    pub(crate) fn lines(path: &str, (line, end_line): (usize, usize)) -> Self {
        Self {
            line: Some(line),
            end_line: Some(end_line),
            ..Self::file(path)
        }
    }

    pub(crate) fn text(&self) -> String {
        match (self.line, self.end_line) {
            (Some(line), Some(end)) => format!("{}:{line}-{end}", self.path),
            (Some(line), None) => format!("{}:{line}", self.path),
            _ => self.path.clone(),
        }
    }
}

/// One entry of the ledger.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct LedgerFinding<K> {
    pub(crate) kind: K,
    /// What the finding is about, without a line or a count, so that the same finding has the
    /// same key at another commit.
    #[serde(skip)]
    pub(crate) key: String,
    pub(crate) places: Vec<FindingPlace>,
    /// What was measured, as one sentence.
    pub(crate) evidence: String,
    /// How strong the evidence is among findings of the same kind. The strongest come first.
    #[serde(skip)]
    pub(crate) weight: usize,
}

/// A finding as the ledger lists it.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct LedgerEntry<K> {
    /// The name of the finding, which it keeps at another commit as long as its files keep
    /// their paths. Of two findings that are alike in one file, the first in the file has the
    /// first id.
    pub(crate) id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) tier: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) source_rule: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) model: Option<String>,
    /// The id that xpd 0.55.0 and older gave this finding, from [`legacy_id`]. A run that one
    /// of them recorded cites these ids, and its import rewrites each one to `id`.
    #[serde(skip)]
    pub(crate) legacy_id: String,
    /// With `--since`: whether the commit had no finding of this id.
    #[serde(rename = "new", skip_serializing_if = "Option::is_none")]
    fresh: Option<bool>,
    #[serde(flatten)]
    pub(crate) finding: LedgerFinding<K>,
}

impl<K> LedgerEntry<K> {
    /// The finding on one line: its id, `new` when the commit of `--since` did not have it,
    /// its first places and its evidence.
    pub(crate) fn text(&self) -> String {
        let finding = &self.finding;
        let mut places: Vec<_> = (finding
            .places
            .iter()
            .take(PLACES_SHOWN)
            .map(FindingPlace::text))
        .collect();
        if finding.places.len() > PLACES_SHOWN {
            places.push(format!("{} more", finding.places.len() - PLACES_SHOWN));
        }
        let fresh = if self.fresh == Some(true) { " new" } else { "" };
        let rule = self
            .source_rule
            .as_deref()
            .map_or_else(String::new, |rule| format!("[{rule}] "));
        format!(
            "{}{fresh}  {}  {rule}{}",
            self.id,
            places.join(", "),
            finding.evidence
        )
    }
}

/// The findings by group, kind and strength, each with its id.
pub(crate) fn named<K: LedgerKind>(mut findings: Vec<LedgerFinding<K>>) -> Vec<LedgerEntry<K>> {
    findings.sort_by(|a, b| {
        (
            a.kind.group(),
            a.kind,
            std::cmp::Reverse(a.weight),
            &a.places,
        )
            .cmp(&(
                b.kind.group(),
                b.kind,
                std::cmp::Reverse(b.weight),
                &b.places,
            ))
    });
    let mut alike: HashMap<(K, String), usize> = HashMap::new();
    (findings.into_iter())
        .map(|finding| {
            let nth = alike
                .entry((finding.kind, finding.key.clone()))
                .or_default();
            *nth += 1;
            LedgerEntry {
                id: finding_id(&finding.kind.name(), &finding.key, *nth),
                tier: finding.kind.tier(),
                source_rule: finding
                    .kind
                    .source_rule_for(&finding.places)
                    .map(str::to_owned),
                model: None,
                legacy_id: legacy_id(&finding.kind.name(), &finding.key, *nth),
                fresh: None,
                finding,
            }
        })
        .collect()
}

/// The key of the id hash. It is fixed, so that every build gives a finding the same id.
const ID_KEY: [u8; 16] = *b"xpd ledger id v1";

/// The id of the `nth` finding of `kind` with `key`: SipHash-1-3 under `ID_KEY`, cut to 32 bits.
/// Each part goes in as its length and its bytes, in little-endian order, so that the id is the
/// same on every target and does not depend on how `Hash` writes a value.
pub(crate) fn finding_id(kind: &str, key: &str, nth: usize) -> String {
    let mut hasher = SipHasher13::new_with_key(&ID_KEY);
    for part in [kind.as_bytes(), key.as_bytes()] {
        hasher.write(&u64::try_from(part.len()).unwrap_or(u64::MAX).to_le_bytes());
        hasher.write(part);
    }
    hasher.write(&u64::try_from(nth).unwrap_or(u64::MAX).to_le_bytes());
    format!("{:08x}", hasher.finish() & 0xffff_ffff)
}

/// One per-figure judgment question tracked alongside mechanical findings in a ledger run.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct ChecklistEntry {
    pub(crate) id: String,
    pub(crate) file: String,
    pub(crate) figure: String,
    pub(crate) kind: String,
    pub(crate) question: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) book: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) tier: Option<String>,
    pub(crate) page: u32,
    pub(crate) principle: String,
    pub(crate) text: String,
    pub(crate) look: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(crate) requires_na: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) answer: Option<serde_json::Value>,
}

/// One static finding captured by `xpd audit`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AuditFinding {
    pub(crate) id: String,
    pub(crate) kind: String,
    pub(crate) place: String,
    pub(crate) evidence: String,
}

/// Compact static survey snapshot consumed by `xpd audit`.
#[derive(Debug, Default)]
pub(crate) struct AuditSurvey {
    pub(crate) findings: Vec<AuditFinding>,
    /// The findings of kinds that do not block, which no run or audit counts.
    pub(crate) advice: Vec<AuditFinding>,
    pub(crate) checklist_items: usize,
}

impl AuditSurvey {
    /// Extracts stable finding IDs, kind names, places, evidence, and checklist count.
    pub(crate) fn from_output<K: LedgerKind, R>(output: SurveyOutput<K, R>) -> Self {
        let compact = |entries: Vec<LedgerEntry<K>>| -> Vec<AuditFinding> {
            (entries.into_iter())
                .map(|entry| {
                    let place = entry
                        .finding
                        .places
                        .first()
                        .map_or_else(String::new, FindingPlace::text);
                    AuditFinding {
                        id: entry.id,
                        kind: entry.finding.kind.name(),
                        place,
                        evidence: entry.finding.evidence,
                    }
                })
                .collect()
        };
        Self {
            findings: compact(output.findings),
            advice: compact(output.advice),
            checklist_items: output.checklist.len(),
        }
    }
}

/// What a ledger survey returns: what it read, its mechanical findings, and any checklist items.
#[derive(Debug)]
pub(crate) struct SurveyOutput<K, R> {
    pub(crate) read: R,
    pub(crate) findings: Vec<LedgerEntry<K>>,
    /// The findings of kinds that do not block, which no run or audit counts.
    pub(crate) advice: Vec<LedgerEntry<K>>,
    pub(crate) checklist: Vec<ChecklistEntry>,
}

#[derive(Debug)]
pub(crate) struct ChecklistOwner {
    file: String,
    requires_na: bool,
}

type ChecklistOwners = BTreeMap<String, ChecklistOwner>;

fn checklist_files(owners: ChecklistOwners) -> BTreeMap<String, String> {
    owners
        .into_iter()
        .map(|(id, owner)| (id, owner.file))
        .collect()
}

impl<K: LedgerKind, R> SurveyOutput<K, R> {
    /// Sorts what a survey found by the blocking rule of its workflow: the kinds that may stop
    /// a run stay findings and the rest become advice. A workflow that blocks on proven kinds
    /// only asks no checklist question, because no oracle can prove an answer wrong.
    pub(crate) fn new(read: R, found: Vec<LedgerEntry<K>>, checklist: Vec<ChecklistEntry>) -> Self {
        let (findings, advice) = (found.into_iter()).partition(|entry| entry.finding.kind.blocks());
        let spec = K::WORKFLOW.spec();
        let checklist = match (spec.blocking, spec.checklist) {
            (BlockingPolicy::ProvenKinds, ChecklistPolicy::ModuleQuestions) => Vec::new(),
            _ => checklist,
        };
        Self {
            read,
            findings,
            advice,
            checklist,
        }
    }
}

impl<K, R> SurveyOutput<K, R> {
    pub(crate) fn checklist_owners(&self) -> ChecklistOwners {
        self.checklist
            .iter()
            .map(|entry| {
                (
                    entry.id.clone(),
                    ChecklistOwner {
                        file: entry.file.clone(),
                        requires_na: entry.requires_na,
                    },
                )
            })
            .collect()
    }
}

/// The id that xpd 0.55.0 and older gave the `nth` finding of `kind` with `key`: the standard
/// library's `DefaultHasher` over the three, cut to 32 bits. The standard library may change
/// that hash in another Rust release, so only the import of an old journal uses it.
fn legacy_id(kind: &str, key: &str, nth: usize) -> String {
    let mut hasher = std::hash::DefaultHasher::new();
    (kind, key, nth).hash(&mut hasher);
    format!("{:08x}", hasher.finish() & 0xffff_ffff)
}

/// A read-only view of the files of a repository at a commit, or of its working tree.
/// `GixSource` implements it over the git object database, and `FsSource` over the files on
/// disk. Paths are relative to the top of the repository, and object ids are full hex ids in
/// the object format of the repository.
pub(crate) trait ContentSource: std::fmt::Debug + Send + Sync {
    /// The full id of the commit that `rev`, such as `HEAD`, `main` or a hash, names.
    #[expect(dead_code, reason = "the surveys that call it come in the next slice")]
    fn resolve_commit(&self, rev: &str) -> Result<String>;

    /// The code files under `paths` at `commit`, or in the working tree when it is `None`,
    /// each as its path, the id of its blob and its language.
    fn list_code_files(
        &self,
        paths: &[PathBuf],
        commit: Option<&str>,
    ) -> Result<Vec<(String, String, SupportLang)>>;

    /// The text of the blob `blob_oid`, which is the file at `rel_path`.
    fn read_blob(&self, rel_path: &str, blob_oid: &str) -> Result<Arc<str>>;

    /// The paths that each of the last `max_commits` commits without a merge changed, from
    /// `commit` back, newest first.
    #[expect(dead_code, reason = "the surveys that call it come in the next slice")]
    fn commit_history(&self, commit: &str, max_commits: usize) -> Result<Vec<Vec<String>>>;
}

/// How many findings of one kind there are.
#[derive(Debug, Serialize)]
struct KindCount<K> {
    kind: K,
    count: usize,
    /// The count at the commit of `--since`.
    #[serde(skip_serializing_if = "Option::is_none")]
    was: Option<usize>,
}

#[derive(Debug, Serialize)]
#[serde(bound(serialize = "K: LedgerKind"))]
struct GroupCount<K: LedgerKind> {
    group: K::Group,
    count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    was: Option<usize>,
    kinds: Vec<KindCount<K>>,
}

#[derive(Debug, Serialize)]
#[serde(bound(serialize = "K: LedgerKind"))]
pub(crate) struct Summary<K: LedgerKind> {
    pub(crate) count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    was: Option<usize>,
    /// With `--since`: the findings of today that the commit did not have.
    #[serde(rename = "new", skip_serializing_if = "Option::is_none")]
    fresh: Option<usize>,
    /// With `--since`: the findings of the commit that are gone today.
    #[serde(skip_serializing_if = "Option::is_none")]
    fixed: Option<usize>,
    groups: Vec<GroupCount<K>>,
}

impl<K: LedgerKind> Summary<K> {
    /// Iterates over `(kind, count)` across all groups in this summary.
    pub(crate) fn kind_counts(&self) -> impl Iterator<Item = (K, usize)> + '_ {
        self.groups
            .iter()
            .flat_map(|group| group.kinds.iter().map(|entry| (entry.kind, entry.count)))
    }
}

/// The count of each kind and group, with the counts of `before` beside them.
fn summary<K: LedgerKind>(
    findings: &[LedgerEntry<K>],
    before: Option<&[LedgerEntry<K>]>,
) -> Summary<K> {
    let count = |findings: &[LedgerEntry<K>], kind: K| {
        findings
            .iter()
            .filter(|entry| entry.finding.kind == kind)
            .count()
    };
    let groups: Vec<GroupCount<K>> = (K::GROUPS.iter())
        .map(|&group| {
            let kinds: Vec<KindCount<K>> = (K::value_variants().iter())
                .filter(|kind| kind.group() == group)
                .map(|&kind| KindCount {
                    kind,
                    count: count(findings, kind),
                    was: before.map(|before| count(before, kind)),
                })
                .collect();
            GroupCount {
                group,
                count: kinds.iter().map(|kind| kind.count).sum(),
                was: before.map(|_| kinds.iter().filter_map(|kind| kind.was).sum()),
                kinds,
            }
        })
        .collect();
    Summary {
        count: findings.len(),
        was: before.map(<[LedgerEntry<K>]>::len),
        fresh: None,
        fixed: None,
        groups,
    }
}

/// The findings a run lists: the kinds that were asked for, and the most of each kind.
#[derive(Debug, Clone, Copy)]
struct Listed<'k, K> {
    /// Every kind when empty.
    kinds: &'k [K],
    /// 0 lists every finding.
    limit: usize,
}

impl<K: LedgerKind> Listed<'_, K> {
    fn selects(&self, kind: K) -> bool {
        self.kinds.is_empty() || self.kinds.contains(&kind)
    }

    fn of(&self, findings: Vec<LedgerEntry<K>>) -> Vec<LedgerEntry<K>> {
        let mut listed: HashMap<K, usize> = HashMap::new();
        (findings.into_iter())
            .filter(|entry| self.selects(entry.finding.kind))
            .filter(|entry| {
                let count = listed.entry(entry.finding.kind).or_default();
                *count += 1;
                self.limit == 0 || *count <= self.limit
            })
            .collect()
    }
}

/// The arguments of a command of the ledger.
#[derive(Debug, clap::Args)]
#[command(args_conflicts_with_subcommands = true)]
pub(crate) struct Select<K: LedgerKind, A: clap::Subcommand = run_stage::Action> {
    /// A stage of a refactor run, which xpd records in the git folder of the repository.
    #[command(subcommand)]
    action: Option<A>,
    /// Files or directories (directories respect .gitignore).
    #[arg(default_value = ".")]
    paths: Vec<PathBuf>,
    /// List only the findings of these kinds, separated by commas.
    #[arg(long, value_enum, value_delimiter = ',')]
    kind: Vec<K>,
    /// The most findings to list of each kind, strongest first. 0 lists every finding.
    #[arg(long, default_value_t = 20)]
    limit: usize,
    /// Count the findings at this commit too, and print each count beside the count of today.
    #[arg(long, value_name = "COMMIT")]
    since: Option<String>,
    /// Group findings and checklist items by owning module or shared cause.
    #[arg(long, value_enum, default_value_t = packets::GroupBy::None)]
    group_by: packets::GroupBy,
    /// Emit one 1-indexed deterministic context-budgeted review packet for the Nth cluster.
    #[arg(long, value_name = "N")]
    packet: Option<usize>,
    /// Maximum source lines included across excerpts inside a `--packet` view.
    #[arg(long, default_value_t = 300, value_name = "LINES")]
    budget_lines: usize,
    /// Include checklist review items for every surveyed module, not only modules with findings.
    #[arg(long)]
    all_modules: bool,
    /// Output format. Default: text on a terminal, json otherwise.
    #[arg(long, value_enum, global = true)]
    format: Option<Format>,
}

/// How a survey handles a runtime adapter failure: ad-hoc scans keep static findings while
/// recorded runs fail so a broken adapter cannot forge a clean gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AdapterPolicy {
    BestEffort,
    Required,
}

impl<K: LedgerKind, A: clap::Subcommand> Select<K, A> {
    /// Splits the arguments into the stage the command line names, if any, and the same
    /// arguments with a ledger stage that `ledger_stage` picks out of it.
    pub(crate) fn split_stage<B>(
        self,
        ledger_stage: impl FnOnce(A) -> Result<run_stage::Action, B>,
    ) -> (Option<B>, Select<K>) {
        let (other, action) = match self.action.map(ledger_stage) {
            Some(Ok(action)) => (None, Some(action)),
            Some(Err(other)) => (Some(other), None),
            None => (None, None),
        };
        let ledger = Select {
            action,
            paths: self.paths,
            kind: self.kind,
            limit: self.limit,
            since: self.since,
            group_by: self.group_by,
            packet: self.packet,
            budget_lines: self.budget_lines,
            all_modules: self.all_modules,
            format: self.format,
        };
        (other, ledger)
    }
}

impl<K: LedgerKind> Select<K> {
    /// Output format flag passed on the command line, if any.
    pub(crate) fn format_override(&self) -> Option<Format> {
        self.format
    }

    /// Selected paths from the command line.
    pub(crate) fn paths(&self) -> &[PathBuf] {
        &self.paths
    }

    /// Prints the ledger of the paths, or runs a stage of a ledger run, forwarding an optional
    /// runtime `adapter` and any per-figure checklist items returned by `survey`.
    pub(crate) fn print_with<R: Serialize>(
        self,
        default: Format,
        adapter: Option<&str>,
        survey: impl Fn(
            &[PathBuf],
            Tree<'_>,
            Option<&Path>,
            &str,
            Option<&str>,
            AdapterPolicy,
        ) -> Result<SurveyOutput<K, R>>,
        header: impl FnOnce(&Ledger<K, R>) -> String,
    ) -> Result<ExitCode> {
        self.print_ledger(default, adapter, survey, header, |_| true, None)
    }

    /// Prints the ledger of standalone `xpd optimize` with the recorded pytest run of
    /// `--pytest-capture` beside it. A ledger stage takes no capture.
    pub(crate) fn print_with_pytest_capture<R: Serialize>(
        self,
        default: Format,
        adapter: Option<&str>,
        survey: impl Fn(
            &[PathBuf],
            Tree<'_>,
            Option<&Path>,
            &str,
            Option<&str>,
            AdapterPolicy,
        ) -> Result<SurveyOutput<K, R>>,
        header: impl FnOnce(&Ledger<K, R>) -> String,
        pytest: PytestCapture,
    ) -> Result<ExitCode> {
        anyhow::ensure!(
            self.action.is_none(),
            "--pytest-capture is only available on standalone `xpd optimize`, not a ledger stage"
        );
        self.print_ledger(default, adapter, survey, header, |_| true, Some(pytest))
    }

    /// Prints a ledger with Python package suggestions only when the survey needs them.
    pub(crate) fn print_with_package_probe<R: Serialize>(
        self,
        default: Format,
        adapter: Option<&str>,
        survey: impl Fn(
            &[PathBuf],
            Tree<'_>,
            Option<&Path>,
            &str,
            Option<&str>,
            AdapterPolicy,
        ) -> Result<SurveyOutput<K, R>>,
        header: impl FnOnce(&Ledger<K, R>) -> String,
        needs_python_packages: impl FnOnce(&R) -> bool,
    ) -> Result<ExitCode> {
        self.print_ledger(
            default,
            adapter,
            survey,
            header,
            needs_python_packages,
            None,
        )
    }

    fn print_ledger<R: Serialize>(
        self,
        default: Format,
        adapter: Option<&str>,
        survey: impl Fn(
            &[PathBuf],
            Tree<'_>,
            Option<&Path>,
            &str,
            Option<&str>,
            AdapterPolicy,
        ) -> Result<SurveyOutput<K, R>>,
        header: impl FnOnce(&Ledger<K, R>) -> String,
        needs_python_packages: impl FnOnce(&R) -> bool,
        pytest: Option<PytestCapture>,
    ) -> Result<ExitCode> {
        if let Some(action) = self.action {
            return run_stage::run_ledger_action(action, self.format.unwrap_or(default), survey);
        }
        let spec = K::WORKFLOW.spec();
        anyhow::ensure!(
            spec.checklist == ChecklistPolicy::ModuleQuestions || !self.all_modules,
            "--all-modules is only available for module-question workflows (discover, dspy, harden, untangle, optimize)"
        );
        let top = git_repository(&self.paths[0]);
        let recorded = if spec.feature_evidence == FeatureEvidencePolicy::FoldAblation {
            top.as_deref()
                .map(feature_evidence::RecordedFeatureList::open)
                .transpose()?
                .flatten()
        } else {
            None
        };
        let paths = recorded
            .as_ref()
            .filter(|_| self.paths == [Path::new(".")])
            .map_or(self.paths.as_slice(), |run| run.paths.as_slice());
        let explicit = adapter;
        let adapter = explicit.or_else(|| recorded.as_ref().and_then(|run| run.adapter.as_deref()));
        let files = Tree {
            top: top.as_deref(),
            shown_from: None,
        };
        let mut output = survey(
            paths,
            files,
            top.as_deref(),
            "HEAD",
            adapter,
            AdapterPolicy::BestEffort,
        )?;
        if let Some(run) = &recorded {
            run.annotate(
                explicit.is_none().then_some(&output.read),
                &mut output.checklist,
            )?;
        }
        let review_scope = if self.all_modules {
            run_probes::ModuleReviewScope::AllModules
        } else {
            run_probes::ModuleReviewScope::FindingsOnly
        };
        let coverage = enrich_module_checklist(
            K::WORKFLOW,
            review_scope,
            paths,
            files,
            top.as_deref(),
            &mut output.checklist,
        )?;
        let before = survey_since(
            self.since.as_deref(),
            &self.paths[0],
            paths,
            top.as_deref(),
            spec.head,
            adapter,
            &survey,
        )?;
        let listed = Listed {
            kinds: &self.kind,
            limit: self.limit,
        };
        let probe_root = probe_root_for(top.as_deref(), &self.paths[0]);
        let packages = needs_python_packages(&output.read)
            .then(|| packages::WorkflowPackages::probe(K::WORKFLOW, probe_root))
            .flatten();
        let raw_findings = output.findings.clone();
        let all_checklist = output.checklist.clone();
        let mut ledger = Ledger::new(
            output.read,
            output.findings,
            output.advice,
            output.checklist,
            packages,
            before,
            listed,
        );
        ledger.coverage = coverage;
        ledger.pytest = pytest;
        print_ledger_output(
            &mut ledger,
            &raw_findings,
            &all_checklist,
            LedgerView {
                group_by: self.group_by,
                packet: self.packet,
                budget_lines: self.budget_lines,
                format: self.format.unwrap_or(default),
                probe_root,
                listed,
            },
            header,
        )
    }
}

fn probe_root_for<'a>(top: Option<&'a Path>, first_path: &'a Path) -> &'a Path {
    top.unwrap_or_else(|| {
        if first_path.is_dir() {
            first_path
        } else {
            first_path.parent().unwrap_or_else(|| Path::new("."))
        }
    })
}

fn survey_since<K: LedgerKind, R>(
    since: Option<&str>,
    anchor_path: &Path,
    paths: &[PathBuf],
    top: Option<&Path>,
    head_policy: HeadMeasurementPolicy,
    adapter: Option<&str>,
    survey: &impl Fn(
        &[PathBuf],
        Tree<'_>,
        Option<&Path>,
        &str,
        Option<&str>,
        AdapterPolicy,
    ) -> Result<SurveyOutput<K, R>>,
) -> Result<Option<(String, Vec<LedgerEntry<K>>)>> {
    let Some(commit) = since else {
        return Ok(None);
    };
    let top = top.with_context(|| {
        format!(
            "{} is in no git repository, which --since needs",
            anchor_path.display()
        )
    })?;
    let commit = if head_policy == HeadMeasurementPolicy::CleanSinceParent
        && commit == "HEAD"
        && crate::git::output(top, &["diff", "HEAD", "--quiet"]).is_ok()
        && crate::git::output(top, &["rev-parse", "--verify", "HEAD^"]).is_ok()
    {
        "HEAD^".to_owned()
    } else {
        commit.to_owned()
    };
    let run_since = |then: &[PathBuf], files: Tree<'_>, resolved: &str| {
        Ok(survey(
            then,
            files,
            Some(top),
            resolved,
            adapter,
            AdapterPolicy::BestEffort,
        )?
        .findings)
    };
    let then = if adapter.is_none() {
        at_commit_in_memory(paths, top, &commit, run_since)?
    } else {
        at_commit(paths, top, &commit, run_since)?
    };
    Ok(Some((commit, then.unwrap_or_default())))
}

#[derive(Clone, Copy)]
struct LedgerView<'a, K> {
    group_by: packets::GroupBy,
    packet: Option<usize>,
    budget_lines: usize,
    format: Format,
    probe_root: &'a Path,
    listed: Listed<'a, K>,
}

fn enrich_module_checklist(
    workflow: WorkflowId,
    review_scope: run_probes::ModuleReviewScope,
    paths: &[PathBuf],
    files: Tree<'_>,
    top: Option<&Path>,
    checklist: &mut Vec<ChecklistEntry>,
) -> Result<Option<packets::ReviewCoverage>> {
    let active_review = (workflow.spec().checklist == ChecklistPolicy::ModuleQuestions)
        .then(|| top.and_then(|repo| durable_store::active_run_review(repo, workflow)))
        .flatten();
    if review_scope == run_probes::ModuleReviewScope::AllModules
        || active_review.as_ref().is_some_and(|(all, _)| *all)
    {
        QuestionCatalog::expand_all_modules(workflow, paths, files, top, "HEAD", checklist)?;
    }
    let mut answered_ids = BTreeSet::new();
    if let Some((_, answered)) = &active_review {
        for item in checklist.iter_mut() {
            if let Some(record) = answered.get(&item.id) {
                answered_ids.insert(item.id.clone());
                if item.answer.is_none() {
                    item.answer = serde_json::to_value(record).ok();
                }
            }
        }
    }
    Ok(packets::ReviewCoverage::from_checklist(
        checklist,
        &answered_ids,
    ))
}

fn print_ledger_output<K: LedgerKind, R: Serialize>(
    ledger: &mut Ledger<K, R>,
    raw_findings: &[LedgerEntry<K>],
    all_checklist: &[ChecklistEntry],
    view: LedgerView<'_, K>,
    header: impl FnOnce(&Ledger<K, R>) -> String,
) -> Result<ExitCode> {
    let selected_findings: Vec<LedgerEntry<K>> = raw_findings
        .iter()
        .filter(|entry| view.listed.selects(entry.finding.kind))
        .cloned()
        .collect();
    if let Some(index) = view.packet {
        let effective_group = if view.group_by == packets::GroupBy::None {
            packets::GroupBy::Module
        } else {
            view.group_by
        };
        let mut clusters =
            packets::build_clusters(&selected_findings, all_checklist, effective_group);
        if effective_group == packets::GroupBy::Module
            && let Some(capture) = ledger.pytest.as_ref()
        {
            packets::merge_pytest_modules(&mut clusters, capture);
        }
        let packet = packets::build_packet(
            K::WORKFLOW,
            effective_group,
            &clusters,
            index,
            view.budget_lines,
            view.probe_root,
        )?;
        let header_text = header(ledger);
        ledger.packet = Some(packet);
        match view.format {
            Format::Json => println!("{}", serde_json::to_string(ledger)?),
            Format::Text => {
                if let Some(packet) = &ledger.packet {
                    print!("{}", packets::render_packet_text(&header_text, packet));
                }
            }
        }
        return Ok(ExitCode::SUCCESS);
    }
    if ledger.truncated {
        eprintln!(
            "xpd: output truncated by --limit {} (showing {} of {} findings); pass --limit 0 to list every finding",
            view.listed.limit, ledger.shown, ledger.total
        );
    }
    if view.group_by != packets::GroupBy::None {
        let mut clusters =
            packets::build_clusters(&selected_findings, all_checklist, view.group_by);
        if view.group_by == packets::GroupBy::Module
            && let Some(capture) = ledger.pytest.as_ref()
        {
            packets::merge_pytest_modules(&mut clusters, capture);
        }
        ledger.clusters = Some(clusters);
    }
    match view.format {
        Format::Json => println!("{}", serde_json::to_string(ledger)?),
        Format::Text => print!("{}", ledger.text(&header(ledger), view.listed)),
    }
    Ok(ExitCode::SUCCESS)
}

/// What a command of the ledger prints. `R` says what the run read.
#[derive(Debug, Serialize)]
#[serde(bound(serialize = "K: LedgerKind, R: Serialize"))]
pub(crate) struct Ledger<K: LedgerKind, R> {
    pub(crate) read: R,
    /// The commit that `was` counts.
    #[serde(skip_serializing_if = "Option::is_none")]
    since: Option<String>,
    pub(crate) summary: Summary<K>,
    /// Whether the per-kind limit omitted any selected findings.
    pub(crate) truncated: bool,
    /// Number of findings in the output list.
    pub(crate) shown: usize,
    /// Number of findings matching the selected kinds before limiting.
    pub(crate) total: usize,
    /// The strongest findings of each kind, up to the limit.
    findings: Vec<LedgerEntry<K>>,
    /// The findings of kinds that do not block, up to the limit. No run or audit counts them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    advice: Vec<LedgerEntry<K>>,
    /// Number of advice findings before limiting.
    advice_total: usize,
    /// With `--since`: the findings of the commit that are gone today, up to the limit.
    #[serde(skip_serializing_if = "Option::is_none")]
    fixed: Option<Vec<LedgerEntry<K>>>,
    /// Remaining judgment questions scoped per figure, omitted for commands without a checklist.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) checklist: Vec<ChecklistEntry>,
    /// Installed versus missing recommended packages for workflows that suggest Python libraries.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) packages: Option<packages::WorkflowPackages>,
    /// Grouped findings and checklist clusters when `--group-by` is set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) clusters: Option<Vec<packets::FindingCluster>>,
    /// One context-budgeted review packet when `--packet` is set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) packet: Option<packets::ReviewPacket>,
    /// Deterministic module and checklist review coverage counters.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) coverage: Option<packets::ReviewCoverage>,
    /// With `xpd optimize --pytest-capture`: the recorded pytest run, read without running it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) pytest: Option<PytestCapture>,
}

impl<K: LedgerKind, R> Ledger<K, R> {
    /// The ledger of `findings`. `since` holds the commit of `--since` and the findings the
    /// files had at it.
    fn new(
        read: R,
        mut findings: Vec<LedgerEntry<K>>,
        advice: Vec<LedgerEntry<K>>,
        checklist: Vec<ChecklistEntry>,
        packages: Option<packages::WorkflowPackages>,
        since: Option<(String, Vec<LedgerEntry<K>>)>,
        listed: Listed<'_, K>,
    ) -> Self {
        let (since, before) = since.unzip();
        let mut fixed = None;
        if let Some(before) = &before {
            let had: HashSet<&str> = before.iter().map(|entry| entry.id.as_str()).collect();
            for entry in &mut findings {
                entry.fresh = Some(!had.contains(entry.id.as_str()));
            }
            let has: HashSet<&str> = findings.iter().map(|entry| entry.id.as_str()).collect();
            fixed = Some(
                (before.iter())
                    .filter(|entry| !has.contains(entry.id.as_str()))
                    .cloned()
                    .collect::<Vec<_>>(),
            );
        }
        let mut summary = summary(&findings, before.as_deref());
        summary.fresh = (before.is_some()).then(|| {
            findings
                .iter()
                .filter(|entry| entry.fresh == Some(true))
                .count()
        });
        summary.fixed = fixed.as_ref().map(Vec::len);
        let total = findings
            .iter()
            .filter(|entry| listed.selects(entry.finding.kind))
            .count();
        let findings = listed.of(findings);
        let shown = findings.len();
        Self {
            read,
            since,
            summary,
            truncated: shown < total,
            shown,
            total,
            findings,
            advice_total: advice.len(),
            advice: listed.of(advice),
            fixed: fixed.map(|fixed| listed.of(fixed)),
            checklist,
            packages,
            clusters: None,
            packet: None,
            coverage: None,
            pytest: None,
        }
    }

    /// The count of today with the count, the fixed and the new findings of `--since` behind
    /// it, for the first line of the text.
    pub(crate) fn count(&self) -> String {
        let summary = &self.summary;
        match (summary.was, summary.fixed, summary.fresh) {
            (Some(was), Some(fixed), Some(fresh)) => {
                format!(
                    "{} findings (was {was}, {fixed} fixed, {fresh} new)",
                    summary.count
                )
            }
            _ => format!("{} findings", summary.count),
        }
    }

    /// The ledger as text, below the lines of `header`.
    fn text(&self, header: &str, listed: Listed<'_, K>) -> String {
        let mut text = header.to_owned();
        if let Some(coverage) = self.coverage {
            let _ = writeln!(text, "{}", coverage.summary_line());
        }
        if let Some(clusters) = &self.clusters {
            text.push_str(&packets::render_clusters_text(clusters));
            if let Some(packages) = &self.packages {
                packages.write_text(&mut text);
            }
            return text;
        }
        let was = |was: Option<usize>| was.map_or_else(String::new, |was| format!(" (was {was})"));
        for group in &self.summary.groups {
            let _ = writeln!(
                text,
                "\n{}: {}{}",
                K::heading(group.group),
                group.count,
                was(group.was)
            );
            for kind in &group.kinds {
                if kind.count == 0 && kind.was.unwrap_or(0) == 0 {
                    continue;
                }
                let tier_tag = kind
                    .kind
                    .tier()
                    .map_or_else(String::new, |tier| format!(" [{tier}]"));
                let _ = writeln!(
                    text,
                    "  {}{tier_tag}: {}{}",
                    kind.kind.name(),
                    kind.count,
                    was(kind.was)
                );
                let shown: Vec<_> = (self.findings.iter())
                    .filter(|entry| entry.finding.kind == kind.kind)
                    .collect();
                for entry in &shown {
                    let _ = writeln!(text, "    {}", entry.text());
                }
                if listed.selects(kind.kind) && shown.len() < kind.count {
                    let _ = writeln!(
                        text,
                        "    and {} more with --kind {} --limit 0",
                        kind.count - shown.len(),
                        kind.kind.name()
                    );
                }
            }
        }
        if self.advice_total > 0 {
            let _ = writeln!(
                text,
                "\nAdvice, which no run or audit counts: {}",
                self.advice_total
            );
            for entry in &self.advice {
                let _ = writeln!(text, "  {}  {}", entry.finding.kind.name(), entry.text());
            }
        }
        if let (Some(fixed), Some(commit)) = (&self.fixed, &self.since) {
            let _ = writeln!(
                text,
                "\nFixed since {commit}: {}",
                self.summary.fixed.unwrap_or(0)
            );
            for entry in fixed {
                let _ = writeln!(text, "  {}  {}", entry.finding.kind.name(), entry.text());
            }
        }
        if !self.checklist.is_empty() {
            let _ = writeln!(text, "\nChecklist: {} items", self.checklist.len());
            for item in &self.checklist {
                if item.page == 0 {
                    let _ = writeln!(text, "  {}  {}", item.id, item.text);
                    if let Some(answer) = &item.answer {
                        let verdict = answer["verdict"].as_str().unwrap_or_default();
                        let reason = answer["reason"].as_str().unwrap_or_default();
                        let _ = writeln!(text, "    {verdict}: {reason}");
                    }
                    continue;
                }
                let source = match &item.book {
                    Some(book) => format!("{book}, page {}", item.page),
                    None => format!("page {}", item.page),
                };
                let _ = writeln!(
                    text,
                    "  {}  {} ({}, {source})  {}",
                    item.id, item.figure, item.principle, item.text
                );
            }
        }
        if let Some(packages) = &self.packages {
            packages.write_text(&mut text);
        }
        text
    }
}

/// The top folder of the git repository that holds `path`. `None` outside a repository.
pub(crate) fn git_repository(path: &Path) -> Option<PathBuf> {
    let folder = if path.is_dir() {
        path
    } else {
        path.parent()
            .filter(|folder| !folder.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
    };
    let top = git::output(folder, &["rev-parse", "--show-toplevel"]).ok()?;
    fs::canonicalize(top.trim_end_matches(['\r', '\n'])).ok()
}

/// The folders that the files of a survey are in.
#[derive(Clone, Copy)]
pub(crate) struct Tree<'p> {
    /// The folder that the paths of the history start from. `None` outside a repository.
    pub(crate) top: Option<&'p Path>,
    /// The folder that the printed paths start from, for the copy of a commit, whose files are
    /// in a temporary folder. `None` prints each path as it was given.
    pub(crate) shown_from: Option<&'p Path>,
}

impl Tree<'_> {
    /// The path of the file at `path` below the top of the repository, as git writes it.
    pub(crate) fn tracked(&self, absolute: &Path) -> Option<String> {
        self.top
            .and_then(|top| absolute.strip_prefix(top).ok())
            .map(|below| below.to_string_lossy().replace('\\', "/"))
    }

    /// The path as the ledger prints it, without the `./` of a walk that starts in this folder.
    pub(crate) fn shown(&self, path: &Path) -> String {
        let below = (self.shown_from).and_then(|from| path.strip_prefix(from).ok());
        let path = below.unwrap_or(path);
        path.strip_prefix(".").unwrap_or(path).display().to_string()
    }
}

/// A folder that is removed when the value is dropped.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Surveys `paths` as they were at `commit` directly from the git object database without
/// checking files out to disk. Safe whenever no external process needs a checked-out worktree.
pub(crate) fn at_commit_in_memory<T>(
    paths: &[PathBuf],
    top: &Path,
    commit: &str,
    survey: impl FnOnce(&[PathBuf], Tree<'_>, &str) -> Result<T>,
) -> Result<Option<T>> {
    let resolved = git::output(
        top,
        &["rev-parse", "--verify", &format!("{commit}^{{commit}}")],
    )
    .with_context(|| format!("{commit} names no commit"))?;
    let resolved = resolved.trim();
    let source = gix_source::GixSource::open(top);
    let then: Vec<PathBuf> = (paths.iter())
        .filter_map(|path| {
            let below = fs::canonicalize(path)
                .ok()
                .or_else(|| std::path::absolute(path).ok())?;
            let rel = below.strip_prefix(top).ok()?;
            source.has_entry_at(resolved, rel).then(|| top.join(rel))
        })
        .collect();
    if then.is_empty() {
        return Ok(None);
    }
    let here = std::env::current_dir().and_then(fs::canonicalize).ok();
    let files = Tree {
        top: Some(top),
        shown_from: here.as_deref(),
    };
    survey(&then, files, resolved).map(Some)
}

/// What `survey` returns for the files under `paths` as they were at `commit`. `survey` gets
/// the paths in a copy of the commit, the folders of that copy and the full hash of the commit.
/// `None` when the commit holds none of the paths. The files of the commit are written to a
/// folder of their own through an index of their own, so the working tree and the index of the
/// repository stay as they are.
pub(crate) fn at_commit<T>(
    paths: &[PathBuf],
    top: &Path,
    commit: &str,
    survey: impl FnOnce(&[PathBuf], Tree<'_>, &str) -> Result<T>,
) -> Result<Option<T>> {
    let resolved = git::output(
        top,
        &["rev-parse", "--verify", &format!("{commit}^{{commit}}")],
    )
    .with_context(|| format!("{commit} names no commit"))?;
    let resolved = resolved.trim();
    let scratch = Scratch(std::env::temp_dir().join(format!("xpd-ledger-{}", std::process::id())));
    let tree = scratch.0.join("tree");
    fs::create_dir_all(&tree).with_context(|| format!("cannot create {}", tree.display()))?;
    let index = scratch.0.join("index");
    let env: [(&str, &OsStr); 1] = [("GIT_INDEX_FILE", index.as_os_str())];
    git::output_with(top, &["read-tree", resolved], &env)?;
    let prefix = format!("--prefix={}/", tree.display());
    git::output_with(top, &["checkout-index", "--all", &prefix], &env)?;
    let then: Vec<PathBuf> = (paths.iter())
        .filter_map(|path| {
            let below = fs::canonicalize(path).ok()?;
            Some(tree.join(below.strip_prefix(top).ok()?))
        })
        .filter(|path| path.exists())
        .collect();
    if then.is_empty() {
        return Ok(None);
    }
    let here = std::env::current_dir().and_then(fs::canonicalize).ok();
    let shown_from = (here.as_deref())
        .and_then(|here| here.strip_prefix(top).ok())
        .map_or_else(|| tree.clone(), |below| tree.join(below));
    let files = Tree {
        top: Some(&tree),
        shown_from: Some(&shown_from),
    };
    survey(&then, files, resolved).map(Some)
}

/// A language whose files hold code. A data, markup, or Python type-stub (`.pyi`) file repeats
/// its structure by nature and carries no runtime code, so its copies and changes say nothing
/// about the design.
pub(super) fn code(path: &Path) -> Option<SupportLang> {
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("pyi"))
    {
        return None;
    }
    SupportLang::from_path(path).filter(|language| {
        !matches!(
            language,
            SupportLang::Json
                | SupportLang::Yaml
                | SupportLang::Html
                | SupportLang::Css
                | SupportLang::Markdown
        )
    })
}

/// The files of code under `paths`, in path order. A folder that cannot be read is named on
/// stderr, and the rest of the project is still read.
pub(crate) fn walk_code_files(paths: &[PathBuf]) -> Vec<(PathBuf, SupportLang)> {
    let (first, rest) = paths.split_first().expect("clap gives a default path");
    let mut walk = ignore::WalkBuilder::new(first);
    for path in rest {
        walk.add(path);
    }
    let mut files = Vec::new();
    for entry in walk.build() {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                eprintln!("xpd: {error}");
                continue;
            }
        };
        if entry.file_type().is_some_and(|kind| kind.is_file())
            && let Some(language) = code(entry.path())
        {
            files.push((entry.into_path(), language));
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    files.dedup_by(|a, b| a.0 == b.0);
    files
}
/// Opens a workflow-narrowed rule workspace using the ledger language policy and active modules.
pub(crate) fn workflow_rules_workspace(
    paths: &[PathBuf],
    tree: Tree<'_>,
    selection: &crate::pack::WorkflowRuleSelection<'_>,
    needed: Option<&HashSet<&str>>,
) -> Result<Workspace> {
    Workspace::open_workflow_rules(
        rules_workspace_root(paths, tree),
        LocalRuleLanguages::Ledger,
        selection,
        needed,
    )
    .or_else(|_| Workspace::bundled_workflow(Style::Default, selection, needed))
}

/// Opens a track-narrowed rule workspace using the ledger language policy and active modules.
pub(crate) fn track_rules_workspace(
    paths: &[PathBuf],
    tree: Tree<'_>,
    track: crate::pack::TrackRuleSet,
    needed: Option<&HashSet<&str>>,
) -> Result<Workspace> {
    Workspace::open_track_rules(
        rules_workspace_root(paths, tree),
        LocalRuleLanguages::Ledger,
        track,
        needed,
    )
    .or_else(|_| Workspace::bundled_track(Style::Default, track, needed))
}

pub(crate) fn analysis_pack_workspace(
    paths: &[PathBuf],
    tree: Tree<'_>,
    module: &str,
) -> Result<Workspace> {
    Workspace::open_ledger_pack(rules_workspace_root(paths, tree), module)
        .or_else(|_| Workspace::bundled(Style::Default))
}

pub(crate) fn rules_workspace_root(paths: &[PathBuf], tree: Tree<'_>) -> PathBuf {
    tree.top
        .map(Path::to_path_buf)
        .or_else(|| {
            let first = paths.first()?;
            let absolute = fs::canonicalize(first).ok()?;
            Some(if absolute.is_dir() {
                absolute
            } else {
                absolute.parent().unwrap_or(&absolute).to_path_buf()
            })
        })
        .unwrap_or_else(|| PathBuf::from("."))
}

/// Runs a static adapter-less survey function and converts its output for `xpd audit`.
pub(crate) fn audit_survey_with<K, R, F>(
    paths: &[PathBuf],
    tree: Tree<'_>,
    top: Option<&Path>,
    commit: &str,
    survey: F,
) -> Result<AuditSurvey>
where
    K: LedgerKind,
    F: FnOnce(
        &[PathBuf],
        Tree<'_>,
        Option<&Path>,
        &str,
        Option<&str>,
        AdapterPolicy,
    ) -> Result<SurveyOutput<K, R>>,
{
    Ok(AuditSurvey::from_output(survey(
        paths,
        tree,
        top,
        commit,
        None,
        AdapterPolicy::BestEffort,
    )?))
}

/// Prints a workflow's YAML checklist catalog, rule IDs, and package readiness in text or JSON.
pub(crate) fn print_catalog_questions<C, I, S>(
    workflow: WorkflowId,
    catalog: &C,
    checklist: &QuestionCatalog,
    rules: I,
    format: Format,
) -> Result<ExitCode>
where
    C: Serialize,
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let cwd = std::env::current_dir().unwrap_or_default();
    let packages = WorkflowPackages::probe(workflow, &cwd);
    if matches!(format, Format::Json) {
        #[derive(Serialize)]
        struct CatalogQuestionsOutput<'a, T: Serialize> {
            #[serde(flatten)]
            catalog: &'a T,
            #[serde(skip_serializing_if = "Option::is_none")]
            packages: Option<WorkflowPackages>,
        }
        println!(
            "{}",
            serde_json::to_string(&CatalogQuestionsOutput { catalog, packages })?
        );
        return Ok(ExitCode::SUCCESS);
    }
    let _ = checklist.print(format)?;
    let rule_names: Vec<_> = rules.into_iter().map(|r| r.as_ref().to_owned()).collect();
    println!("Rules\n  {}", rule_names.join("\n  "));
    if let Some(packages) = packages {
        let mut text = String::new();
        packages.write_text(&mut text);
        print!("{text}");
    }
    Ok(ExitCode::SUCCESS)
}

/// Parameters for scanning one Python file against a pack's rule-to-kind mapping.
pub(crate) struct PackScanTarget<'a> {
    pub(crate) file: &'a str,
    pub(crate) shown: &'a str,
    pub(crate) absolute: &'a Path,
    pub(crate) text: &'a str,
    pub(crate) weight: usize,
}

/// Runs rule-pack analysis on one already-parsed Python file using a shared `ScanCache`.
pub(crate) fn scan_pack_rule_findings<K: Copy>(
    workspace: &Workspace,
    scan_cache: &crate::scan::ScanCache<'_>,
    rules: &BTreeMap<String, K>,
    parsed_root: &crate::syntax::Root,
    target: &PackScanTarget<'_>,
) -> Vec<(LedgerFinding<K>, String)> {
    let linted = scan_cache.report_parsed(
        crate::source::File {
            path: Path::new(target.file),
            disk: Some(target.absolute),
        },
        target.text,
        parsed_root,
        &workspace.settings,
        crate::scan::ReportMode::FindingsOnly,
    );
    let parsed = parsed_root.root();
    linted
        .found
        .into_iter()
        .filter_map(|found| {
            let range = found.range.clone();
            let issue = found.into_issue();
            let rule = issue.id.to_string();
            let kind = *rules.get(&rule)?;
            let anchor = parsed
                .dfs()
                .find(|node| node.range() == range && node.is_named())
                .map_or_else(
                    || target.text[range.clone()].to_owned(),
                    |node| {
                        let syntax = node
                            .dfs()
                            .filter(|part| part.children().len() == 0 && part.kind() != "comment")
                            .map(|part| part.text().into_owned())
                            .collect::<Vec<_>>()
                            .join(" ");
                        python_ast::scope_qualified_name(&node, &syntax)
                    },
                );
            let mut place = FindingPlace::file(target.shown);
            if let Some(position) = issue.position {
                place.line = Some(position.line);
                place.column = Some(position.column);
            }
            let finding = LedgerFinding {
                kind,
                key: format!("{}\n{rule}\n{anchor}", target.file),
                places: vec![place],
                evidence: issue.message,
                weight: target.weight,
            };
            Some((finding, rule))
        })
        .collect()
}

/// Converts a single lint issue into a line-anchored ledger finding.
pub(crate) fn finding_from_issue<K>(
    kind: K,
    shown: &str,
    tracked: &str,
    issue: &crate::report::Issue,
) -> LedgerFinding<K> {
    let rule = &issue.id;
    LedgerFinding {
        kind,
        key: format!("{tracked}\n{rule}\n{}", issue.message),
        places: vec![FindingPlace::line(
            shown,
            issue.position.map_or(1, |position| position.line),
        )],
        evidence: format!("`{rule}` ({}): {}", issue.severity, issue.message),
        weight: 1,
    }
}
