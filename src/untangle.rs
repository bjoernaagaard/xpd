pub(crate) mod copies;
mod coupling_map;
mod dependency_cycles;
mod go_graph;
mod go_symbols;
mod history;
mod javascript_graph;
mod javascript_symbols;
pub(crate) mod lookalikes;
mod module_graph;
mod python_facts;
mod redundancy;
mod refactor;
mod rust_graph;
mod shared_state;
mod symbol_reach;
pub(crate) mod zones;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::Result;
use ast_grep_language::SupportLang;
use clap::ValueEnum;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::javascript;
use crate::ledger::fact_cache::TrackFileCache;
use crate::ledger::{
    self, FindingPlace, Ledger, LedgerFinding, LedgerKind, QuestionCatalog, Select, SurveyOutput,
    Tree, WorkflowId, twins,
};
use crate::output::Format;
use crate::pack::TrackRuleSet;
use crate::scan::{ReportMode, ScanCache};
use crate::source;
use crate::style::Style;
use crate::syntax;
use crate::workspace::Workspace;

use crate::ledger::gix_source::Listing;
use crate::ledger::survey_snapshot::{SurveyFile, SurveySnapshot};
pub(crate) use history::History;

type Finding = LedgerFinding<UntangleKind>;

/// The three ways to get the question wrong, and the code that stands outside the design.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum UntangleGroup {
    HiddenLink,
    NeedlessLink,
    Surplus,
    SpecialCase,
}

/// What a finding is.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, ValueEnum,
)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum UntangleKind {
    /// The same code is written out in more than one place.
    Copy,
    /// Two files change in the same commits, and no import joins them.
    ChangesTogether,
    /// Code writes state that another module or a function's callers depend on.
    SharedState,
    /// A module imports a module that changes at least twice as often as it does.
    VolatileImport,
    /// Modules import one another in a circle.
    ImportCycle,
    /// Code uses a private name of another module.
    PrivateReach,
    /// A module named `utils`, `helpers`, `config` or another role holds code with no single purpose.
    VagueModule,
    /// A function or method only passes its parameters to one call.
    PassThrough,
    /// A class, function, type, or public attribute is aliased under a second name.
    SymbolAlias,
    /// A module-level `__getattr__` hook or delegating proxy class hides real definitions behind runtime lookup.
    GetattrShim,
    /// A function keeps a legacy parameter alias alive through fallback assignment or `kwargs.pop`.
    ParameterAlias,
    /// No file mentions a function or class apart from its definition.
    Unreferenced,
    /// A production definition referenced only by test files.
    TestOnlyHelper,
    /// Every call gives a parameter the same value.
    ConstantParameter,
    /// A branch runs for one string value.
    OneValueBranch,
    /// One call alone passes a parameter that has a default.
    OneCallerParameter,
    NearCopy,
    /// Functions, classes or modules that are no copy and still do much the same work.
    LookAlike,
    DefaultArgument,
    /// A production module that no other surveyed file imports.
    OrphanedModule,
    /// A module that only re-exports names from other modules.
    FacadeModule,
    /// A helper module imported by only one non-test file.
    SingleUseModule,
    /// A large module whose top-level functions split into unrelated clusters.
    MixedResponsibilities,
    /// A module imports a symbol through a non-`__init__` module that merely re-exports it.
    ReexportHop,
    /// A function coerces a parameter in place with `isinstance` instead of accepting one type.
    DefensiveCoercion,
}

impl LedgerKind for UntangleKind {
    type Group = UntangleGroup;

    const GOALS: &'static [ledger::Goal] = &[ledger::Goal::Shorter, ledger::Goal::Design];

    const WORKFLOW: WorkflowId = WorkflowId::Untangle;

    const GROUPS: &'static [UntangleGroup] = &[
        UntangleGroup::HiddenLink,
        UntangleGroup::NeedlessLink,
        UntangleGroup::Surplus,
        UntangleGroup::SpecialCase,
    ];

    fn group(self) -> UntangleGroup {
        match self {
            Self::Copy
            | Self::NearCopy
            | Self::LookAlike
            | Self::ChangesTogether
            | Self::SharedState => UntangleGroup::HiddenLink,
            Self::VolatileImport
            | Self::ImportCycle
            | Self::PrivateReach
            | Self::VagueModule
            | Self::MixedResponsibilities
            | Self::ReexportHop => UntangleGroup::NeedlessLink,
            Self::DefaultArgument
            | Self::PassThrough
            | Self::SymbolAlias
            | Self::GetattrShim
            | Self::ParameterAlias
            | Self::Unreferenced
            | Self::TestOnlyHelper
            | Self::ConstantParameter
            | Self::OrphanedModule
            | Self::FacadeModule
            | Self::SingleUseModule => UntangleGroup::Surplus,
            Self::OneValueBranch | Self::OneCallerParameter | Self::DefensiveCoercion => {
                UntangleGroup::SpecialCase
            }
        }
    }

    fn heading(group: UntangleGroup) -> &'static str {
        match group {
            UntangleGroup::HiddenLink => {
                "Hidden links: pieces that must change together, where the code does not show it"
            }
            UntangleGroup::NeedlessLink => {
                "Needless links: pieces tied together that change for different reasons"
            }
            UntangleGroup::Surplus => "Surplus: pieces with no reason of their own to change",
            UntangleGroup::SpecialCase => {
                "Special cases: code for one situation, which the design did not account for"
            }
        }
    }
}

impl UntangleKind {
    /// The kind that a rule of the Python pack reports, for the rules that the ledger takes
    /// over from `xpd check`.
    fn of_rule(rule: &str) -> Option<Self> {
        match rule {
            "python/pass-through-function" => Some(Self::PassThrough),
            "python/symbol-alias" => Some(Self::SymbolAlias),
            "python/getattr-shim" => Some(Self::GetattrShim),
            "python/parameter-alias" => Some(Self::ParameterAlias),
            "python/defensive-type-coercion" => Some(Self::DefensiveCoercion),
            "python/vague-module-name" => Some(Self::VagueModule),
            _ => None,
        }
    }
}

/// What a run read.
#[derive(Debug, Clone, Copy, Serialize)]
struct Read {
    /// The files of code.
    files: usize,
    /// The Python files among them.
    python: usize,
    /// The commits of the history. 0 outside a git repository.
    commits: usize,
}

/// List the places where the code gets wrong which pieces change together.
///
/// It reads the files and the git history, and runs no code. Copies of code and files that
/// change in the same commits are found in every programming language ast-grep parses.
/// Imports are surveyed in Python, Go, Rust, JavaScript and TypeScript. Python also contributes
/// parameter and special-case findings. The JSON has `read`, `summary` with the
/// count of each kind, and `findings`, each with `kind`, `places` and `evidence`. The count is
/// the measure of a refactor: `--since` shows it at an earlier commit beside the count of today.
#[derive(Debug, clap::Args)]
#[command(after_long_help = "Examples:
  xpd untangle
  xpd untangle src/ --format json
  xpd untangle src/ --map
  xpd untangle --move pkg/old.py pkg/new.py --apply
  xpd untangle --inline-facade pkg/shim.py --apply
  xpd untangle --kind copy,changes-together --limit 0
  xpd untangle --since main")]
pub(crate) struct UntangleArgs {
    #[command(flatten)]
    select: Select<UntangleKind>,
    #[arg(long)]
    questions: bool,
    /// Print a Mermaid (or JSON with --format json) module coupling and health map for Python, Go, Rust, JavaScript, or TypeScript.
    #[arg(long)]
    map: bool,
    /// Mechanically move a Python module (`FROM TO`) and rewrite project imports (dry-run unless `--apply`).
    #[arg(long = "move", num_args = 2, value_names = ["FROM", "TO"], conflicts_with_all = ["map", "inline_facade", "questions"])]
    move_module: Option<Vec<PathBuf>>,
    /// Inline a pure re-export Python facade module into its callers and remove it (dry-run unless `--apply`).
    #[arg(long, value_name = "FILE", conflicts_with_all = ["map", "move_module", "questions"])]
    inline_facade: Option<PathBuf>,
    /// Write mechanical refactor changes to disk instead of printing a preview diff.
    #[arg(long)]
    apply: bool,
}

impl UntangleArgs {
    pub(crate) fn run(self, default: Format) -> Result<ExitCode> {
        let catalog = QuestionCatalog::load(include_str!("../rules/xpd/untangle.yml"))?;
        let chosen_format = self.select.format_override().unwrap_or(default);
        if self.questions {
            return catalog.print(chosen_format);
        }
        let refactor_mode = if self.apply {
            refactor::RefactorMode::Apply
        } else {
            refactor::RefactorMode::DryRun
        };
        if let Some(pair) = self.move_module {
            let root = self.select.paths().first().map_or_else(
                || std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
                PathBuf::clone,
            );
            refactor::move_module(&root, &pair[0], &pair[1], refactor_mode, chosen_format)?;
            return Ok(ExitCode::SUCCESS);
        }
        if let Some(facade) = self.inline_facade {
            let root = self.select.paths().first().map_or_else(
                || std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")),
                PathBuf::clone,
            );
            refactor::inline_facade(&root, &facade, refactor_mode, chosen_format)?;
            return Ok(ExitCode::SUCCESS);
        }
        if self.map {
            let paths = self.select.paths();
            let top = ledger::git_repository(&paths[0]);
            let files = Tree {
                top: top.as_deref(),
                shown_from: None,
            };
            let (history, snapshot) = rayon::join(
                || {
                    top.as_deref()
                        .map_or_else(History::default, |top| History::read(top, "HEAD"))
                },
                || SurveySnapshot::load(paths, files, top.as_deref(), "HEAD"),
            );
            let snapshot = snapshot?;
            let collected = collect_snapshot(paths, files, &snapshot, &history)?;
            if collected.modules.is_empty()
                && collected.javascript.is_empty()
                && collected.go.is_empty()
                && let Some(rust) = &collected.rust
            {
                coupling_map::print_rust_coupling_map(rust, chosen_format)?;
            } else {
                coupling_map::print_coupling_map(&collected, chosen_format)?;
            }
            return Ok(ExitCode::SUCCESS);
        }
        let survey = |paths: &[PathBuf],
                      files: Tree<'_>,
                      top: Option<&Path>,
                      commit: &str,
                      _: Option<&str>,
                      _| {
            let (history, snapshot) = rayon::join(
                || top.map_or_else(History::default, |top| History::read(top, commit)),
                || SurveySnapshot::load(paths, files, top, commit),
            );
            survey_snapshot(paths, files, &snapshot?, &history, &catalog)
        };
        self.select.print_with(default, None, survey, header)
    }
}

/// The first lines of the text: the count, and what the run read.
fn header(ledger: &Ledger<UntangleKind, Read>) -> String {
    let Read {
        files,
        python,
        commits,
    } = ledger.read;
    let mut text = String::new();
    let _ = writeln!(
        text,
        "xpd untangle: {} in {files} files, {python} of them Python, with {commits} commits of history",
        ledger.count(),
    );
    if commits == 0 {
        text.push_str("No git history was read, so no finding rests on how the files changed.\n");
    }
    text
}

/// What one file gives the ledger.
pub(crate) struct Surveyed {
    shown: String,
    tracked: Option<String>,
    blocks: Vec<copies::TokenBlock>,
    shapes: twins::Shapes,
    definitions: Vec<lookalikes::Definition>,
    defaults: Option<redundancy::DefaultArgFacts>,
    python: Option<(PathBuf, python_facts::ModuleFacts)>,
    javascript: Option<javascript_graph::Module>,
    go: Option<go_graph::GoFile>,
    rust: Option<rust_graph::RustModule>,
    /// The findings that rules of `xpd check` report.
    ruled: Vec<python_facts::LocalUntangleFinding>,
}

/// Syntax-level untangle facts cached only when they avoid re-parsing the file on cache hit.
#[derive(Clone, Serialize, Deserialize)]
struct CachedSyntaxFacts {
    blocks: Vec<copies::TokenBlock>,
    shapes: twins::Shapes,
    definitions: Vec<lookalikes::Definition>,
    defaults: Option<redundancy::DefaultArgFacts>,
}

/// Serializable per-file untangle facts persisted across runs.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct CachedUntangleFile {
    syntax: Option<CachedSyntaxFacts>,
    rust: Option<rust_graph::RustModule>,
    ruled: Vec<python_facts::LocalUntangleFinding>,
}

/// Opens the persistent file-fact cache for `untangle`.
pub(crate) fn open_cache(paths: &[PathBuf], tree: Tree<'_>) -> TrackFileCache<CachedUntangleFile> {
    TrackFileCache::open(paths, tree, TrackRuleSet::Untangle)
}

/// Opens the narrowed untangle rule workspace.
pub(crate) fn open_workspace() -> Result<Workspace> {
    Workspace::bundled_track(Style::Default, TrackRuleSet::Untangle, None)
}

/// Whether `file` still requires an AST parse when its cached untangle facts hit.
pub(crate) fn needs_parse_on_cache_hit(file: &SurveyFile) -> bool {
    file.language == SupportLang::Python
        || javascript::is_js_ts(file.language)
        || file.language == SupportLang::Go
}

fn extract_syntax_facts(
    file: &SurveyFile,
    root: &syntax::Root,
) -> (
    Vec<copies::TokenBlock>,
    twins::Shapes,
    Vec<lookalikes::Definition>,
    Option<redundancy::DefaultArgFacts>,
) {
    let root_node = root.root();
    let (blocks, shapes, definitions) = if file.generated {
        (Vec::new(), twins::Shapes::default(), Vec::new())
    } else {
        (
            copies::blocks(&root_node),
            twins::shapes(&root_node),
            lookalikes::definitions(&root_node),
        )
    };
    let defaults =
        (file.language == SupportLang::Python).then(|| redundancy::extract_default_arg_facts(root));
    (blocks, shapes, definitions, defaults)
}

/// Builds [`Surveyed`] from cached per-file untangle facts, parsing only for non-Rust module graphs.
pub(crate) fn survey_file_from_cache(
    file: &SurveyFile,
    root: Option<&syntax::Root>,
    listing: &Listing,
    cached: CachedUntangleFile,
) -> Surveyed {
    let language = file.language;
    let text = file.text.as_ref();
    let absolute = &file.absolute;
    let tracked = file.tracked.clone();
    let shown = file.shown.clone();
    let (blocks, shapes, definitions, defaults) = if let Some(syntax) = cached.syntax {
        (
            syntax.blocks,
            syntax.shapes,
            syntax.definitions,
            syntax.defaults,
        )
    } else {
        let parsed = root.expect("non-Rust cache hits parse for graph and syntax facts");
        extract_syntax_facts(file, parsed)
    };
    let python = (language == SupportLang::Python).then(|| {
        let parsed = root.expect("Python files parse for cross-module graph facts");
        let facts = python_facts::extract_module_facts(absolute, parsed, text, |candidate| {
            listing.exists(candidate)
        });
        (absolute.clone(), facts)
    });
    let javascript = javascript::is_js_ts(language).then(|| {
        let parsed = root.expect("JS/TS files parse for cross-module graph facts");
        javascript_graph::Module::read(
            shown.clone(),
            tracked.clone(),
            absolute.clone(),
            text,
            parsed,
        )
    });
    let go = (language == SupportLang::Go)
        .then(|| {
            let parsed = root.expect("Go files parse for package graph facts");
            go_graph::GoFile::read(shown.clone(), tracked.clone(), absolute, text, parsed)
        })
        .flatten();
    Surveyed {
        shown,
        tracked,
        blocks,
        shapes,
        definitions,
        defaults,
        python,
        javascript,
        go,
        rust: cached.rust,
        ruled: cached.ruled,
    }
}

/// Extracts untangle facts from one already-parsed file in a shared [`SurveySnapshot`].
pub(crate) fn survey_file_parsed(
    file: &SurveyFile,
    root: &syntax::Root,
    tree: Tree<'_>,
    listing: &Listing,
    rules: Option<(&Workspace, &ScanCache<'_>)>,
) -> (Surveyed, CachedUntangleFile) {
    let language = file.language;
    let text = file.text.as_ref();
    let path = file.path.as_path();
    let absolute = &file.absolute;
    let tracked = file.tracked.clone();
    let shown = file.shown.clone();
    let mut rule_hits = Vec::new();
    let python = rules
        .filter(|_| language == SupportLang::Python)
        .map(|(workspace, cache)| {
            let linted = cache.report_parsed(
                source::File::on_disk(path),
                text,
                root,
                &workspace.settings,
                ReportMode::FindingsOnly,
            );
            for found in &linted.found {
                let issue = found.issue();
                if let Some(kind) = UntangleKind::of_rule(&issue.id.to_string()) {
                    let line = issue.position.map_or(1, |at| at.line);
                    rule_hits.push((kind, line, issue.message, 1));
                }
            }
            let facts = python_facts::extract_module_facts(absolute, root, text, |candidate| {
                listing.exists(candidate)
            });
            (absolute.clone(), facts)
        });
    let (blocks, shapes, definitions, defaults) = extract_syntax_facts(file, root);
    let javascript = javascript::is_js_ts(language).then(|| {
        javascript_graph::Module::read(shown.clone(), tracked.clone(), absolute.clone(), text, root)
    });
    let go = (language == SupportLang::Go)
        .then(|| go_graph::GoFile::read(shown.clone(), tracked.clone(), absolute, text, root))
        .flatten();
    let rust = (language == SupportLang::Rust)
        .then(|| {
            rust_graph::read_rust_module(shown.clone(), absolute.clone(), text, root, tree, listing)
        })
        .flatten();
    let syntax = (!needs_parse_on_cache_hit(file)).then(|| CachedSyntaxFacts {
        blocks: blocks.clone(),
        shapes: shapes.clone(),
        definitions: definitions.clone(),
        defaults: defaults.clone(),
    });
    let cached = CachedUntangleFile {
        syntax,
        rust: rust.clone(),
        ruled: rule_hits.clone(),
    };
    let surveyed = Surveyed {
        shown,
        tracked,
        blocks,
        shapes,
        definitions,
        defaults,
        python,
        javascript,
        go,
        rust,
        ruled: rule_hits,
    };
    (surveyed, cached)
}

/// Aggregates per-file untangle outcomes into an [`ledger::AuditSurvey`] for `xpd enhance`.
pub(crate) fn finish_audit(
    surveyed: Vec<Surveyed>,
    tree: Tree<'_>,
    listing: &Listing,
    history: &History,
) -> Result<ledger::AuditSurvey> {
    let catalog = QuestionCatalog::load(include_str!("../rules/xpd/untangle.yml"))?;
    let Collected {
        read,
        findings,
        tracked,
        ..
    } = finish_collect(surveyed, tree, listing, history)?;
    Ok(ledger::AuditSurvey::from_output(catalog.modules(
        read,
        findings,
        |path| tracked.get(path).cloned(),
    )))
}

/// The copies of code among the files.
fn copied(surveyed: &[Surveyed]) -> Vec<Finding> {
    let blocks: Vec<(&str, copies::TokenBlock)> = (surveyed.iter())
        .flat_map(|file| (file.blocks.iter()).map(|block| (file.shown.as_str(), block.clone())))
        .collect();
    (copies::exact_copy_groups(&blocks).into_iter())
        .map(|group| {
            let (_, block) = group[0];
            let lines = block.lines.1 - block.lines.0 + 1;
            Finding {
                kind: UntangleKind::Copy,
                key: format!("{:016x}", block.hash),
                places: (group.iter())
                    .map(|(file, block)| FindingPlace::lines(file, block.lines))
                    .collect(),
                evidence: format!(
                    "The same {lines} lines of code are written in {} places.",
                    group.len()
                ),
                weight: block.tokens * group.len(),
            }
        })
        .collect()
}

/// The findings that each file holds on its own, one for each kind and line.
fn local(surveyed: &[Surveyed]) -> Vec<Finding> {
    let mut findings = Vec::new();
    let mut seen = HashSet::new();
    for file in surveyed {
        let facts = file.python.iter().flat_map(|(_, facts)| &facts.local);
        for (kind, line, evidence, weight) in file.ruled.iter().chain(facts) {
            if seen.insert((*kind, &file.shown, *line)) {
                findings.push(Finding {
                    kind: *kind,
                    key: format!(
                        "{}\n{evidence}",
                        file.tracked.as_deref().unwrap_or(&file.shown)
                    ),
                    places: vec![FindingPlace::line(&file.shown, *line)],
                    evidence: evidence.clone(),
                    weight: *weight,
                });
            }
        }
    }
    findings
}

/// The pairs of files that changed together with no import between them. `shown_as` holds the
/// tracked files with the path the ledger prints for each, and `imports` the imports between
/// tracked Python modules. A pair in two folders comes first, because the layout hides it.
fn changed_together(
    history: &History,
    shown_as: &HashMap<String, String>,
    imports: &HashSet<(&str, &str)>,
) -> Vec<Finding> {
    let tracked: BTreeSet<&str> = shown_as.keys().map(String::as_str).collect();
    let mut findings = Vec::new();
    for pair in history.pairs(&tracked) {
        let (first, second) = (pair.first.as_str(), pair.second.as_str());
        if imports.contains(&(first, second)) || imports.contains(&(second, first)) {
            continue;
        }
        let python = |file: &str| source::is_python(Path::new(file));
        let apart = Path::new(first).parent() != Path::new(second).parent();
        let mut evidence = format!(
            "These two files changed together in {} of the {} commits of the one that changed less.",
            pair.together, pair.of
        );
        if python(first) && python(second) {
            evidence.push_str(" Neither imports the other.");
        }
        if apart {
            evidence.push_str(" They are in different folders.");
        }
        findings.push(Finding {
            kind: UntangleKind::ChangesTogether,
            key: format!("{first}\n{second}"),
            places: vec![
                FindingPlace::file(&shown_as[first]),
                FindingPlace::file(&shown_as[second]),
            ],
            evidence,
            weight: pair.together * 1000 / pair.of + if apart { 1000 } else { 0 },
        });
    }
    findings
}

/// Raw survey state shared between the ledger report and `--map`.
struct Collected {
    read: Read,
    findings: Vec<Finding>,
    tracked: HashMap<String, String>,
    modules: Vec<python_facts::SurveyedModule>,
    javascript: Vec<javascript_graph::Module>,
    javascript_edges: Vec<module_graph::ModuleImportEdge>,
    go: Vec<go_graph::GoFile>,
    go_edges: Vec<module_graph::ModuleImportEdge>,
    rust: Option<rust_graph::RustGraph>,
}

/// Surveys `snapshot` and `history`, returning the modules and unindexed findings.
fn collect_snapshot(
    paths: &[PathBuf],
    tree: Tree<'_>,
    snapshot: &SurveySnapshot,
    history: &History,
) -> Result<Collected> {
    let mut cache = open_cache(paths, tree);
    let active: Vec<&SurveyFile> = snapshot
        .files
        .iter()
        .filter(|file| !file.minified)
        .collect();
    let mut cached_hits: Vec<Option<CachedUntangleFile>> = Vec::with_capacity(active.len());
    let mut has_python_miss = false;
    for file in &active {
        let key = file.cache_key();
        if let Some(hit) = cache.get(&key) {
            cached_hits.push(Some(hit.clone()));
        } else {
            if file.language == SupportLang::Python {
                has_python_miss = true;
            }
            cached_hits.push(None);
        }
    }
    let workspace = has_python_miss.then(open_workspace).transpose()?;
    let scan_cache = workspace.as_ref().map(Workspace::scan_cache);
    let lint = workspace.as_ref().zip(scan_cache.as_ref());
    let per_file: Vec<(Surveyed, Option<(String, CachedUntangleFile)>)> = active
        .into_par_iter()
        .zip(cached_hits.into_par_iter())
        .map(|(file, hit)| {
            if let Some(cached) = hit {
                let root = needs_parse_on_cache_hit(file)
                    .then(|| syntax::parse_as(&file.text, file.language));
                (
                    survey_file_from_cache(file, root.as_ref(), &snapshot.listing, cached),
                    None,
                )
            } else {
                let root = syntax::parse_as(&file.text, file.language);
                let (surveyed, cached) =
                    survey_file_parsed(file, &root, tree, &snapshot.listing, lint);
                (surveyed, Some((file.cache_key(), cached)))
            }
        })
        .collect();
    let mut surveyed = Vec::with_capacity(per_file.len());
    let mut updates = Vec::new();
    for (item, update) in per_file {
        surveyed.push(item);
        if let Some(entry) = update {
            updates.push(entry);
        }
    }
    cache.save_updates(updates);
    finish_collect(surveyed, tree, &snapshot.listing, history)
}

fn finish_collect(
    mut surveyed: Vec<Surveyed>,
    tree: Tree<'_>,
    listing: &Listing,
    history: &History,
) -> Result<Collected> {
    let read = Read {
        files: surveyed.len(),
        python: surveyed.iter().filter(|file| file.python.is_some()).count(),
        commits: history.len(),
    };
    let mut findings = copied(&surveyed);
    findings.extend(local(&surveyed));
    findings.extend(redundancy::default_arguments(&surveyed)?);
    let shapes: Vec<_> = surveyed
        .iter_mut()
        .map(|file| (file.shown.as_str(), std::mem::take(&mut file.shapes)))
        .collect();
    findings.extend(redundancy::near_copies(&shapes));
    let definitions: Vec<_> = surveyed
        .iter()
        .map(|file| (file.shown.as_str(), file.definitions.as_slice()))
        .collect();
    findings.extend(lookalikes::look_alike_findings(&definitions));
    let tracked: HashMap<_, _> = surveyed
        .iter()
        .map(|file| {
            (
                file.shown.clone(),
                file.tracked.clone().unwrap_or_else(|| file.shown.clone()),
            )
        })
        .collect();
    let shown_as: HashMap<String, String> = (surveyed.iter())
        .filter_map(|file| Some((file.tracked.clone()?, file.shown.clone())))
        .collect();
    let changes = history.changes();
    let javascript: Vec<_> = surveyed
        .iter_mut()
        .filter_map(|file| file.javascript.take())
        .collect();
    let (javascript_edges, javascript_findings) =
        javascript_graph::module_graph(&javascript, tree, listing, &changes);
    findings.extend(javascript_findings);
    let go: Vec<_> = surveyed
        .iter_mut()
        .filter_map(|file| file.go.take())
        .collect();
    let (go_edges, go_findings) = go_graph::package_graph(&go, tree, listing, &changes);
    findings.extend(go_findings);
    let rust_modules: Vec<_> = surveyed
        .iter_mut()
        .filter_map(|file| file.rust.take())
        .collect();
    let modules = collect_python_modules(surveyed, listing, &changes, &mut findings);
    let rust = (!rust_modules.is_empty())
        .then(|| rust_graph::build_rust_graph_from_modules(rust_modules, listing));
    findings.extend(
        rust.iter()
            .flat_map(|graph| rust_graph::rust_findings(graph, &tracked, &changes)),
    );
    let mut imports = module_graph::tracked_import_pairs(&modules);
    imports.extend(javascript_edges.iter().filter_map(|edge| {
        Some((
            javascript[edge.from].tracked.as_deref()?,
            javascript[edge.to].tracked.as_deref()?,
        ))
    }));
    imports.extend(go_edges.iter().filter_map(|edge| {
        Some((
            go[edge.from].tracked.as_deref()?,
            go[edge.to].tracked.as_deref()?,
        ))
    }));
    imports.extend(
        rust.iter()
            .flat_map(|graph| graph.tracked_import_pairs(&tracked)),
    );
    findings.extend(changed_together(history, &shown_as, &imports));
    Ok(Collected {
        read,
        findings,
        tracked,
        modules,
        javascript,
        javascript_edges,
        go,
        go_edges,
        rust,
    })
}

fn collect_python_modules(
    surveyed: Vec<Surveyed>,
    listing: &Listing,
    changes: &HashMap<&str, Vec<usize>>,
    findings: &mut Vec<Finding>,
) -> Vec<python_facts::SurveyedModule> {
    let modules: Vec<python_facts::SurveyedModule> = (surveyed.into_iter())
        .filter_map(|file| {
            let (absolute, facts) = file.python?;
            Some(python_facts::SurveyedModule {
                shown: file.shown,
                file: absolute,
                tracked: file.tracked,
                facts,
            })
        })
        .collect();
    let entry_points = zones::EntryPoints::registered_for(
        modules
            .iter()
            .map(|module| module.tracked.as_deref().unwrap_or(&module.shown)),
        |path| listing.repo_file(path),
    );
    findings.extend(python_facts::cross_module_findings(
        &modules,
        changes,
        &entry_points,
    ));
    modules
}

/// What was read and every finding of the files that `snapshot` lists, by group, kind and
/// strength.
fn survey_snapshot(
    paths: &[PathBuf],
    tree: Tree<'_>,
    snapshot: &SurveySnapshot,
    history: &History,
    catalog: &QuestionCatalog,
) -> Result<SurveyOutput<UntangleKind, Read>> {
    let Collected {
        read,
        findings,
        tracked,
        ..
    } = collect_snapshot(paths, tree, snapshot, history)?;
    Ok(catalog.modules(read, findings, |path| tracked.get(path).cloned()))
}

/// A workspace-level structural hint surfaced by `xpd lsp` for one Python file.
#[derive(Debug, Clone)]
pub(crate) struct WorkspaceHint {
    pub(crate) kind: String,
    pub(crate) line: usize,
    pub(crate) message: String,
}

/// Maximum Python files scanned during a fast LSP workspace structural hint pass.
const MAX_LSP_HINT_FILES: usize = 250;

/// Computes lightweight cross-module structural hints (`import-cycle`, `orphaned-module`,
/// `facade-module`, `single-use-module`, `mixed-responsibilities`, `shared-state`) for the
/// Python files under `root` without walking git history or executing Python.
pub(crate) fn workspace_hints(root: &Path) -> HashMap<PathBuf, Vec<WorkspaceHint>> {
    let mut hints: HashMap<PathBuf, Vec<WorkspaceHint>> = HashMap::new();
    if !root.is_dir() {
        return hints;
    }
    let files: Vec<PathBuf> = crate::ledger::walk_code_files(&[root.to_path_buf()])
        .into_iter()
        .filter(|(_, lang)| *lang == SupportLang::Python)
        .take(MAX_LSP_HINT_FILES + 1)
        .map(|(path, _)| path)
        .collect();
    if files.is_empty() || files.len() > MAX_LSP_HINT_FILES {
        return hints;
    }
    let extracted: Vec<_> = files
        .par_iter()
        .filter_map(|path| {
            let text = std::fs::read_to_string(path).ok()?;
            let absolute = std::fs::canonicalize(path)
                .or_else(|_| std::path::absolute(path))
                .ok()?;
            let shown = absolute
                .strip_prefix(root)
                .unwrap_or(&absolute)
                .to_string_lossy()
                .replace('\\', "/");
            let parsed = syntax::parse_as(&text, SupportLang::Python);
            let facts =
                python_facts::extract_module_facts(&absolute, &parsed, &text, Path::is_file);
            Some((shown, absolute, facts))
        })
        .collect();
    let mut modules = Vec::with_capacity(extracted.len());
    let mut canonical_by_shown: HashMap<String, PathBuf> = HashMap::with_capacity(extracted.len());
    for (shown, absolute, facts) in extracted {
        for (kind, line, message, _) in &facts.local {
            if matches!(
                kind,
                UntangleKind::SharedState | UntangleKind::MixedResponsibilities
            ) {
                hints
                    .entry(absolute.clone())
                    .or_default()
                    .push(WorkspaceHint {
                        kind: kind_slug(*kind).to_owned(),
                        line: *line,
                        message: message.clone(),
                    });
            }
        }
        canonical_by_shown.insert(shown.clone(), absolute.clone());
        modules.push(python_facts::SurveyedModule {
            shown: shown.clone(),
            file: absolute,
            tracked: Some(shown),
            facts,
        });
    }
    let entry_points = zones::EntryPoints::registered_for(
        modules.iter().map(|module| module.shown.as_str()),
        |path| std::fs::read_to_string(root.join(path)).ok(),
    );
    let empty_changes = HashMap::new();
    for finding in python_facts::cross_module_findings(&modules, &empty_changes, &entry_points) {
        if !matches!(
            finding.kind,
            UntangleKind::ImportCycle
                | UntangleKind::OrphanedModule
                | UntangleKind::FacadeModule
                | UntangleKind::SingleUseModule
        ) {
            continue;
        }
        let slug = kind_slug(finding.kind);
        for place in &finding.places {
            if let Some(canonical) = canonical_by_shown.get(&place.path) {
                hints
                    .entry(canonical.clone())
                    .or_default()
                    .push(WorkspaceHint {
                        kind: slug.to_owned(),
                        line: place.line.unwrap_or(1),
                        message: finding.evidence.clone(),
                    });
            }
        }
    }
    hints
}

/// Runs a static untangle survey for `xpd audit`.
pub(crate) fn audit_survey(
    paths: &[PathBuf],
    files: Tree<'_>,
    top: Option<&Path>,
    commit: &str,
) -> Result<ledger::AuditSurvey> {
    let catalog = QuestionCatalog::load(include_str!("../rules/xpd/untangle.yml"))?;
    let (history, snapshot) = rayon::join(
        || top.map_or_else(History::default, |top| History::read(top, commit)),
        || SurveySnapshot::load(paths, files, top, commit),
    );
    let output = survey_snapshot(paths, files, &snapshot?, &history, &catalog)?;
    Ok(ledger::AuditSurvey::from_output(output))
}

fn kind_slug(kind: UntangleKind) -> &'static str {
    match kind {
        UntangleKind::Copy => "copy",
        UntangleKind::ChangesTogether => "changes-together",
        UntangleKind::SharedState => "shared-state",
        UntangleKind::VolatileImport => "volatile-import",
        UntangleKind::ImportCycle => "import-cycle",
        UntangleKind::PrivateReach => "private-reach",
        UntangleKind::VagueModule => "vague-module",
        UntangleKind::PassThrough => "pass-through",
        UntangleKind::SymbolAlias => "symbol-alias",
        UntangleKind::GetattrShim => "getattr-shim",
        UntangleKind::ParameterAlias => "parameter-alias",
        UntangleKind::Unreferenced => "unreferenced",
        UntangleKind::TestOnlyHelper => "test-only-helper",
        UntangleKind::ConstantParameter => "constant-parameter",
        UntangleKind::OneValueBranch => "one-value-branch",
        UntangleKind::OneCallerParameter => "one-caller-parameter",
        UntangleKind::NearCopy => "near-copy",
        UntangleKind::LookAlike => "look-alike",
        UntangleKind::DefaultArgument => "default-argument",
        UntangleKind::OrphanedModule => "orphaned-module",
        UntangleKind::FacadeModule => "facade-module",
        UntangleKind::SingleUseModule => "single-use-module",
        UntangleKind::MixedResponsibilities => "mixed-responsibilities",
        UntangleKind::ReexportHop => "reexport-hop",
        UntangleKind::DefensiveCoercion => "defensive-coercion",
    }
}
