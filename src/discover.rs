//! `xpd discover`: the names, strings and modules that one text search does not find.

pub(crate) mod conventions;
mod javascript_discover;
mod javascript_exports;
mod name_collision;
mod native_discover;
mod native_exports;

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Result;
use ast_grep_language::SupportLang;
use clap::ValueEnum;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::javascript;
use crate::ledger::fact_cache::{CachedFinding, TrackFileCache};
use crate::ledger::gix_source::Listing;
use crate::ledger::survey_snapshot::{SurveyFile, SurveySnapshot};
use crate::ledger::{
    self, FindingPlace, Ledger, QuestionCatalog, Select, SurveyOutput, Tree, WorkflowId,
};
use crate::output::Format;
use crate::pack::TrackRuleSet;
use crate::scan::{ReportMode, ScanCache};
use crate::workspace::Workspace;
use crate::{native_code, source, syntax};

use name_collision::{NameCounts, PublicDefinitions};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Group {
    Names,
    Search,
    Types,
}

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, ValueEnum,
)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Kind {
    /// Two or more modules define the same public name.
    NameCollision,
    GenericVerbName,
    VagueModuleName,
    ModulePrivateName,
    ImportAlias,
    WildcardImport,
    InterpolatedKey,
    HasattrProbe,
    ErrorMessagePrefix,
    DeprecatedWithoutDecorator,
    IdWithoutNewtype,
}

impl ledger::LedgerKind for Kind {
    type Group = Group;

    const WORKFLOW: WorkflowId = WorkflowId::Discover;
    const GOALS: &'static [ledger::Goal] = &[ledger::Goal::Design];
    const GROUPS: &'static [Group] = &[Group::Names, Group::Search, Group::Types];

    fn source_rule(self) -> Option<&'static str> {
        match self {
            Self::NameCollision => None,
            Self::GenericVerbName => Some("python/generic-verb-name"),
            Self::VagueModuleName => Some("python/vague-module-name"),
            Self::ModulePrivateName => Some("python/module-private-name"),
            Self::ImportAlias => Some("python/import-alias"),
            Self::WildcardImport => Some("python/wildcard-import"),
            Self::InterpolatedKey => Some("python/interpolated-key"),
            Self::HasattrProbe => Some("python/hasattr-probe"),
            Self::ErrorMessagePrefix => Some("python/error-message-prefix"),
            Self::DeprecatedWithoutDecorator => Some("python/deprecated-without-decorator"),
            Self::IdWithoutNewtype => Some("python/id-without-newtype"),
        }
    }

    fn source_rule_for(self, places: &[FindingPlace]) -> Option<&'static str> {
        places
            .iter()
            .any(|place| source::is_python(std::path::Path::new(&place.path)))
            .then(|| self.source_rule())
            .flatten()
    }

    fn group(self) -> Group {
        match self {
            Self::NameCollision
            | Self::GenericVerbName
            | Self::VagueModuleName
            | Self::ModulePrivateName
            | Self::ImportAlias
            | Self::WildcardImport => Group::Names,
            Self::InterpolatedKey
            | Self::HasattrProbe
            | Self::ErrorMessagePrefix
            | Self::DeprecatedWithoutDecorator => Group::Search,
            Self::IdWithoutNewtype => Group::Types,
        }
    }

    fn heading(group: Group) -> &'static str {
        match group {
            Group::Names => "Names that one search does not find",
            Group::Search => "Strings and dead ends that a search misses",
            Group::Types => "Types that let a caller swap arguments",
        }
    }
}

impl Kind {
    /// The kind of a finding of the rule `rule`, or `None` when the rule is not about search.
    fn of_rule(rule: &str) -> Option<Self> {
        Self::value_variants()
            .iter()
            .copied()
            .find(|kind| ledger::LedgerKind::source_rule(*kind) == Some(rule))
    }
}

/// What a survey read: the files, and how many public names one module alone defines.
#[derive(Debug, Serialize)]
struct Read {
    files: usize,
    #[serde(flatten)]
    names: NameCounts,
}

/// Find names, strings and modules that one text search does not find.
///
/// A name that two modules define, a function named only with a verb, a module named after a
/// role, a name built with an f-string and an error message that starts with a value each make a
/// search land in the wrong place or nowhere. `xpd discover start` records a run that gates each
/// fix on those findings and on the project's checks.
#[derive(Debug, clap::Args)]
pub(crate) struct DiscoverArgs {
    #[command(flatten)]
    select: Select<Kind>,
    #[arg(long)]
    questions: bool,
}

impl DiscoverArgs {
    pub(crate) fn run(self, default: Format) -> Result<ExitCode> {
        let catalog = QuestionCatalog::load(include_str!("../rules/xpd/discover.yml"))?;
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
                let names = ledger.read.names;
                format!(
                    "xpd discover: {} in {} files, {} of {} public names defined once\n",
                    ledger.count(),
                    ledger.read.files,
                    names.defined_once,
                    names.public_names
                )
            },
        )
    }
}

/// Runs a static discover survey for `xpd audit`.
pub(crate) fn audit_survey(
    paths: &[PathBuf],
    tree: Tree<'_>,
    top: Option<&std::path::Path>,
    commit: &str,
) -> Result<ledger::AuditSurvey> {
    let catalog = QuestionCatalog::load(include_str!("../rules/xpd/discover.yml"))?;
    let snapshot = SurveySnapshot::load(paths, tree, top, commit)?;
    Ok(ledger::AuditSurvey::from_output(survey_snapshot(
        paths, tree, &snapshot, &catalog,
    )?))
}

/// Opens the persistent file-fact cache for `discover`.
pub(crate) fn open_cache(paths: &[PathBuf], tree: Tree<'_>) -> TrackFileCache<CachedFileOutcome> {
    TrackFileCache::open(paths, tree, TrackRuleSet::Discover)
}

/// Opens the narrowed discover rule workspace.
pub(crate) fn open_workspace(paths: &[PathBuf], tree: Tree<'_>) -> Result<Workspace> {
    ledger::track_rules_workspace(paths, tree, TrackRuleSet::Discover, None)
}

/// Language bucket for public-definition name collision tracking.
#[derive(Clone, Copy, Serialize, Deserialize)]
enum DefinitionBucket {
    Python,
    JavaScript,
    Go,
    Rust,
}

/// Serializable cached per-file discover findings and public definitions.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct CachedFileOutcome {
    shown: String,
    named: String,
    findings: Vec<CachedFinding<Kind>>,
    bucket: DefinitionBucket,
    definitions: Vec<(String, usize)>,
}

/// Per-file discover survey output collected in parallel and folded in deterministic file order.
pub(crate) struct FileOutcome {
    shown: String,
    named: String,
    findings: Vec<ledger::LedgerFinding<Kind>>,
    bucket: DefinitionBucket,
    definitions: Vec<(String, usize)>,
}

impl FileOutcome {
    pub(crate) fn to_cached(&self) -> CachedFileOutcome {
        CachedFileOutcome {
            shown: self.shown.clone(),
            named: self.named.clone(),
            findings: self.findings.iter().map(CachedFinding::from).collect(),
            bucket: self.bucket,
            definitions: self.definitions.clone(),
        }
    }

    pub(crate) fn from_cached(cached: CachedFileOutcome) -> Self {
        Self {
            shown: cached.shown,
            named: cached.named,
            findings: cached.findings.into_iter().map(Into::into).collect(),
            bucket: cached.bucket,
            definitions: cached.definitions,
        }
    }
}

/// Extracts discover findings and public definitions from one already-parsed file.
pub(crate) fn survey_file_parsed(
    listing: &Listing,
    file: &SurveyFile,
    root: &syntax::Root,
    rules: Option<(&Workspace, &ScanCache<'_>)>,
) -> Option<FileOutcome> {
    let language = file.language;
    if language != SupportLang::Python
        && !javascript::is_js_ts(language)
        && !native_code::is_go_rust(language)
    {
        return None;
    }
    let path = file.path.as_path();
    let shown = file.shown.clone();
    let named = file.named.clone();
    let text = file.text.as_ref();
    let mut findings = Vec::new();
    let mut definitions = Vec::new();
    if javascript::is_js_ts(language) {
        if !javascript::is_test_file(path) {
            javascript_exports::public_definitions(&root.root(), |name, line| {
                definitions.push((name.to_owned(), line));
            });
        }
        push_source_findings(
            &mut findings,
            &named,
            &shown,
            text,
            javascript_discover::findings(root, path),
        );
        return Some(FileOutcome {
            shown,
            named,
            findings,
            bucket: DefinitionBucket::JavaScript,
            definitions,
        });
    }
    if native_code::is_go_rust(language) {
        let scope = if native_exports::is_test_file(listing, path, language) {
            native_discover::Scope::Test
        } else {
            native_discover::Scope::Production
        };
        if scope == native_discover::Scope::Production {
            native_exports::public_definitions(root, language, |name, line| {
                definitions.push((name.to_owned(), line));
            });
        }
        push_source_findings(
            &mut findings,
            &named,
            &shown,
            text,
            native_discover::findings(root, path, language, scope),
        );
        return Some(FileOutcome {
            shown,
            named,
            findings,
            bucket: if language == SupportLang::Go {
                DefinitionBucket::Go
            } else {
                DefinitionBucket::Rust
            },
            definitions,
        });
    }
    let (workspace, cache) = rules?;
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
        let Some(kind) = Kind::of_rule(&rule) else {
            continue;
        };
        let line = issue.position.map_or(1, |position| position.line);
        let code = text.lines().nth(line - 1).unwrap_or_default().trim();
        findings.push(ledger::LedgerFinding {
            kind,
            key: format!("{named}\n{rule}\n{code}"),
            places: vec![FindingPlace::line(&shown, line)],
            evidence: issue.message,
            weight: 1,
        });
    }
    name_collision::collect_python_definitions(path, root, |name, line| {
        definitions.push((name, line));
    });
    Some(FileOutcome {
        shown,
        named,
        findings,
        bucket: DefinitionBucket::Python,
        definitions,
    })
}

/// Aggregates per-file discover outcomes into an [`ledger::AuditSurvey`] for `xpd enhance`.
pub(crate) fn finish_audit(outcomes: Vec<FileOutcome>) -> Result<ledger::AuditSurvey> {
    let catalog = QuestionCatalog::load(include_str!("../rules/xpd/discover.yml"))?;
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
    let mut definitions = PublicDefinitions::default();
    let mut js_definitions = PublicDefinitions::default();
    let mut go_definitions = PublicDefinitions::default();
    let mut rust_definitions = PublicDefinitions::default();
    for outcome in outcomes {
        match outcome.bucket {
            DefinitionBucket::Python => {
                for (name, line) in outcome.definitions {
                    definitions.record_exact(&name, &outcome.shown, line);
                }
            }
            DefinitionBucket::JavaScript => {
                for (name, line) in outcome.definitions {
                    js_definitions.record(&name, &outcome.shown, line);
                }
            }
            DefinitionBucket::Go => {
                for (name, line) in outcome.definitions {
                    go_definitions.record(&name, &outcome.shown, line);
                }
            }
            DefinitionBucket::Rust => {
                for (name, line) in outcome.definitions {
                    rust_definitions.record(&name, &outcome.shown, line);
                }
            }
        }
        findings.extend(outcome.findings);
        tracked.insert(outcome.shown, outcome.named);
    }
    let (collisions, mut names) = definitions.collisions("");
    findings.extend(collisions);
    for (definitions, prefix) in [
        (js_definitions, "javascript\n"),
        (go_definitions, "go\n"),
        (rust_definitions, "rust\n"),
    ] {
        let (collisions, counts) = definitions.collisions(prefix);
        findings.extend(collisions);
        names.public_names += counts.public_names;
        names.defined_once += counts.defined_once;
    }
    catalog.modules(
        Read {
            files: tracked.len(),
            names,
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
        .filter(|file| {
            !file.skip_mechanical()
                && (file.language == SupportLang::Python
                    || javascript::is_js_ts(file.language)
                    || native_code::is_go_rust(file.language))
        })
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
        let has_python = misses
            .iter()
            .any(|(_, file, _)| file.language == SupportLang::Python);
        let workspace = has_python
            .then(|| open_workspace(paths, tree))
            .transpose()?;
        let scan_cache = workspace.as_ref().map(Workspace::scan_cache);
        let lint = workspace.as_ref().zip(scan_cache.as_ref());
        let computed: Vec<(usize, String, Option<FileOutcome>)> = misses
            .into_par_iter()
            .map(|(idx, file, key)| {
                let root = syntax::parse_as(&file.text, file.language);
                (
                    idx,
                    key,
                    survey_file_parsed(&snapshot.listing, file, &root, lint),
                )
            })
            .collect();
        let mut updates = Vec::with_capacity(computed.len());
        for (idx, key, outcome) in computed {
            if let Some(outcome) = outcome {
                updates.push((key, outcome.to_cached()));
                slots[idx] = Some(outcome);
            }
        }
        cache.save_updates(updates);
    }
    let outcomes: Vec<FileOutcome> = slots.into_iter().flatten().collect();
    Ok(finish_survey(outcomes, catalog))
}

fn push_source_findings(
    findings: &mut Vec<ledger::LedgerFinding<Kind>>,
    named: &str,
    shown: &str,
    text: &str,
    items: Vec<(Kind, usize, String)>,
) {
    for (kind, line, evidence) in items {
        let code = text.lines().nth(line - 1).unwrap_or_default().trim();
        findings.push(ledger::LedgerFinding {
            kind,
            key: format!("{named}\n{code}"),
            places: vec![FindingPlace::line(shown, line)],
            evidence,
            weight: 1,
        });
    }
}
