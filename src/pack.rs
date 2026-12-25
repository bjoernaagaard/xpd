//! Rule packs: the ones for Python libraries that build.rs embeds at compile time, and the
//! ones a project adds with its own rule files.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use anyhow::{Context, Error, Result, anyhow, bail, ensure};
use ast_grep_config::{
    CombinedScan, DeserializeEnv, GlobalRules, RuleConfig, SerializableGlobalRule,
    SerializableRule, Severity,
};
use ast_grep_language::SupportLang;
use rayon::iter::{
    IndexedParallelIterator, IntoParallelIterator, IntoParallelRefIterator, ParallelIterator,
};
use serde::Deserialize;

use xpd_lint::Linter;
use xpd_rule_ir::DocumentId;

use crate::category::{Category, Policy, Prefixes, RuleCategory};
use crate::detection::Demand;
use crate::index::CallableKind;
use crate::names::{Library, Shape};
use crate::pack_names::{self, OWN_PACK};
use crate::rule::{Origin, Rule};
use crate::rule_id::RuleId;
use crate::source::File;
use crate::syntax::Root;
use crate::venv::Distributions;
use crate::version::Version;

/// Every package check reports at this severity. A package check is advice about the
/// environment that no code edit fixes, so it stays below `warning` and never fails
/// `--fail-on warning` or `--strict-clean`.
pub(crate) const PACKAGE_CHECK_SEVERITY: crate::severity::Severity =
    crate::severity::Severity::Info;

/// The folder of the published rule pages, one page for each pack and each rule in it.
const RULES_URL: &str = concat!(env!("CARGO_PKG_HOMEPAGE"), "rules/");

/// The address of the published page about the rule or package check `id` of the pack `module`.
pub(crate) fn rule_url(module: &str, id: &str) -> String {
    format!("{RULES_URL}{module}/{id}/")
}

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
    doc_dispatch: &'static [crate::rule::NodeDispatchRef],
    path: &'static str,
    yaml: &'static str,
}

impl RuleSource {
    /// The file's name without `.yml`, which is the id of its rule.
    fn id(&self) -> &'static str {
        let name = self.path.rsplit('/').next().unwrap_or(self.path);
        name.strip_suffix(".yml").unwrap_or(name)
    }

    fn documents(&self) -> usize {
        self.document_offsets.len() - 1
    }
}

/// Every pack under `rules/`, in name order.
static SOURCES: &[PackSource] = include!(concat!(env!("OUT_DIR"), "/packs.rs"));

/// The packs that run only when a run selects them, whatever a file imports.
pub(crate) const WORKFLOW_PACKS: [&str; 2] = ["feature-engineering", "time-series"];

/// Compile-time digest over all embedded rule packs, used to key persistent survey caches.
pub(crate) const EMBEDDED_RULES_DIGEST: &str =
    include!(concat!(env!("OUT_DIR"), "/rules_digest.rs"));

/// The Markdown of xpd's own rules, from `rules/xpd/<id>.md`.
static OWN_DOCS: &[DocSource] = include!(concat!(env!("OUT_DIR"), "/own_docs.rs"));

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
    dep_group: Option<String>,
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
    /// Optional target dependency group in `pyproject.toml` (defaults to `"dependencies"`).
    pub(crate) dep_group: Option<String>,
    pub(crate) when: PackageCheckCondition,
    /// May name `{count}` and `{first}` when the check has `onlyWhere`.
    pub(crate) message: String,
}

/// The placeholders a package-check message may name when its check has `onlyWhere`.
const PACKAGE_CHECK_PLACEHOLDERS: [&str; 2] = ["{count}", "{first}"];

impl PackageCheck {
    /// Target section in `pyproject.toml` (`"dependencies"` or `"dev"`).
    pub(crate) fn target_dep_group(&self) -> &str {
        self.dep_group.as_deref().unwrap_or("dependencies")
    }

    /// Reads `onlyWhere` against the pack's utility rules in `globals`.
    pub(crate) fn new(source: PackageCheckSource, globals: &GlobalRules) -> Result<Self> {
        let PackageCheckSource {
            id,
            package,
            dep_group,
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
            dep_group,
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
    /// The compiled rules of the project that a local pack belongs to.
    pub(crate) linter: Option<Arc<Linter>>,
}

/// The rules of the YAML file at `path` with the text `yaml`, compiled against the utility
/// rules in `globals`. `pack` is the module of the pack that holds the file. A document with
/// `severity: off` is no rule. A document without an id takes the file's name, as in ast-grep.
/// `compiled` holds the compiled form of each document that has one.
pub(crate) fn compile_rules(
    path: &Path,
    yaml: &str,
    globals: &GlobalRules,
    origin: Origin,
    pack: Option<&str>,
    compiled: &[Option<DocumentId>],
) -> Result<Vec<Rule>> {
    let configs = ast_grep_config::from_yaml_string::<SupportLang>(yaml, globals)?;
    let count = configs.len();
    let compiled = |index: usize| *compiled.get(index).filter(|_| compiled.len() == count)?;
    compile_documents(path, configs, origin, pack, 0, count, &[], &[], compiled)
}

#[expect(
    clippy::too_many_arguments,
    reason = "carries build-generated token and dispatch metadata alongside rule source fields"
)]
fn compile_documents(
    path: &Path,
    configs: Vec<RuleConfig<SupportLang>>,
    origin: Origin,
    pack: Option<&str>,
    offset: usize,
    count: usize,
    doc_tokens: &'static [&'static [&'static [&'static str]]],
    doc_dispatch: &'static [crate::rule::NodeDispatchRef],
    compiled: impl Fn(usize) -> Option<DocumentId>,
) -> Result<Vec<Rule>> {
    let mut rules = Vec::new();
    for (index, mut config) in configs.into_iter().enumerate() {
        let index = index + offset;
        config.id = RuleId::document_name(&config.id, path, index, count)?;
        if config.severity != Severity::Off {
            let id = config.id.clone();
            let mut rule = Rule::new(config, origin, pack, path.to_path_buf(), index + 1)
                .with_context(|| format!("the rule {id}"))?;
            rule.compiled = compiled(index);
            if let Some(&tokens) = doc_tokens.get(index) {
                rule.required_tokens = tokens;
            }
            if let Some(&dispatch) = doc_dispatch.get(index) {
                rule.node_dispatch = dispatch;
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
        self.compile_filtered(mode, None, self.read_manifest()?)
    }

    /// The pack for one run on files that need `demand`. The package checks that look for code run
    /// only when the library is installed, so without it they stay out.
    fn compile_demand(&self, demand: &Demand, installed: Option<&Distributions>) -> Result<Pack> {
        let mut manifest = self.read_manifest()?;
        if installed.is_none_or(|installed| installed.version(self.module).is_none()) {
            manifest.packages.retain(|check| check.only_where.is_none());
        }
        self.compile_filtered(CompileMode::Parallel, Some(demand), manifest)
    }

    /// The pack with the documents that `demand` needs, or with all of them.
    fn compile_filtered(
        &self,
        mode: CompileMode,
        demand: Option<&Demand>,
        manifest: Manifest,
    ) -> Result<Pack> {
        let needed = |file: &RuleSource, index: usize| {
            demand.is_none_or(|demand| {
                let tokens = file.doc_tokens.get(index).copied().unwrap_or_default();
                demand.needs(self.document(file, index), tokens)
            })
        };
        let shapes = manifest.also_on.is_some()
            || (manifest.packages.iter()).any(|check| check.only_where.is_some());
        let matchers = self.rules.iter().any(|file| {
            let mut documents = 0..file.documents();
            documents.any(|index| self.document(file, index).is_some() && needed(file, index))
        });
        let globals = if shapes || matchers {
            self.globals()?
        } else {
            GlobalRules::default()
        };
        let compile_document = |file: &RuleSource, index: usize| -> Result<Vec<Rule>> {
            if !needed(file, index) {
                return Ok(Vec::new());
            }
            let yaml = &file.yaml[file.document_offsets[index]..file.document_offsets[index + 1]];
            compile_documents(
                Path::new(file.path),
                ast_grep_config::from_yaml_string(yaml, &globals)?,
                Origin::Embedded,
                Some(self.module),
                index,
                file.documents(),
                file.doc_tokens,
                file.doc_dispatch,
                |index| self.document(file, index),
            )
        };
        let compile = |file: &RuleSource| -> Result<Vec<Rule>> {
            let documents = 0..file.documents();
            let parts: Result<Vec<Vec<Rule>>> = match mode {
                CompileMode::Parallel => documents
                    .into_par_iter()
                    .map(|index| compile_document(file, index))
                    .collect(),
                CompileMode::Cached => documents
                    .map(|index| compile_document(file, index))
                    .collect(),
            };
            parts
                .map(|parts| parts.into_iter().flatten().collect())
                .with_context(|| format!("{}.yml", file.id()))
        };
        let per_file: Vec<Vec<Rule>> = match mode {
            CompileMode::Parallel => self.rules.par_iter().map(compile).collect::<Result<_>>()?,
            CompileMode::Cached => self.rules.iter().map(compile).collect::<Result<_>>()?,
        };
        let rules = per_file.into_iter().flatten().collect();
        let mut pack =
            Pack::library(self.module, manifest, rules, &globals, None).context("pack.yml")?;
        pack.docs = self.docs;
        if let Gate::Import { also_on_tokens, .. } = &mut pack.gate {
            *also_on_tokens = self.also_on_tokens;
        }
        Ok(pack)
    }

    /// The compiled form of the document at `index` of `file`, unless Rust code finds its matches.
    fn document(&self, file: &RuleSource, index: usize) -> Option<DocumentId> {
        xpd_rules::document(self.module, file.id(), u32::try_from(index).ok()?)
    }

    fn globals(&self) -> Result<GlobalRules> {
        global_utils((self.utils.iter()).map(|file| (Path::new(file.path), file.yaml)))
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
            self.globals()?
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

/// Candidate modules for one scanned source of `language`, before AST import and alsoOn checks.
/// Library packs run only on Python ([`Pack::applies`]), so other languages get only the packs
/// that run on every file.
pub(crate) fn source_modules(
    text: &str,
    language: SupportLang,
) -> impl Iterator<Item = &'static str> + '_ {
    let python = language == SupportLang::Python;
    SOURCES
        .iter()
        .filter(move |pack| {
            pack.every_file
                || (python
                    && (pack.import_tokens.iter().any(|token| text.contains(token))
                        || (pack.has_also_on
                            && (pack.also_on_tokens.is_empty()
                                || pack.also_on_tokens.iter().any(|token| text.contains(token))))))
        })
        .map(|pack| pack.module)
}

/// Whether the compiled documents of the bundled pack `module` run on a Python file. Unlike
/// [`Pack::applies`], this only looks for the words of an `alsoOn` setting.
pub(crate) fn runs_compiled(
    module: &str,
    src: &str,
    imported: &[String],
    selected: Option<&HashSet<&str>>,
) -> bool {
    if selected.is_some_and(|modules| !modules.contains(module)) {
        return false;
    }
    if WORKFLOW_PACKS.contains(&module) {
        return selected.is_some();
    }
    let pack = SOURCES.iter().find(|pack| pack.module == module);
    pack.is_some_and(|pack| {
        pack.every_file
            || imported.iter().any(|name| {
                let mut tokens = pack.import_tokens.iter();
                tokens.any(|token| imports_module(name, token))
            })
            || (pack.has_also_on
                && (pack.also_on_tokens.is_empty()
                    || pack.also_on_tokens.iter().any(|token| src.contains(token))))
    })
}

/// Whether the imported module `name` is `module` or inside it.
fn imports_module(name: &str, module: &str) -> bool {
    name.strip_prefix(module)
        .is_some_and(|tail| tail.is_empty() || tail.starts_with('.'))
}

/// Resolves a selector against bundled public IDs and their active version ranges.
pub(crate) fn selector_modules(
    selector: &str,
    installed: Option<&Distributions>,
) -> Result<Vec<&'static str>> {
    let mut modules = Vec::new();
    for pack in SOURCES {
        for &(id, bounds) in pack.selectors {
            if !names(selector, pack.module, id) {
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

/// Whether every document that `after` needs for the words of its files is one that `before`
/// needs too.
pub(crate) fn covers_words(before: &Demand, after: &Demand) -> bool {
    SOURCES.iter().all(|pack| {
        pack.rules.iter().all(|file| {
            (file.doc_tokens.iter().enumerate()).all(|(index, tokens)| {
                let document = pack.document(file, index);
                !after.needs(document, tokens) || before.needs(document, tokens)
            })
        })
    })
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

/// The packs that `needed` names and those that run on every file, with the documents that
/// `demand` needs, or with all of them.
pub(crate) fn check_packs(
    needed: &HashSet<&str>,
    selected: Option<&HashSet<&str>>,
    installed: Option<&Distributions>,
    demand: Option<&Demand>,
) -> Result<Vec<Arc<Pack>>> {
    SOURCES
        .par_iter()
        .enumerate()
        .filter(|(_, pack)| selected.is_none_or(|modules| modules.contains(pack.module)))
        .filter_map(|(index, pack)| {
            let explicit_workflow = WORKFLOW_PACKS.contains(&pack.module) && selected.is_some();
            if pack.every_file || needed.contains(pack.module) || explicit_workflow {
                let demand = demand.filter(|_| EMBEDDED_SLOTS[index].get().is_none());
                Some(match demand {
                    None => compile_check_pack(index, pack),
                    Some(demand) => pack
                        .compile_demand(demand, installed)
                        .map(Arc::new)
                        .with_context(|| format!("rules/{}", pack.module)),
                })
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
            let workflow: crate::workflow_id::WorkflowId = slug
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
            linter: None,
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
            linter: None,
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
                        linter: None,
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

    /// Whether this pack came from a project's local rule config rather than embedded rules.
    pub(crate) fn is_local(&self) -> bool {
        self.root.is_some()
    }

    /// Whether the pack has a rule for files of `language`.
    fn has_rules_for(&self, language: SupportLang) -> bool {
        self.rules
            .iter()
            .any(|rule| rule.rust_analyzer || rule.config.language == language)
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
                    && (imported
                        .iter()
                        .any(|imp| modules.iter().any(|name| imports_module(imp, name)))
                        || self.stand_in(root, src).is_some())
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
        (!self.docs.is_empty()).then(|| rule_url(&self.module, id))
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
    Ok(policies)
}

type CachedPackSlot = OnceLock<Result<Arc<Pack>, String>>;

static EMBEDDED_SLOTS: [CachedPackSlot; SOURCES.len()] = [const { OnceLock::new() }; SOURCES.len()];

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

/// The packages that the package checks of every embedded pack whose library `installed` has
/// ask the project to have, whatever `--rule` selects.
pub(crate) fn package_check_packages(installed: &Distributions) -> Vec<String> {
    SOURCES
        .iter()
        .filter(|source| installed.version(source.module).is_some())
        .filter_map(|source| embedded_pack(source.module).ok())
        .flat_map(|pack| {
            pack.package_checks
                .iter()
                .map(|check| check.package.clone())
                .collect::<Vec<_>>()
        })
        .collect()
}

/// The `installed` version of each embedded pack's library, in the order of the packs. Two
/// venvs with the same answer get the same embedded rules.
pub(crate) fn installed_versions(installed: Option<&Distributions>) -> Vec<Option<Version>> {
    SOURCES
        .iter()
        .map(|source| installed.and_then(|found| found.version(source.module).cloned()))
        .collect()
}

/// Conventional import aliases for a module path, so `np.ptp` in a pattern names `numpy.ptp`.
const IMPORT_ALIASES: &[(&str, &str)] = &[
    ("numpy", "np"),
    ("pandas", "pd"),
    ("polars", "pl"),
    ("scipy", "sp"),
    ("statsmodels.api", "sm"),
    ("matplotlib.pyplot", "plt"),
    ("seaborn", "sns"),
    ("lightgbm", "lgb"),
    ("xgboost", "xgb"),
    ("cvxpy", "cp"),
    ("jax.numpy", "jnp"),
    ("plotly.express", "px"),
    ("plotly.graph_objects", "go"),
];

/// What one rule document targets, read from its `pattern` and `regex` values outside `not:`.
#[derive(Default)]
struct RuleTarget {
    /// Dotted chains that start with a name, such as `np.ptp` or `scipy.misc.derivative`.
    chains: BTreeSet<String>,
    /// Names reached through a metavariable or a call, such as `ptp` in `$X.ptp()`.
    members: BTreeSet<String>,
    /// Names that stand alone, such as `derivative` in `derivative($$$)`.
    names: BTreeSet<String>,
    /// Every `regex` of the rule.
    regexes: Vec<regex::Regex>,
    /// The words that the rule's regexes spell out, such as `zeros` and `brentq`.
    words: BTreeSet<String>,
    /// Whether a chain or regex spells the pack's own module or its alias, such as `scipy.misc`.
    pins_package: bool,
}

/// The rules of one pack and the symbol paths each of them targets.
pub(crate) struct RuleTargets {
    rules: Vec<(String, RuleTarget)>,
}

impl RuleTargets {
    /// The rules that target the symbol `path`.
    ///
    /// A rule targets it when a pattern chain equals the path, a dotted suffix of it with two or
    /// more segments, or its aliased form, or when a regex matches one of those or an import
    /// statement of the path and the rule's regexes spell out each segment of the path. A rule
    /// that names only the last segment, as a bare pattern name, a regex or `$X.name`, targets
    /// the path when it also resolves the parent module, or, for a
    /// bare name or regex, when it spells no module of the pack at all; `$X.name` alone targets
    /// methods and properties. Replacement text and `not:` branches never link a rule.
    pub(crate) fn rules_for(&self, path: &str, callable: Option<CallableKind>) -> Vec<String> {
        let (parent, leaf) = path.rsplit_once('.').unwrap_or(("", path));
        let member = matches!(
            callable,
            Some(CallableKind::Method | CallableKind::Property)
        );
        let forms = path_forms(path, 2);
        let parent_forms = if parent.is_empty() {
            Vec::new()
        } else {
            path_forms(parent, 1)
        };
        let imports = [
            format!("from {parent} import {leaf}"),
            format!("import {path}"),
        ];
        self.rules
            .iter()
            .filter(|(_, target)| {
                let named = target.names.contains(leaf) || target.spells(leaf);
                let reached = target.members.contains(leaf);
                target.resolves(&forms)
                    || imports
                        .iter()
                        .any(|import| target.spells_import(import, path))
                    || (member && reached)
                    || ((named || reached) && target.resolves(&parent_forms))
                    || (named && !target.pins_package)
            })
            .map(|(id, _)| id.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }
}

impl RuleTarget {
    fn resolves(&self, forms: &[String]) -> bool {
        forms
            .iter()
            .any(|form| self.chains.contains(form) || self.spells(form))
    }

    /// Whether a regex matches the dotted `text` and the rule spells out each of its segments.
    fn spells(&self, text: &str) -> bool {
        self.spells_import(text, text)
    }

    /// Whether a regex matches `text`, such as an import statement of `path`, and the rule
    /// spells out each segment of `path`.
    fn spells_import(&self, text: &str, path: &str) -> bool {
        path.split('.').all(|segment| self.words.contains(segment))
            && self.regexes.iter().any(|regex| regex.is_match(text))
    }

    fn add_regex(&mut self, text: &str, aliases: &[&str]) {
        static ESCAPE: OnceLock<regex::Regex> = OnceLock::new();
        let escape = ESCAPE.get_or_init(|| regex::Regex::new(r"\\.").expect("valid"));
        if let Ok(regex) = regex::Regex::new(text) {
            let words: BTreeSet<String> = escape
                .replace_all(text, " ")
                .split(|c: char| !c.is_alphanumeric() && c != '_')
                .filter(|word| !word.is_empty())
                .map(str::to_owned)
                .collect();
            self.pins_package |= aliases.iter().any(|alias| words.contains(*alias));
            self.words.extend(words);
            self.regexes.push(regex);
        }
    }

    fn add_pattern(&mut self, text: &str, aliases: &[&str]) {
        static FROM_IMPORT: OnceLock<regex::Regex> = OnceLock::new();
        static CHAIN: OnceLock<regex::Regex> = OnceLock::new();
        static NAME: OnceLock<regex::Regex> = OnceLock::new();
        let from_import = FROM_IMPORT.get_or_init(|| {
            regex::Regex::new(r"from\s+([A-Za-z_][\w.]*)\s+import\s+([\w\s,]+)").expect("valid")
        });
        let chain = CHAIN.get_or_init(|| {
            regex::Regex::new(r"(\$*[A-Za-z_]\w*|[)\]])((?:\s*\.\s*[A-Za-z_]\w*)+)").expect("valid")
        });
        let name = NAME.get_or_init(|| regex::Regex::new(r"[$.\w]*[A-Za-z_]\w*").expect("valid"));
        let mut add_chain = |chain: String| {
            let head = chain.split('.').next().unwrap_or_default();
            self.pins_package |= aliases.contains(&head);
            self.chains.insert(chain);
        };
        for found in from_import.captures_iter(text) {
            for imported in found[2].split(',').map(str::trim).filter(|n| !n.is_empty()) {
                add_chain(format!("{}.{imported}", &found[1]));
            }
        }
        for found in chain.captures_iter(text) {
            let head = &found[1];
            let tail: Vec<&str> = found[2]
                .split('.')
                .map(str::trim)
                .filter(|segment| !segment.is_empty())
                .collect();
            if head.starts_with('$') || head == ")" || head == "]" {
                self.members
                    .extend(tail.iter().map(|segment| (*segment).to_owned()));
            } else {
                add_chain(format!("{head}.{}", tail.join(".")));
            }
        }
        for found in name.find_iter(text) {
            let token = found.as_str();
            if !token.contains(['.', '$']) && !pack_names::is_generic_token(token) {
                self.names.insert(token.to_owned());
            }
        }
    }
}

/// `path`, its dotted suffixes with at least `min_segments` segments, and its aliased form.
fn path_forms(path: &str, min_segments: usize) -> Vec<String> {
    let segments: Vec<&str> = path.split('.').collect();
    let mut forms: Vec<String> = (0..segments.len())
        .filter(|start| start == &0 || segments.len() - start >= min_segments)
        .map(|start| segments[start..].join("."))
        .collect();
    for (module, alias) in IMPORT_ALIASES {
        if let Some(rest) = path.strip_prefix(module)
            && (rest.is_empty() || rest.starts_with('.'))
        {
            forms.push(format!("{alias}{rest}"));
        }
    }
    forms
}

/// Which symbols each rule of the embedded pack `module` targets, for `find` to show beside
/// a symbol.
pub(crate) fn symbol_rules(module: &str) -> Result<RuleTargets> {
    let mut rules = Vec::new();
    let mut aliases = vec![module];
    aliases.extend(
        IMPORT_ALIASES
            .iter()
            .filter(|(path, _)| *path == module)
            .map(|(_, alias)| *alias),
    );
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
                let mut target = RuleTarget::default();
                let mut open = vec![
                    value.get("rule").unwrap_or(&null),
                    value.get("constraints").unwrap_or(&null),
                ];
                if let Some(holds) = value.pointer("/metadata/holds") {
                    open.push(holds);
                }
                let mut seen = BTreeSet::new();
                while let Some(part) = open.pop() {
                    let mut used = BTreeSet::new();
                    collect_targets(part, &aliases, &mut target, &mut used);
                    for name in used {
                        if seen.insert(name.clone())
                            && let Some(util) = own.get(&name).or_else(|| shared.get(name.as_str()))
                        {
                            open.push(util.get("rule").unwrap_or(util));
                        }
                    }
                }
                rules.push((format!("{}/{}", module, rule.id()), target));
            }
        }
    }
    Ok(RuleTargets { rules })
}

/// Adds the `pattern` and `regex` values of `value` outside `not:` to `target`, and the utility
/// rules it names with `matches:` to `used`.
fn collect_targets(
    value: &serde_json::Value,
    aliases: &[&str],
    target: &mut RuleTarget,
    used: &mut BTreeSet<String>,
) {
    match value {
        serde_json::Value::Object(fields) => {
            for (key, value) in fields {
                match key.as_str() {
                    "not" => {}
                    "pattern" => {
                        if let Some(text) = value
                            .as_str()
                            .or_else(|| value.get("context").and_then(|c| c.as_str()))
                        {
                            target.add_pattern(text, aliases);
                        }
                    }
                    "regex" => {
                        if let Some(text) = value.as_str() {
                            target.add_regex(text, aliases);
                        }
                    }
                    "matches" => {
                        if let Some(name) = value.as_str() {
                            used.insert(name.to_owned());
                        }
                        if let Some(calls) = value.as_object() {
                            used.extend(calls.keys().cloned());
                            for arguments in calls.values() {
                                collect_targets(arguments, aliases, target, used);
                            }
                        }
                    }
                    _ => collect_targets(value, aliases, target, used),
                }
            }
        }
        serde_json::Value::Array(values) => {
            for value in values {
                collect_targets(value, aliases, target, used);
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
    /// The declared severity: `error`, `warning`, `info` or `hint`.
    pub severity: &'static str,
    /// The `metadata.style` mark of the document, as `house`, when it has one.
    pub style: Option<&'static str>,
    /// Whether the document declares a `refactorBrief` fix plan.
    pub has_refactor_brief: bool,
    pub has_unindexed_ast_root: bool,
    pub has_empty_or_generic_tokens: bool,
}

/// The severity every package check of a pack manifest reports at, as `info`, `warning`, ...
#[must_use]
pub fn package_check_severity() -> &'static str {
    PACKAGE_CHECK_SEVERITY.as_str()
}

/// The `<module>/<id>` of every package check in the embedded pack manifests.
///
/// # Errors
///
/// Returns an error if an embedded pack fails to compile.
pub fn embedded_package_check_ids() -> Result<Vec<String>> {
    Ok(embedded()?
        .iter()
        .flat_map(|pack| {
            pack.package_checks
                .iter()
                .map(|check| format!("{}/{}", pack.module, check.id))
        })
        .collect())
}

/// Compiles every embedded rule document and extracts admission facts keyed by `<path>#<index>`.
///
/// # Errors
///
/// Returns an error if any embedded rule or utility YAML fails to compile.
pub fn embedded_rule_doc_facts() -> Result<Vec<EmbeddedRuleDocFact>> {
    use ast_grep_core::Matcher as _;
    use rayon::prelude::*;

    let pack_utils: Vec<ast_grep_config::GlobalRules> = SOURCES
        .par_iter()
        .map(|source| {
            global_utils(
                source
                    .utils
                    .iter()
                    .map(|file| (Path::new(file.path), file.yaml)),
            )
        })
        .collect::<Result<_>>()?;

    let work: Vec<(usize, &PackSource, &RuleSource)> = SOURCES
        .iter()
        .enumerate()
        .flat_map(|(pack_idx, source)| {
            source
                .rules
                .iter()
                .map(move |file| (pack_idx, source, file))
        })
        .collect();

    let per_file: Vec<Vec<EmbeddedRuleDocFact>> = work
        .par_iter()
        .map(|&(pack_idx, source, file)| {
            let globals = &pack_utils[pack_idx];
            let path = Path::new(file.path);
            let configs = ast_grep_config::from_yaml_string::<SupportLang>(file.yaml, globals)
                .with_context(|| format!("compiling {}", file.path))?;
            let count = configs.len();
            let mut file_facts = Vec::with_capacity(count);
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
                            .all(|token| crate::pack_names::is_generic_token(token))
                    });
                file_facts.push(EmbeddedRuleDocFact {
                    doc_id: format!("{}#{index}", file.path),
                    rule_path: file.path.to_owned(),
                    rule_id: format!("{}/{}", rule.id.package(), rule.id.name()),
                    pack_module: source.module.to_owned(),
                    severity: match rule.config.severity {
                        Severity::Error => "error",
                        Severity::Warning => "warning",
                        Severity::Info => "info",
                        Severity::Hint => "hint",
                        Severity::Off => "off",
                    },
                    style: rule.style.map(crate::style::Mark::as_str),
                    has_refactor_brief: rule.fix_plan.as_ref().is_some_and(|plan| {
                        plan.kind() == crate::fix_spec::FixPlanKind::RefactorBrief
                    }),
                    has_unindexed_ast_root: rule.config.matcher.potential_kinds().is_none(),
                    has_empty_or_generic_tokens,
                });
            }
            Ok(file_facts)
        })
        .collect::<Result<_>>()?;

    Ok(per_file.into_iter().flatten().collect())
}

/// Whether a rule selector (`pandas`, `chained-assignment`, or `pandas/chained-assignment`)
/// matches a rule `id` in `package`.
pub(crate) fn names(selector: &str, package: &str, id: &str) -> bool {
    match selector.split_once('/') {
        Some((in_package, rule)) => in_package == package && rule == id,
        None => selector == package || selector == id,
    }
}

#[cfg(test)]
#[path = "../tests/unit/symbol_rule_links.rs"]
mod symbol_rule_links_tests;
