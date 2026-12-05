//! Rule packs: the ones for Python libraries that build.rs embeds at compile time, and the
//! ones a project adds with its own rule files.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, OnceLock, RwLock};

use anyhow::{Context, Error, Result, anyhow, bail, ensure};
use ast_grep_config::{
    CombinedScan, DeserializeEnv, GlobalRules, RuleConfig, SerializableGlobalRule,
    SerializableRule, Severity,
};
use ast_grep_language::SupportLang;
use rayon::iter::{IndexedParallelIterator, IntoParallelRefIterator, ParallelIterator};
use rayon::slice::ParallelSlice;
use serde::Deserialize;

use crate::category::{Category, Policy, Prefixes, RuleCategory};
use crate::names::{Library, Shape};
use crate::pack_names::OWN_PACK;
use crate::rule::{Origin, Rule};
use crate::rule_id::RuleId;
use crate::source::File;
use crate::syntax::Root;
use crate::venv::Distributions;
use crate::version::Version;

/// One pack as build.rs found it under `rules/<module>/`.
#[derive(Debug)]
struct PackSource {
    module: &'static str,
    every_file: bool,
    import_tokens: &'static [&'static str],
    also_on_tokens: &'static [&'static str],
    has_also_on: bool,
    has_unconditional_package_checks: bool,
    selectors: &'static [SelectorSource],
    /// The text of `pack.yml`, when the pack has one.
    manifest: Option<&'static str>,
    /// Each `rules/<module>/<id>.yml`. build.rs checks that its documents have that id.
    rules: &'static [RuleSource],
    /// Each `rules/<module>/utils/<id>.yml`, a utility rule that every rule of the pack can
    /// name with `matches`.
    utils: &'static [RuleSource],
    /// The Markdown of `rules/<module>/<id>.md` for each rule and package check of the pack.
    /// build.rs fails when one is missing.
    docs: &'static [DocSource],
}

type SelectorSource = (
    &'static str,
    &'static [(Option<&'static str>, Option<&'static str>)],
);

/// The Markdown that explains one rule or package check.
#[derive(Debug)]
struct DocSource {
    id: &'static str,
    text: &'static str,
}

/// One YAML file of a pack, with its path below the repository.
#[derive(Debug)]
struct RuleSource {
    document_offsets: &'static [usize],
    doc_tokens: &'static [&'static [&'static [&'static str]]],
    public_id: &'static str,
    has_error: bool,
    path: &'static str,
    yaml: &'static str,
}

/// Metadata of one embedded rule source passed to workflow rule-selection predicates.
#[derive(Debug, Clone, Copy)]
pub(crate) struct RuleCandidate<'a> {
    pub(crate) module: &'a str,
    pub(crate) public_id: &'a str,
    pub(crate) has_error: bool,
}

/// Embedded rule predicate scoped to one workflow for narrowed, lazy pack compilation.
pub(crate) struct WorkflowRuleSelection<'a> {
    pub(crate) workflow: crate::ledger::WorkflowId,
    pub(crate) matches_source: &'a (dyn Fn(RuleCandidate<'_>) -> bool + Sync),
    pub(crate) matches_compiled: &'a (dyn Fn(&Rule) -> bool + Sync),
}

impl WorkflowRuleSelection<'_> {
    fn selects_source(&self, module: &str, rule: &RuleSource) -> bool {
        (self.matches_source)(RuleCandidate {
            module,
            public_id: rule.public_id,
            has_error: rule.has_error,
        })
    }

    fn selects_compiled(&self, rule: &Rule) -> bool {
        (self.matches_compiled)(rule)
    }
}

/// Which embedded rules an enhancement track can emit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum TrackRuleSet {
    Harden,
    Discover,
    Untangle,
    Optimize,
}

impl TrackRuleSet {
    pub(crate) const fn workflow(self) -> crate::ledger::WorkflowId {
        match self {
            Self::Harden => crate::ledger::WorkflowId::Harden,
            Self::Discover => crate::ledger::WorkflowId::Discover,
            Self::Untangle => crate::ledger::WorkflowId::Untangle,
            Self::Optimize => crate::ledger::WorkflowId::Optimize,
        }
    }
}

/// Python-pack rules that `xpd enhance harden` maps to reliability kinds regardless of severity.
pub(crate) const HARDEN_EXTRA_RULES: &[&str] = &[
    "dual-key-fallback",
    "fallback-on-exception",
    "test-skip",
    "test-sleep",
    "test-rerun",
    "test-suppressed-health-check",
    "mock-import",
];

/// Python-pack rules excluded from `xpd enhance harden` even when severity is error.
pub(crate) const HARDEN_EXCLUDED_RULES: &[&str] = &[
    "import-fallback",
    "pass-through-function",
    "vague-module-name",
    "symbol-alias",
    "getattr-shim",
    "parameter-alias",
    "defensive-type-coercion",
    "import-alias",
    "wildcard-import",
    "hasattr-probe",
];

/// Python-pack rules that `xpd enhance discover` maps to searchability kinds.
pub(crate) const DISCOVER_RULES: &[&str] = &[
    "generic-verb-name",
    "vague-module-name",
    "module-private-name",
    "import-alias",
    "wildcard-import",
    "interpolated-key",
    "hasattr-probe",
    "error-message-prefix",
    "deprecated-without-decorator",
    "id-without-newtype",
];

/// Python-pack rules that `xpd enhance untangle` maps to structural kinds.
pub(crate) const UNTANGLE_RULES: &[&str] = &["parameter-alias"];

impl TrackRuleSet {
    fn matches_source_candidate(self, candidate: RuleCandidate<'_>) -> bool {
        match self {
            Self::Harden => {
                if candidate.module == "python" {
                    if HARDEN_EXCLUDED_RULES.contains(&candidate.public_id) {
                        return false;
                    }
                    if HARDEN_EXTRA_RULES.contains(&candidate.public_id) {
                        return true;
                    }
                }
                candidate.has_error
            }
            Self::Discover => {
                candidate.module == "python" && DISCOVER_RULES.contains(&candidate.public_id)
            }
            Self::Untangle => {
                candidate.module == "python" && UNTANGLE_RULES.contains(&candidate.public_id)
            }
            Self::Optimize => crate::optimize::PERFORMANCE_RULES.iter().any(|qualified| {
                qualified
                    .split_once('/')
                    .is_some_and(|(pkg, id)| pkg == candidate.module && id == candidate.public_id)
            }),
        }
    }

    fn matches_compiled(self, rule: &Rule) -> bool {
        match self {
            Self::Harden => {
                let package = rule.id.package();
                let name = rule.id.name();
                if package == "python" {
                    if HARDEN_EXCLUDED_RULES.contains(&name) {
                        return false;
                    }
                    if HARDEN_EXTRA_RULES.contains(&name) {
                        return true;
                    }
                }
                rule.config.severity == Severity::Error
            }
            Self::Discover | Self::Untangle | Self::Optimize => true,
        }
    }
}

impl RuleSource {
    /// The file's name without `.yml`, which is the id of its rule.
    fn id(&self) -> &'static str {
        let name = self.path.rsplit('/').next().unwrap_or(self.path);
        name.strip_suffix(".yml").unwrap_or(name)
    }
}

/// Every pack under `rules/`, in name order.
const SOURCES: &[PackSource] = include!(concat!(env!("OUT_DIR"), "/packs.rs"));

/// Compile-time digest over all embedded rule packs, used to key persistent survey caches.
pub(crate) const EMBEDDED_RULES_DIGEST: &str =
    include!(concat!(env!("OUT_DIR"), "/rules_digest.rs"));

/// Embedded library packs declaring membership in `workflow` via `pack.yml`.
pub(crate) fn packs_for_workflow(workflow: crate::ledger::WorkflowId) -> &'static [&'static str] {
    include!(concat!(env!("OUT_DIR"), "/pack_workflows.rs"))
}

/// The Markdown of xpd's own rules, from `rules/xpd/<id>.md`.
const OWN_DOCS: &[DocSource] = include!(concat!(env!("OUT_DIR"), "/own_docs.rs"));

/// What belongs to a library as a whole and not to one rule: a `pack.yml` of an embedded pack,
/// or one entry under `packs` in a project's `xpd.yml`.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Manifest {
    pub(crate) default_category: Option<Category>,
    #[serde(default)]
    pub(crate) category_prefixes: Prefixes,
    #[serde(default)]
    pub(crate) workflows: Vec<String>,
    #[serde(default)]
    pub(crate) aliases: BTreeMap<String, String>,
    #[serde(default)]
    pub(crate) members: BTreeMap<String, String>,
    #[serde(default)]
    pub(crate) packages: Vec<PackageCheckSource>,
    /// The pack is not about one library, so its rules run on every file.
    #[serde(default)]
    pub(crate) every_file: bool,
    /// A second way for a file to use the library, without importing it.
    pub(crate) also_on: Option<AlsoOnSource>,
    /// Other modules whose import also runs the pack, as xgboost and lightgbm run the
    /// scikit-learn pack, because their estimators follow its fit and predict API.
    #[serde(default)]
    pub(crate) also_imports: Vec<String>,
}

/// `alsoOn` in a manifest, as two ast-grep rules.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct AlsoOnSource {
    setting: SerializableRule,
    stand_in: SerializableRule,
}

/// A file that uses a pack's library through another library, as pandas draws `df.plot` with
/// plotly in a file that makes plotly its plotting backend.
pub(crate) struct AlsoOn {
    /// What the file must hold for the pack's rules to run on it without an import.
    setting: ManifestRule,
    /// The expression that stands for the library's module in such a file, such as `df.plot`.
    stand_in: ManifestRule,
}

impl AlsoOn {
    /// Both shapes can name the pack's utility rules, which are in `globals`.
    fn new(source: AlsoOnSource, globals: &GlobalRules) -> Result<Self> {
        Ok(Self {
            setting: ManifestRule::read(source.setting, globals).context("setting")?,
            stand_in: ManifestRule::read(source.stand_in, globals).context("standIn")?,
        })
    }
}

/// An ast-grep rule that a manifest writes, which can name the pack's utility rules with
/// `matches`.
pub(crate) struct ManifestRule {
    pub(crate) shape: Shape,
    /// What the shape was read in. A shape that names a utility rule finds it through this, so
    /// it must live as long as the shape does.
    _env: DeserializeEnv<SupportLang>,
}

impl ManifestRule {
    /// Reads `rule` against the pack's utility rules in `globals`.
    pub(crate) fn read(rule: SerializableRule, globals: &GlobalRules) -> Result<Self> {
        let env = DeserializeEnv::new(SupportLang::Python).with_globals(globals);
        let shape = env.deserialize_rule(rule)?;
        shape.verify_util()?;
        Ok(Self { shape, _env: env })
    }
}

impl fmt::Debug for ManifestRule {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ManifestRule").finish_non_exhaustive()
    }
}

/// One entry under `packages` in a pack's `pack.yml`, as it is written.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PackageCheckSource {
    id: String,
    package: String,
    #[serde(default)]
    only_with: Vec<String>,
    only_where: Option<SerializableRule>,
    message: String,
}

/// What a project that lacks a recommended package must also show for a package check to report.
#[derive(Debug)]
pub(crate) struct PackageCheckCondition {
    /// When not empty, the project uses one of these tools.
    pub(crate) only_with: Vec<String>,
    /// When set, a file that the run checked with the pack holds code of this shape.
    pub(crate) only_where: Option<ManifestRule>,
}

/// One package check of a pack.
#[derive(Debug)]
pub(crate) struct PackageCheck {
    /// Rule name in the report, such as `missing-pyarrow`.
    pub(crate) id: String,
    /// Distribution name, such as `pandas-stubs`.
    pub(crate) package: String,
    pub(crate) when: PackageCheckCondition,
    /// May name `{count}` and `{first}` when the check has `onlyWhere`.
    pub(crate) message: String,
}

/// The placeholders a package-check message may name when its check has `onlyWhere`.
const PACKAGE_CHECK_PLACEHOLDERS: [&str; 2] = ["{count}", "{first}"];

impl PackageCheck {
    /// Reads `onlyWhere` against the pack's utility rules in `globals`.
    pub(crate) fn new(source: PackageCheckSource, globals: &GlobalRules) -> Result<Self> {
        let PackageCheckSource {
            id,
            package,
            only_with,
            only_where,
            message,
        } = source;
        let only_where = only_where
            .map(|rule| ManifestRule::read(rule, globals))
            .transpose()
            .with_context(|| format!("onlyWhere of {id}"))?;
        if only_where.is_none()
            && let Some(placeholder) = PACKAGE_CHECK_PLACEHOLDERS
                .iter()
                .find(|p| message.contains(*p))
        {
            bail!("the package check {id} names {placeholder} in its message without onlyWhere");
        }
        Ok(Self {
            id,
            package,
            when: PackageCheckCondition {
                only_with,
                only_where,
            },
            message,
        })
    }
}

/// Which files a pack's rules run on. A rule runs only on a file of the rule's own language.
pub(crate) enum Gate {
    FeatureEngineering,
    /// Python files that import the pack's module or a module of its `alsoImports` setting,
    /// and Python files with the pack's `alsoOn` setting.
    Import {
        also: Option<Box<AlsoOn>>,
        also_on_tokens: &'static [&'static str],
        /// The pack's module and the modules of its `alsoImports` setting.
        modules: Vec<String>,
    },
    /// Every file.
    EveryFile,
    /// The rule of xpd itself that reports a suppression comment which silenced nothing. It
    /// is no rule to match: ast-grep's scanner reports it for a comment no selected rule used.
    Suppressions,
}

/// One package's rules: a library's, a project's own, or xpd's.
pub(crate) struct Pack {
    pub(crate) default_category: Category,
    /// The name issues are reported under. For a library's pack it is the name the library is
    /// imported by, such as `pandas`. Two packs can share it, as a project's own pandas rules
    /// do with the embedded ones.
    pub(crate) module: String,
    gate: Gate,
    pub(crate) rules: Vec<Rule>,
    /// Short names a fix may write, each with the module it must be imported as, such as `pd`
    /// for `pandas`.
    pub(crate) aliases: BTreeMap<String, String>,
    /// Names a fix may write bare, each with the module it must be imported from, such as
    /// `assert_allclose` from `numpy.testing`.
    pub(crate) members: BTreeMap<String, String>,
    /// Packages the library works better with.
    pub(crate) package_checks: Vec<PackageCheck>,
    docs: &'static [DocSource],
    /// The project folder of a local pack. The `files` and `ignores` globs of its rules match
    /// a path below this folder, as they do in ast-grep. An embedded pack's globs match the
    /// path as it was given.
    root: Option<PathBuf>,
}

/// The rules of the YAML file at `path` with the text `yaml`, compiled against the utility
/// rules in `globals`. `pack` is the module of the pack that holds the file. A document with
/// `severity: off` is no rule. A document without an id takes the file's name, as in ast-grep.
pub(crate) fn compile_rules(
    path: &Path,
    yaml: &str,
    globals: &GlobalRules,
    origin: Origin,
    pack: Option<&str>,
) -> Result<Vec<Rule>> {
    let configs = ast_grep_config::from_yaml_string::<SupportLang>(yaml, globals)?;
    let count = configs.len();
    compile_documents(path, configs, origin, pack, 0, count, &[])
}

fn compile_documents(
    path: &Path,
    configs: Vec<RuleConfig<SupportLang>>,
    origin: Origin,
    pack: Option<&str>,
    offset: usize,
    count: usize,
    doc_tokens: &'static [&'static [&'static [&'static str]]],
) -> Result<Vec<Rule>> {
    let mut rules = Vec::new();
    for (index, mut config) in configs.into_iter().enumerate() {
        let index = index + offset;
        config.id = RuleId::document_name(&config.id, path, index, count)?;
        if config.severity != Severity::Off {
            let id = config.id.clone();
            let mut rule = Rule::new(config, origin, pack, path.to_path_buf(), index + 1)
                .with_context(|| format!("the rule {id}"))?;
            if let Some(&tokens) = doc_tokens.get(index) {
                rule.required_tokens = tokens;
            }
            rules.push(rule);
        }
    }
    Ok(rules)
}

/// The utility rules of the YAML files in `sources`, each a path with its text and one utility
/// rule, which the rules compiled against the result can name with `matches`.
pub(crate) fn global_utils<'a>(
    sources: impl IntoIterator<Item = (&'a Path, &'a str)>,
) -> Result<GlobalRules> {
    let mut utils: Vec<SerializableGlobalRule<SupportLang>> = Vec::new();
    let mut seen: HashMap<String, &Path> = HashMap::new();
    for (path, yaml) in sources {
        let util: SerializableGlobalRule<SupportLang> =
            ast_grep_config::from_str(yaml).with_context(|| path.display().to_string())?;
        if let Some(first) = seen.insert(util.id.clone(), path) {
            bail!(
                "the utility rule {} is in {} and in {}",
                util.id,
                first.display(),
                path.display()
            );
        }
        utils.push(util);
    }
    Ok(DeserializeEnv::parse_global_utils(utils)?)
}

impl TryFrom<&PackSource> for Pack {
    type Error = Error;

    /// Parses the pack's utility rules, its rule files, and its manifest sequentially so
    /// [`compile_cached_source`] can call it inside `OnceLock::get_or_init` without Rayon
    /// work-stealing re-entering the same slot.
    fn try_from(source: &PackSource) -> Result<Self> {
        source.compile(CompileMode::Cached)
    }
}

#[derive(Clone, Copy)]
enum CompileMode {
    Cached,
    Parallel,
}

impl PackSource {
    fn compile(&self, mode: CompileMode) -> Result<Pack> {
        self.compile_filtered(mode, None)
    }

    fn compile_filtered(
        &self,
        mode: CompileMode,
        corpus_tokens: Option<&HashSet<&str>>,
    ) -> Result<Pack> {
        let globals = global_utils(
            self.utils
                .iter()
                .map(|file| (Path::new(file.path), file.yaml)),
        )?;
        let compile = |file: &RuleSource| -> Result<Vec<Rule>> {
            let path = Path::new(file.path);
            let pack = Some(self.module);
            if let Some(tokens) = corpus_tokens
                && !file.doc_tokens.is_empty()
                && !file.doc_tokens.iter().any(|doc| doc_matches(doc, tokens))
            {
                return Ok(Vec::new());
            }
            if !file.document_offsets.is_empty()
                && (matches!(mode, CompileMode::Parallel) || corpus_tokens.is_some())
            {
                let count = file.document_offsets.len() - 1;
                let compile_slice = |(index, range): (usize, &[usize])| -> Result<Vec<Rule>> {
                    if let Some(tokens) = corpus_tokens
                        && let Some(&doc) = file.doc_tokens.get(index)
                        && !doc_matches(doc, tokens)
                    {
                        return Ok(Vec::new());
                    }
                    let yaml = &file.yaml[range[0]..range[1]];
                    let configs = ast_grep_config::from_yaml_string(yaml, &globals)?;
                    compile_documents(
                        path,
                        configs,
                        Origin::Embedded,
                        pack,
                        index,
                        count,
                        file.doc_tokens,
                    )
                };
                let parts: Result<Vec<Vec<Rule>>> = if matches!(mode, CompileMode::Parallel) {
                    file.document_offsets
                        .par_windows(2)
                        .enumerate()
                        .map(compile_slice)
                        .collect()
                } else {
                    file.document_offsets
                        .windows(2)
                        .enumerate()
                        .map(compile_slice)
                        .collect()
                };
                return parts
                    .map(|parts| parts.into_iter().flatten().collect())
                    .with_context(|| format!("{}.yml", file.id()));
            }
            let configs = ast_grep_config::from_yaml_string::<SupportLang>(file.yaml, &globals)
                .with_context(|| format!("{}.yml", file.id()))?;
            let count = configs.len();
            compile_documents(
                path,
                configs,
                Origin::Embedded,
                pack,
                0,
                count,
                file.doc_tokens,
            )
            .with_context(|| format!("{}.yml", file.id()))
        };
        let per_file: Vec<Vec<Rule>> = if matches!(mode, CompileMode::Parallel) {
            self.rules.par_iter().map(compile).collect::<Result<_>>()?
        } else {
            self.rules.iter().map(compile).collect::<Result<_>>()?
        };
        let rules = per_file.into_iter().flatten().collect();
        let manifest = self.read_manifest()?;
        let mut pack =
            Pack::library(self.module, manifest, rules, &globals, None).context("pack.yml")?;
        pack.docs = self.docs;
        if let Gate::Import { also_on_tokens, .. } = &mut pack.gate {
            *also_on_tokens = self.also_on_tokens;
        }
        Ok(pack)
    }

    fn all_docs_match(&self, tokens: &HashSet<&str>) -> bool {
        self.rules
            .iter()
            .all(|file| file.doc_tokens.iter().all(|doc| doc_matches(doc, tokens)))
    }

    fn compile_selection(&self, selection: &WorkflowRuleSelection<'_>) -> Result<Option<Pack>> {
        let selected: Vec<&RuleSource> = self
            .rules
            .iter()
            .filter(|rule| selection.selects_source(self.module, rule))
            .collect();
        if selected.is_empty() {
            return Ok(None);
        }
        let globals = global_utils(
            self.utils
                .iter()
                .map(|file| (Path::new(file.path), file.yaml)),
        )?;
        let compile = |file: &&RuleSource| {
            let path = Path::new(file.path);
            let pack = Some(self.module);
            if !file.document_offsets.is_empty() {
                let count = file.document_offsets.len() - 1;
                let parts: Result<Vec<Vec<Rule>>> = file
                    .document_offsets
                    .par_windows(2)
                    .enumerate()
                    .map(|(index, range)| {
                        let yaml = &file.yaml[range[0]..range[1]];
                        let configs = ast_grep_config::from_yaml_string(yaml, &globals)?;
                        compile_documents(
                            path,
                            configs,
                            Origin::Embedded,
                            pack,
                            index,
                            count,
                            file.doc_tokens,
                        )
                    })
                    .collect();
                return parts
                    .map(|parts| parts.into_iter().flatten().collect())
                    .with_context(|| format!("{}.yml", file.id()));
            }
            let configs = ast_grep_config::from_yaml_string::<SupportLang>(file.yaml, &globals)
                .with_context(|| format!("{}.yml", file.id()))?;
            let count = configs.len();
            compile_documents(
                path,
                configs,
                Origin::Embedded,
                pack,
                0,
                count,
                file.doc_tokens,
            )
            .with_context(|| format!("{}.yml", file.id()))
        };
        let per_file: Vec<Vec<Rule>> = selected.par_iter().map(compile).collect::<Result<_>>()?;
        let rules: Vec<Rule> = per_file
            .into_iter()
            .flatten()
            .filter(|rule| selection.selects_compiled(rule))
            .collect();
        if rules.is_empty() {
            return Ok(None);
        }
        let mut manifest = self.read_manifest()?;
        manifest.packages.clear();
        let mut pack =
            Pack::library(self.module, manifest, rules, &globals, None).context("pack.yml")?;
        pack.docs = self.docs;
        Ok(Some(pack))
    }

    fn read_manifest(&self) -> Result<Manifest> {
        self.manifest.map_or_else(
            || Ok(Manifest::default()),
            |yaml| ast_grep_config::from_str(yaml).context("pack.yml"),
        )
    }

    fn manifest_package_checks(&self) -> Result<Pack> {
        let mut manifest = self.read_manifest()?;
        if manifest.packages.is_empty() {
            manifest.every_file = true;
            let mut pack = Pack::library(
                self.module,
                manifest,
                Vec::new(),
                &GlobalRules::default(),
                None,
            )?;
            pack.docs = self.docs;
            return Ok(pack);
        }
        let globals = if manifest
            .packages
            .iter()
            .any(|check| check.only_where.is_some())
        {
            global_utils(
                self.utils
                    .iter()
                    .map(|file| (Path::new(file.path), file.yaml)),
            )?
        } else {
            GlobalRules::default()
        };
        manifest.every_file = true;
        let mut pack = Pack::library(self.module, manifest, Vec::new(), &globals, None)?;
        pack.docs = self.docs;
        Ok(pack)
    }

    fn unconditional_checks(&self) -> Result<Pack> {
        let mut manifest = self.read_manifest()?;
        manifest.packages.retain(|check| check.only_where.is_none());
        manifest.every_file = true;
        let mut pack = Pack::library(
            self.module,
            manifest,
            Vec::new(),
            &GlobalRules::default(),
            None,
        )?;
        pack.docs = self.docs;
        Ok(pack)
    }
}

/// Candidate modules for one scanned source, before AST import and alsoOn checks.
pub(crate) fn source_modules(text: &str) -> impl Iterator<Item = &'static str> + '_ {
    SOURCES
        .iter()
        .filter(move |pack| {
            pack.every_file
                || pack.import_tokens.iter().any(|token| text.contains(token))
                || (pack.has_also_on
                    && (pack.also_on_tokens.is_empty()
                        || pack.also_on_tokens.iter().any(|token| text.contains(token))))
        })
        .map(|pack| pack.module)
}

/// Resolves a selector against bundled public IDs and their active version ranges.
pub(crate) fn selector_modules(
    selector: &str,
    installed: Option<&Distributions>,
) -> Result<Vec<&'static str>> {
    let mut modules = Vec::new();
    for pack in SOURCES {
        for &(id, bounds) in pack.selectors {
            if !crate::catalog::names(selector, pack.module, id) {
                continue;
            }
            let version = installed.and_then(|d| d.version(pack.module));
            let mut active = false;
            for &(since, until) in bounds {
                active = if let Some(version) = version {
                    since
                        .map(str::parse::<Version>)
                        .transpose()?
                        .as_ref()
                        .is_none_or(|v| v <= version)
                        && until
                            .map(str::parse::<Version>)
                            .transpose()?
                            .as_ref()
                            .is_none_or(|v| version < v)
                } else {
                    until.is_none()
                };
                if active {
                    break;
                }
            }
            if active {
                modules.push(pack.module);
                break;
            }
        }
    }
    Ok(modules)
}

pub(crate) fn declared_source(id: &RuleId) -> Option<&'static Path> {
    SOURCES
        .iter()
        .find(|pack| pack.module == id.package())?
        .rules
        .iter()
        .find(|rule| rule.id() == id.name())
        .map(|rule| Path::new(rule.path))
}

/// Parallel compilation happens outside the cache lock so nested Rayon jobs can steal work safely.
fn compile_check_pack(index: usize, source: &PackSource) -> Result<Arc<Pack>> {
    let slot = &EMBEDDED_SLOTS[index];
    if slot.get().is_none() {
        let pack = Arc::new(source.compile(CompileMode::Parallel)?);
        let _ = slot.set(Ok(pack));
    }
    compile_cached_source(index)
}

fn doc_matches(doc: &[&[&str]], tokens: &HashSet<&str>) -> bool {
    doc.iter()
        .all(|group| group.iter().any(|token| tokens.contains(token)))
}

fn pack_needs_recompile(
    pack: &PackSource,
    before_tokens: &HashSet<&str>,
    after_tokens: &HashSet<&str>,
) -> bool {
    pack.rules.iter().any(|file| {
        file.doc_tokens
            .iter()
            .any(|doc| !doc_matches(doc, before_tokens) && doc_matches(doc, after_tokens))
    })
}

/// Whether `after_tokens` activates any rule document of `needed` packs that `before_tokens` skipped.
pub(crate) fn corpus_needs_recompile(
    needed: &HashSet<&str>,
    selected: Option<&HashSet<&str>>,
    before_tokens: &HashSet<&str>,
    after_tokens: &HashSet<&str>,
) -> bool {
    SOURCES
        .iter()
        .filter(|pack| {
            selected.is_none_or(|modules| modules.contains(pack.module))
                && (pack.every_file || needed.contains(pack.module))
        })
        .any(|pack| pack_needs_recompile(pack, before_tokens, after_tokens))
}

/// Appends installed-status bits for all embedded `pack.yml` package checks to `out`.
pub(crate) fn write_package_check_env_fingerprint(installed: &Distributions, out: &mut String) {
    for source in SOURCES {
        if installed.version(source.module).is_none() {
            continue;
        }
        if let Ok(manifest) = source.read_manifest() {
            for check in &manifest.packages {
                let present = u8::from(installed.version(&check.package).is_some());
                out.push(if present == 1 { '1' } else { '0' });
            }
        }
    }
}

/// Loads lightweight manifest-only packs for installed libraries' package checks without compiling rules.
pub(crate) fn manifest_package_checks(
    selected: Option<&HashSet<&str>>,
    installed: Option<&Distributions>,
) -> Result<Vec<Arc<Pack>>> {
    let Some(installed) = installed else {
        return Ok(Vec::new());
    };
    SOURCES
        .iter()
        .filter(|pack| {
            selected.is_none_or(|modules| modules.contains(pack.module))
                && pack.manifest.is_some()
                && installed.version(pack.module).is_some()
        })
        .map(|pack| pack.manifest_package_checks().map(Arc::new))
        .collect()
}

/// Updates compiled check packs, reusing already-compiled packs whose active document set did not grow.
pub(crate) fn reload_check_packs_for_corpus(
    existing: &[Arc<Pack>],
    needed: &HashSet<&str>,
    selected: Option<&HashSet<&str>>,
    installed: Option<&Distributions>,
    before_tokens: Option<&HashSet<&str>>,
    after_tokens: Option<&HashSet<&str>>,
) -> Result<Vec<Arc<Pack>>> {
    let existing_by_module: HashMap<&str, &Arc<Pack>> = existing
        .iter()
        .filter(|pack| {
            pack.root.is_none() && pack.unused_suppression().is_none() && !pack.rules.is_empty()
        })
        .map(|pack| (pack.module.as_str(), pack))
        .collect();
    SOURCES
        .par_iter()
        .enumerate()
        .filter(|(_, pack)| selected.is_none_or(|modules| modules.contains(pack.module)))
        .filter_map(|(index, pack)| {
            if pack.every_file || needed.contains(pack.module) {
                if let (Some(prev), Some(before), Some(after)) = (
                    existing_by_module.get(pack.module),
                    before_tokens,
                    after_tokens,
                ) && !pack_needs_recompile(pack, before, after)
                {
                    return Some(Ok(Arc::clone(prev)));
                }
                let Some(tokens) = after_tokens else {
                    return Some(compile_check_pack(index, pack));
                };
                if EMBEDDED_SLOTS[index].get().is_some() || pack.all_docs_match(tokens) {
                    Some(compile_check_pack(index, pack))
                } else {
                    Some(
                        pack.compile_filtered(CompileMode::Parallel, Some(tokens))
                            .map(Arc::new)
                            .with_context(|| format!("rules/{}", pack.module)),
                    )
                }
            } else if pack.has_unconditional_package_checks
                && installed.is_some_and(|d| d.version(pack.module).is_some())
            {
                Some(pack.unconditional_checks().map(Arc::new))
            } else {
                None
            }
        })
        .collect()
}

impl Pack {
    /// The pack of the module `module` with `rules`, as `manifest` describes it. `root` is the
    /// project folder of a local pack.
    pub(crate) fn library(
        module: &str,
        manifest: Manifest,
        rules: Vec<Rule>,
        globals: &GlobalRules,
        root: Option<PathBuf>,
    ) -> Result<Self> {
        let policy = Policy {
            default_category: manifest.default_category,
            category_prefixes: manifest.category_prefixes,
        };
        policy.validate(module)?;
        let mut seen_workflows = BTreeSet::new();
        for slug in &manifest.workflows {
            let workflow: crate::ledger::WorkflowId = slug
                .parse()
                .with_context(|| format!("{module}: unknown workflow `{slug}` in `workflows`"))?;
            ensure!(
                seen_workflows.insert(workflow),
                "{module}: duplicate workflow `{slug}` in `workflows`"
            );
        }
        for rule in &rules {
            for name in &rule.fix_imports {
                ensure!(
                    manifest.aliases.contains_key(name) ^ manifest.members.contains_key(name),
                    "{}: {} must name one alias or member in pack.yml",
                    rule.id,
                    name
                );
            }
        }
        let gate = if module == "feature-engineering" {
            Gate::FeatureEngineering
        } else if manifest.every_file {
            Gate::EveryFile
        } else {
            if let Some(rule) =
                (rules.iter()).find(|rule| rule.config.language != SupportLang::Python)
            {
                bail!(
                    "incompatible rule language in {}: the rule {} is for {} files, and the pack {module} runs on Python files that import {module}. Set everyFile: true for the pack, or move the rule out of it",
                    rule.source().display(),
                    rule.id.name(),
                    rule.config.language
                );
            }
            let modules: Vec<String> = std::iter::once(module.to_owned())
                .chain(manifest.also_imports)
                .collect();
            let also = (manifest.also_on)
                .map(|source| AlsoOn::new(source, globals).map(Box::new))
                .transpose()
                .context("alsoOn")?;
            Gate::Import {
                also,
                also_on_tokens: &[],
                modules,
            }
        };
        let package_checks = (manifest.packages.into_iter())
            .map(|source| PackageCheck::new(source, globals))
            .collect::<Result<_>>()
            .context("packages")?;
        Ok(Self {
            default_category: policy.default_category.unwrap_or_default(),
            module: module.to_owned(),
            gate,
            rules,
            aliases: manifest.aliases,
            members: manifest.members,
            package_checks,
            docs: &[],
            root,
        })
    }

    /// The rule files of the project in `root` that no pack holds and that report under
    /// `package`. They are plain ast-grep rules, so they run on every file of their language.
    pub(crate) fn structural(package: String, rules: Vec<Rule>, root: PathBuf) -> Self {
        Self {
            default_category: Category::Workflow,
            module: package,
            gate: Gate::EveryFile,
            rules,
            aliases: BTreeMap::new(),
            members: BTreeMap::new(),
            package_checks: Vec::new(),
            docs: &[],
            root: Some(root),
        }
    }

    /// The pack of `xpd/unused-suppression`, which reports an `ast-grep-ignore` comment that
    /// silenced nothing.
    ///
    /// ast-grep's scanner decides this from the shapes of the rules alone. A comment counts as
    /// used when a rule's shape matches under it, also when one of xpd's own checks, such as
    /// `holds`, would have dropped that match. So xpd may stay silent about a comment that
    /// hides nothing, and it never reports one that hides an issue.
    pub(crate) fn suppressions() -> Result<Arc<Self>> {
        static CACHE: OnceLock<Result<Arc<Pack>, String>> = OnceLock::new();
        let cached = CACHE.get_or_init(|| {
            let config = CombinedScan::unused_config(Severity::Hint, SupportLang::Python);
            let source = PathBuf::from(OWN_PACK);
            Rule::new(config, Origin::Structural, Some(OWN_PACK), source, 1)
                .map(|rule| {
                    Arc::new(Self {
                        default_category: Category::Workflow,
                        module: OWN_PACK.to_owned(),
                        gate: Gate::Suppressions,
                        rules: vec![rule],
                        aliases: BTreeMap::new(),
                        members: BTreeMap::new(),
                        package_checks: Vec::new(),
                        docs: OWN_DOCS,
                        root: None,
                    })
                })
                .map_err(|error| format!("{error:#}"))
        });
        match cached {
            Ok(pack) => Ok(Arc::clone(pack)),
            Err(message) => Err(anyhow!("suppression pack failed to load: {message}")),
        }
    }

    /// The rule that reports unused suppression comments, when this is the pack that has it.
    pub(crate) fn unused_suppression(&self) -> Option<&Rule> {
        match self.gate {
            Gate::Suppressions => self.rules.first(),
            Gate::Import { .. } | Gate::EveryFile | Gate::FeatureEngineering => None,
        }
    }

    /// Whether the pack has a rule for files of `language`.
    fn has_rules_for(&self, language: SupportLang) -> bool {
        self.rules
            .iter()
            .any(|rule| rule.config.language == language)
    }

    /// Whether the pack's rules can run on `src` before parsing. An `alsoOn` rule can match
    /// independently of the pack's module name.
    pub(crate) fn may_apply(&self, src: &str, language: SupportLang) -> bool {
        match &self.gate {
            Gate::Import {
                also,
                also_on_tokens,
                modules,
            } => {
                language == SupportLang::Python
                    && (modules.iter().any(|name| src.contains(name.as_str()))
                        || (also.is_some()
                            && (also_on_tokens.is_empty()
                                || also_on_tokens.iter().any(|token| src.contains(token)))))
            }
            Gate::EveryFile => self.has_rules_for(language),
            Gate::Suppressions | Gate::FeatureEngineering => false,
        }
    }

    /// Whether the pack's rules run on the parsed file of `language`. Rules for a library run
    /// only on files that import it or have the pack's `alsoOn` setting, because they match
    /// names such as `merge` and `inplace` that other libraries share.
    pub(crate) fn applies(
        &self,
        root: &Root,
        src: &str,
        language: SupportLang,
        imported: &[String],
    ) -> bool {
        match &self.gate {
            Gate::Import { modules, .. } => {
                language == SupportLang::Python
                    && (imported.iter().any(|imp| {
                        modules.iter().any(|name| {
                            imp == name
                                || imp
                                    .strip_prefix(name.as_str())
                                    .is_some_and(|tail| tail.starts_with('.'))
                        })
                    }) || self.stand_in(root, src).is_some())
            }
            Gate::EveryFile => true,
            Gate::Suppressions | Gate::FeatureEngineering => false,
        }
    }

    /// The pack's library as the parsed file uses it.
    pub(crate) fn library_in<'p, 't>(
        &'p self,
        root: &Root,
        src: &str,
        index: &'p crate::names::FileIndex<'t>,
    ) -> Library<'p, 't> {
        Library {
            index,
            module: &self.module,
            stand_in: self.stand_in(root, src),
        }
    }

    /// The expression that stands for the library's module in the parsed file, when the file
    /// has the pack's `alsoOn` setting.
    fn stand_in(&self, root: &Root, src: &str) -> Option<&Shape> {
        match &self.gate {
            Gate::Import {
                also: Some(also),
                also_on_tokens,
                ..
            } => {
                let token_ok = also_on_tokens.is_empty()
                    || also_on_tokens.iter().any(|token| src.contains(token));
                (token_ok && root.root().find(&also.setting.shape).is_some())
                    .then_some(&also.stand_in.shape)
            }
            _ => None,
        }
    }

    /// The path of `file` that the `files` and `ignores` globs of the pack's rules match.
    pub(crate) fn glob_path<'a>(&self, file: File<'a>) -> Cow<'a, Path> {
        let Some(root) = &self.root else {
            return Cow::Borrowed(file.path);
        };
        let given = file.disk.unwrap_or(file.path);
        let full = fs::canonicalize(given).or_else(|_| std::path::absolute(given));
        match full.as_deref().map(|full| full.strip_prefix(root)) {
            Ok(Ok(below)) => Cow::Owned(below.to_path_buf()),
            _ => Cow::Borrowed(file.path),
        }
    }

    /// The Markdown that explains the rule or package check `id`.
    pub(crate) fn doc(&self, id: &str) -> Option<&'static str> {
        self.docs
            .iter()
            .find(|doc| doc.id == id)
            .map(|doc| doc.text)
    }

    pub(crate) fn rule_category(&self) -> RuleCategory {
        if self.root.is_none() {
            RuleCategory::Bundled
        } else {
            RuleCategory::Default(self.default_category)
        }
    }

    /// The published page of the rule or package check `id`, for a pack that ships with xpd and
    /// so has its Markdown in the binary. A project's own pack has no page.
    pub(crate) fn page(&self, id: &str) -> Option<String> {
        (!self.docs.is_empty()).then(|| crate::docs::rule_url(&self.module, id))
    }
}

impl fmt::Debug for Pack {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Pack")
            .field("module", &self.module)
            .field("rules", &self.rules)
            .field("aliases", &self.aliases)
            .field("members", &self.members)
            .field("package_checks", &self.package_checks)
            .finish_non_exhaustive()
    }
}

/// Read category policy without compiling rule files for discovery commands.
pub(crate) fn category_policies() -> Result<BTreeMap<String, Policy>> {
    let mut policies = BTreeMap::new();
    for source in SOURCES {
        if let Some(yaml) = source.manifest {
            let manifest: Manifest = ast_grep_config::from_str(yaml)
                .with_context(|| format!("rules/{}/pack.yml", source.module))?;
            let policy = Policy {
                default_category: manifest.default_category,
                category_prefixes: manifest.category_prefixes,
            };
            policy.validate(source.module)?;
            if policy.default_category.is_some() || !policy.category_prefixes.is_empty() {
                policies.insert(source.module.to_owned(), policy);
            }
        }
    }
    let manimgx: Policy =
        ast_grep_config::from_str(include_str!("../indexes/specialized/manimgx.yml"))?;
    manimgx.validate("manimgx")?;
    policies.insert("manimgx".to_owned(), manimgx);
    Ok(policies)
}

type CachedPackSlot = OnceLock<Result<Arc<Pack>, String>>;

static EMBEDDED_SLOTS: [CachedPackSlot; SOURCES.len()] = [const { OnceLock::new() }; SOURCES.len()];

type WorkflowPackKey = (crate::ledger::WorkflowId, usize);
type WorkflowPackCache = HashMap<WorkflowPackKey, Option<Arc<Pack>>>;

static WORKFLOW_PACKS: LazyLock<RwLock<WorkflowPackCache>> =
    LazyLock::new(|| RwLock::new(HashMap::new()));

fn compile_cached_workflow_source(
    selection: &WorkflowRuleSelection<'_>,
    index: usize,
) -> Result<Option<Arc<Pack>>> {
    let key = (selection.workflow, index);
    if let Some(cached) = WORKFLOW_PACKS
        .read()
        .expect("workflow pack cache read lock")
        .get(&key)
    {
        return Ok(cached.as_ref().map(Arc::clone));
    }
    let compiled = SOURCES[index]
        .compile_selection(selection)
        .with_context(|| format!("rules/{}", SOURCES[index].module))?
        .map(Arc::new);
    let mut guard = WORKFLOW_PACKS
        .write()
        .expect("workflow pack cache write lock");
    let entry = guard.entry(key).or_insert(compiled);
    Ok(entry.as_ref().map(Arc::clone))
}

/// Embedded packs narrowed to `selection` and optionally to modules referenced in `needed`.
pub(crate) fn workflow_packs(
    selection: &WorkflowRuleSelection<'_>,
    needed: Option<&HashSet<&str>>,
) -> Result<Vec<Arc<Pack>>> {
    let indices: Vec<usize> = SOURCES
        .iter()
        .enumerate()
        .filter_map(|(index, source)| {
            let module_active =
                source.every_file || needed.is_none_or(|modules| modules.contains(source.module));
            let has_workflow_rule = source
                .rules
                .iter()
                .any(|rule| selection.selects_source(source.module, rule));
            (module_active && has_workflow_rule).then_some(index)
        })
        .collect();
    let packs: Vec<Option<Arc<Pack>>> = indices
        .par_iter()
        .map(|&index| compile_cached_workflow_source(selection, index))
        .collect::<Result<_>>()?;
    Ok(packs.into_iter().flatten().collect())
}

/// Embedded packs narrowed to the rules of `track` and optionally to modules referenced in `needed`.
pub(crate) fn track_packs(
    track: TrackRuleSet,
    needed: Option<&HashSet<&str>>,
) -> Result<Vec<Arc<Pack>>> {
    let matches_source = |candidate: RuleCandidate<'_>| track.matches_source_candidate(candidate);
    let matches_compiled = |rule: &Rule| track.matches_compiled(rule);
    let selection = WorkflowRuleSelection {
        workflow: track.workflow(),
        matches_source: &matches_source,
        matches_compiled: &matches_compiled,
    };
    workflow_packs(&selection, needed)
}

fn compile_cached_source(index: usize) -> Result<Arc<Pack>> {
    let source = &SOURCES[index];
    let cached = EMBEDDED_SLOTS[index].get_or_init(|| {
        Pack::try_from(source)
            .map(Arc::new)
            .with_context(|| format!("rules/{}", source.module))
            .map_err(|error| format!("{error:#}"))
    });
    match cached {
        Ok(pack) => Ok(Arc::clone(pack)),
        Err(message) => Err(anyhow!("embedded pack failed to load: {message}")),
    }
}

/// Whether `module` is the name of an embedded rule pack.
pub(crate) fn has_embedded_module(module: &str) -> bool {
    SOURCES.iter().any(|source| source.module == module)
}

/// Every pack that ships with xpd, compiled at most once per process.
pub(crate) fn embedded() -> Result<Vec<Arc<Pack>>> {
    SOURCES
        .par_iter()
        .enumerate()
        .map(|(index, pack)| compile_check_pack(index, pack))
        .collect()
}

/// Only the embedded packs whose module name is in `modules`, compiled at most once per process.
pub(crate) fn embedded_selected(modules: &HashSet<&str>) -> Result<Vec<Arc<Pack>>> {
    let indices: Vec<usize> = SOURCES
        .iter()
        .enumerate()
        .filter_map(|(index, source)| modules.contains(source.module).then_some(index))
        .collect();
    indices
        .par_iter()
        .map(|&index| compile_check_pack(index, &SOURCES[index]))
        .collect()
}

pub(crate) fn embedded_pack(module: &str) -> Result<Arc<Pack>> {
    let index = SOURCES
        .iter()
        .position(|source| source.module == module)
        .with_context(|| format!("no embedded rule pack named {module}"))?;
    compile_cached_source(index)
}

/// The `installed` version of each embedded pack's library, in the order of the packs. Two
/// venvs with the same answer get the same embedded rules.
pub(crate) fn installed_versions(installed: Option<&Distributions>) -> Vec<Option<Version>> {
    SOURCES
        .iter()
        .map(|source| installed.and_then(|found| found.version(source.module).cloned()))
        .collect()
}

pub(crate) fn symbol_rules(module: &str) -> Result<BTreeMap<String, Vec<String>>> {
    let mut links = BTreeMap::<String, Vec<String>>::new();
    if let Some(source) = SOURCES.iter().find(|s| s.module == module) {
        let mut shared = BTreeMap::new();
        for util in source.utils {
            let value: serde_json::Value = ast_grep_config::from_str(util.yaml)?;
            shared.insert(util.id(), value);
        }
        for rule in source.rules {
            for value in ast_grep_config::from_multiple::<serde_json::Value>(rule.yaml)? {
                let null = serde_json::Value::Null;
                let own = value.get("utils").unwrap_or(&null);
                let mut tokens = BTreeSet::new();
                pattern_names(value.get("rule").unwrap_or(&null), &mut tokens);
                pattern_names(own, &mut tokens);
                if let Some(holds) = value.pointer("/metadata/holds") {
                    pattern_names(holds, &mut tokens);
                }
                let mut named = BTreeSet::new();
                let mut open = vec![&value];
                while let Some(part) = open.pop() {
                    let mut found = BTreeSet::new();
                    utility_names(part, &mut found);
                    for name in found {
                        if own.get(&name).is_none()
                            && let Some(util) = shared.get(name.as_str())
                            && named.insert(name)
                        {
                            pattern_names(util.get("rule").unwrap_or(&null), &mut tokens);
                            open.push(util);
                        }
                    }
                }
                for token in tokens {
                    let rules = links.entry(token).or_default();
                    let id = format!("{}/{}", module, rule.id());
                    if !rules.contains(&id) {
                        rules.push(id);
                    }
                }
            }
        }
    }
    Ok(links)
}

/// The utility rules that `value` names with `matches: <id>`, at any depth.
fn utility_names(value: &serde_json::Value, names: &mut BTreeSet<String>) {
    match value {
        serde_json::Value::Object(fields) => {
            for (key, value) in fields {
                if key == "matches" {
                    if let Some(name) = value.as_str() {
                        names.insert(name.to_owned());
                    }
                    if let Some(calls) = value.as_object() {
                        names.extend(calls.keys().cloned());
                    }
                }
                utility_names(value, names);
            }
        }
        serde_json::Value::Array(values) => {
            for value in values {
                utility_names(value, names);
            }
        }
        _ => {}
    }
}

fn pattern_names(value: &serde_json::Value, names: &mut BTreeSet<String>) {
    match value {
        serde_json::Value::Object(fields) => {
            for (key, value) in fields {
                if matches!(key.as_str(), "pattern" | "regex") {
                    if let Some(text) = value.as_str() {
                        names.extend(
                            text.split(|c: char| !c.is_alphanumeric() && c != '_')
                                .filter(|s| !s.is_empty())
                                .map(str::to_owned),
                        );
                    }
                } else if key != "not" {
                    pattern_names(value, names);
                }
            }
        }
        serde_json::Value::Array(values) => {
            for value in values {
                pattern_names(value, names);
            }
        }
        _ => {}
    }
}

/// Admission facts for one compiled embedded YAML rule document.
#[derive(Debug, Clone)]
pub struct EmbeddedRuleDocFact {
    pub doc_id: String,
    pub rule_path: String,
    pub rule_id: String,
    pub pack_module: String,
    pub is_error: bool,
    pub has_unindexed_ast_root: bool,
    pub has_empty_or_generic_tokens: bool,
}

/// Compiles every embedded rule document and extracts admission facts keyed by `<path>#<index>`.
///
/// # Errors
///
/// Returns an error if any embedded rule or utility YAML fails to compile.
pub fn embedded_rule_doc_facts() -> Result<Vec<EmbeddedRuleDocFact>> {
    use ast_grep_core::Matcher as _;

    let mut facts = Vec::new();
    for source in SOURCES {
        let globals = global_utils(
            source
                .utils
                .iter()
                .map(|file| (Path::new(file.path), file.yaml)),
        )?;
        for file in source.rules {
            let path = Path::new(file.path);
            let configs = ast_grep_config::from_yaml_string::<SupportLang>(file.yaml, &globals)
                .with_context(|| format!("compiling {}", file.path))?;
            let count = configs.len();
            for (index, mut config) in configs.into_iter().enumerate() {
                config.id = RuleId::document_name(&config.id, path, index, count)?;
                if config.severity == Severity::Off {
                    continue;
                }
                let mut rule = Rule::new(
                    config,
                    Origin::Embedded,
                    Some(source.module),
                    path.to_path_buf(),
                    index + 1,
                )
                .with_context(|| format!("rule {}#{index}", file.path))?;
                if let Some(&tokens) = file.doc_tokens.get(index) {
                    rule.required_tokens = tokens;
                }
                let has_empty_or_generic_tokens = rule.required_tokens.is_empty()
                    || rule.required_tokens.iter().all(|group| {
                        group
                            .iter()
                            .all(|token| crate::pack_prefilter::is_generic_token(token))
                    });
                facts.push(EmbeddedRuleDocFact {
                    doc_id: format!("{}#{index}", file.path),
                    rule_path: file.path.to_owned(),
                    rule_id: format!("{}/{}", rule.id.package(), rule.id.name()),
                    pack_module: source.module.to_owned(),
                    is_error: rule.config.severity == Severity::Error,
                    has_unindexed_ast_root: rule.config.matcher.potential_kinds().is_none(),
                    has_empty_or_generic_tokens,
                });
            }
        }
    }
    Ok(facts)
}

/// Scans `source` at virtual `path` against the compiled `python` pack and returns sorted unique
/// `python/<slug>` rule IDs that emit a diagnostic on `target_line` (1-indexed).
///
/// # Errors
///
/// Returns an error if the embedded `python` pack fails to load.
pub fn python_pack_matches_on_line(
    path: &str,
    source: &str,
    target_line: usize,
) -> Result<Vec<String>> {
    let filters = crate::catalog::Filters {
        rules: vec!["python".to_owned()],
        severity: None,
    };
    let catalog = crate::catalog::Catalog::load_filtered(
        None,
        None,
        crate::style::Style::Default,
        crate::catalog::LocalRuleLanguages::All,
        &filters,
    )?;
    let cache = crate::scan::ScanCache::new(&catalog);
    let file = File {
        path: Path::new(path),
        disk: None,
    };
    let linted = cache.report(file, source, &crate::settings::Settings::default());
    let mut matched = BTreeSet::new();
    for found in linted.found {
        if found
            .raw_issue()
            .position
            .is_some_and(|pos| pos.line == target_line)
        {
            matched.insert(format!("{}/{}", found.id().package(), found.id().name()));
        }
    }
    Ok(matched.into_iter().collect())
}

fn imported_python_modules(root: &Root) -> Vec<String> {
    let mut modules = Vec::new();
    for node in root.root().dfs() {
        match &*node.kind() {
            "import_statement" => {
                for child in node.field_children("name") {
                    match &*child.kind() {
                        "dotted_name" => modules.push(child.text().into_owned()),
                        "aliased_import" => {
                            if let Some(name) = child.field("name") {
                                modules.push(name.text().into_owned());
                            }
                        }
                        _ => {}
                    }
                }
            }
            "import_from_statement" => {
                if let Some(module) = node.field("module_name")
                    && module.kind() == "dotted_name"
                {
                    modules.push(module.text().into_owned());
                }
            }
            _ => {}
        }
    }
    modules
}

/// Scans `sample_path` against `pack_module` and returns `(pack_eligible, matching_diagnostics)`
/// for `rule_id` (`<pack>/<slug>`).
///
/// # Errors
///
/// Returns an error if `sample_path` cannot be read or `pack_module` fails to compile.
pub fn scan_sample_for_rule(
    pack_module: &str,
    rule_id: &str,
    sample_path: &Path,
) -> Result<(bool, usize)> {
    let src = fs::read_to_string(sample_path)
        .with_context(|| format!("cannot read negative sample {}", sample_path.display()))?;
    let pack = embedded_pack(pack_module)?;
    let root = crate::syntax::parse_as(&src, SupportLang::Python);
    let imported = imported_python_modules(&root);
    let eligible = pack.applies(&root, &src, SupportLang::Python, &imported);
    if !eligible {
        return Ok((false, 0));
    }
    let filters = crate::catalog::Filters {
        rules: vec![rule_id.to_owned()],
        severity: None,
    };
    let catalog = crate::catalog::Catalog::load_filtered(
        None,
        None,
        crate::style::Style::Default,
        crate::catalog::LocalRuleLanguages::All,
        &filters,
    )?;
    let cache = crate::scan::ScanCache::new(&catalog);
    let linted = cache.report(
        File::on_disk(sample_path),
        &src,
        &crate::settings::Settings::default(),
    );
    let count = linted
        .found
        .iter()
        .filter(|found| format!("{}/{}", found.id().package(), found.id().name()) == rule_id)
        .count();
    Ok((true, count))
}
