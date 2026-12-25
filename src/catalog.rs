//! The rule catalog of one project: the packs that ship with xpd, the project's own rules, and
//! xpd's rule about suppression comments. `xpd check` and the language server both read their
//! rules from it.

mod local;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::severity::Severity;
use anyhow::{Context, Result, bail};
use ast_grep_language::SupportLang;
use serde_json::{Value, json};

pub(crate) use self::local::LocalProject;
use crate::category::{Categories, Category, Policy, RuleCategory};

/// Loads bundled and optional project category policies into a [`Categories`] resolver.
pub(crate) fn load_categories(config: Option<&Path>) -> Result<Categories> {
    let bundled = pack::category_policies()?;
    let mut project = BTreeMap::<String, Policy>::new();
    if let Some(config) = config {
        for (package, policy) in LocalProject::category_policies(config)? {
            project.entry(package).or_insert(policy);
        }
    }
    Ok(Categories::from_policies(bundled, project))
}

/// Loads category policies for the current working directory.
pub(crate) fn current_categories() -> Result<Categories> {
    let config = LocalProject::find(&std::env::current_dir()?)?;
    load_categories(config.as_deref())
}
use crate::detection::Demand;
use crate::fix_safety::Applicability;
pub(crate) use crate::pack::names;
use crate::pack::{self, Pack, PackageCheck};
use crate::rule::Rule;
use crate::rule_id::RuleId;
use crate::style::{Mark, Style};
use crate::venv::Distributions;
use crate::version::Version;

/// The rules of one project for one set of installed libraries.
#[derive(Debug)]
pub(crate) struct Catalog {
    /// The embedded packs in name order, then the project's packs, then xpd's own pack. A
    /// scan reports the issues at one place in this order.
    pub(crate) packs: Vec<Arc<Pack>>,
    /// The project whose rules the catalog holds beside the embedded ones.
    pub(crate) project: Option<LocalProject>,
    /// Effective reporting style applied to all packs in this catalog.
    pub(crate) style: Style,
    /// Installed versions of the packages present in this catalog.
    versions: HashMap<String, Version>,
    /// Active rule and severity filter applied without cloning compiled packs.
    filters: Filters,
}

/// Which rules of a catalog a run uses.
#[derive(Debug, Default, Clone)]
pub(crate) struct Filters {
    /// When not empty, only the rules and package checks that one entry names: a package such
    /// as `pandas`, a rule such as `chained-assignment`, or both as
    /// `pandas/chained-assignment`.
    pub(crate) rules: Vec<String>,
    /// The lowest severity that still runs.
    pub(crate) severity: Option<Severity>,
}

impl Filters {
    pub(crate) fn is_empty(&self) -> bool {
        self.rules.is_empty() && self.severity.is_none()
    }

    fn keeps(&self, package: &str, id: &str, severity: Severity) -> bool {
        (self.rules.is_empty()
            || self
                .rules
                .iter()
                .any(|selector| names(selector, package, id)))
            && self.severity.is_none_or(|lowest| severity >= lowest)
    }

    /// Returns the embedded pack modules that `self.rules` can match, or `None` when a bare rule
    /// selector requires inspecting every embedded pack.
    fn embedded_modules<'a>(&'a self, local: &'a [Pack]) -> Option<HashSet<&'a str>> {
        if self.rules.is_empty() {
            return None;
        }
        let mut modules = HashSet::new();
        for selector in &self.rules {
            if let Some((package, _)) = selector.split_once('/') {
                modules.insert(package);
            } else if pack::has_embedded_module(selector) {
                modules.insert(selector.as_str());
            } else {
                return None;
            }
        }
        for pack in local {
            if pack::has_embedded_module(&pack.module) {
                modules.insert(pack.module.as_str());
            }
        }
        Some(modules)
    }
}

/// Which local rule languages a scan is allowed to compile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LocalRuleLanguages {
    All,
}

impl LocalRuleLanguages {
    /// Whether local rules may be compiled and run for this source language.
    pub(crate) fn allows(self, _language: SupportLang) -> bool {
        let Self::All = self;
        true
    }
}

impl Catalog {
    pub(crate) fn config(root: &Path, given: Option<&Path>) -> Result<Option<PathBuf>> {
        given.map_or_else(
            || LocalProject::find(root),
            |path| Ok(Some(path.to_path_buf())),
        )
    }

    pub(crate) fn load(
        config: Option<&Path>,
        installed: Option<&Distributions>,
        style: Style,
    ) -> Result<Self> {
        match config {
            Some(config) => Self::load_config(config, installed, style),
            None => Self::embedded(installed, style),
        }
    }

    /// Loads the project catalog, compiling only embedded packs that `filters` can match.
    pub(crate) fn load_filtered(
        config: Option<&Path>,
        installed: Option<&Distributions>,
        style: Style,
        languages: LocalRuleLanguages,
        filters: &Filters,
    ) -> Result<Self> {
        let (local, project) = match config {
            Some(config) => {
                let (project, packs) = LocalProject::read_with_languages(config, languages)?;
                (packs, Some(project))
            }
            None => (Vec::new(), None),
        };
        Self::assemble_filtered(local, project, installed, style, filters)
    }

    /// Reads local packs and validates selectors before discovering target files.
    pub(crate) fn check_local(
        config: Option<&Path>,
        installed: Option<&Distributions>,
        style: Style,
        filters: &Filters,
    ) -> Result<(Self, Option<HashSet<&'static str>>)> {
        let (project, local) = match config {
            Some(path) => {
                let (project, packs) = LocalProject::read(path)?;
                (Some(project), packs)
            }
            None => (None, Vec::new()),
        };
        let mut sources = DeclaredSources::default();
        for rule in local.iter().flat_map(|pack| &pack.rules) {
            if let Some(first) = pack::declared_source(&rule.declared_id)
                .filter(|first| *first != rule.source())
                .or_else(|| sources.record(rule))
            {
                bail!(
                    "the rule {} is in {} and in {}",
                    rule.id,
                    first.display(),
                    rule.source().display()
                );
            }
        }
        let packs: Vec<_> = local.into_iter().map(Arc::new).collect();
        let versions = installed_pack_versions(&packs, installed);
        let catalog = Self {
            packs,
            project,
            versions,
            style,
            filters: filters.clone(),
        };
        let mut selected = HashSet::new();
        for selector in &filters.rules {
            let modules = pack::selector_modules(selector, installed)?;
            if modules.is_empty() && !catalog.knows_selector(selector) {
                bail!(
                    "no rule or package is named {selector}. Run `uvx xpd@latest find \"<query>\" --kind rule` to search rules"
                );
            }
            selected.extend(modules);
        }
        Ok((catalog, (!filters.rules.is_empty()).then_some(selected)))
    }

    pub(crate) fn add_manifest_package_checks(
        &mut self,
        selected: Option<&HashSet<&str>>,
        installed: Option<&Distributions>,
    ) -> Result<()> {
        let packs =
            pack::manifest_package_checks(selected, installed).context("invalid embedded rules")?;
        self.versions
            .extend(installed_pack_versions(&packs, installed));
        self.packs = packs;
        Ok(())
    }

    /// Ensures the embedded `untangle` workspace pack is loaded on warm-cache runs when selected.
    pub(crate) fn add_untangle_pack(&mut self, selected: Option<&HashSet<&str>>) -> Result<()> {
        if selected.is_some_and(|modules| !modules.contains("untangle"))
            || self.packs.iter().any(|pack| pack.module == "untangle")
        {
            return Ok(());
        }
        let pack = pack::embedded_pack("untangle").context("invalid embedded rules")?;
        self.packs.push(pack);
        Ok(())
    }

    /// Replaces the packs with the bundled ones that a run on some files needs, and with `local`.
    /// Without `demand`, every document of those packs is ready to run.
    pub(crate) fn load_check_packs(
        &mut self,
        local: &[Arc<Pack>],
        needed: &HashSet<&str>,
        selected: Option<&HashSet<&str>>,
        installed: Option<&Distributions>,
        demand: Option<&Demand>,
    ) -> Result<()> {
        let mut packs = pack::check_packs(needed, selected, installed, demand)
            .context("invalid embedded rules")?;
        self.versions
            .extend(installed_pack_versions(&packs, installed));
        packs.extend_from_slice(local);
        if self.filters.is_empty() {
            packs.push(Pack::suppressions()?);
        }
        self.packs = packs;
        Ok(())
    }

    /// The catalog for the project of the project file `config`.
    pub(crate) fn load_config(
        config: &Path,
        installed: Option<&Distributions>,
        style: Style,
    ) -> Result<Self> {
        Self::load_filtered(
            Some(config),
            installed,
            style,
            LocalRuleLanguages::All,
            &Filters::default(),
        )
    }

    /// The catalog of the rules that ship with xpd, whatever project the run is in.
    pub(crate) fn embedded(installed: Option<&Distributions>, style: Style) -> Result<Self> {
        Self::embedded_filtered(installed, style, &Filters::default())
    }

    /// The embedded catalog, compiling only the packs that `filters` can match.
    pub(crate) fn embedded_filtered(
        installed: Option<&Distributions>,
        style: Style,
        filters: &Filters,
    ) -> Result<Self> {
        Self::assemble_filtered(Vec::new(), None, installed, style, filters)
    }

    fn assemble_filtered(
        local: Vec<Pack>,
        project: Option<LocalProject>,
        installed: Option<&Distributions>,
        style: Style,
        filters: &Filters,
    ) -> Result<Self> {
        let mut packs = match filters.embedded_modules(&local) {
            Some(modules) => pack::embedded_selected(&modules),
            None => pack::embedded(),
        }
        .context("invalid embedded rules")?;
        packs.extend(local.into_iter().map(Arc::new));
        if filters.is_empty() {
            packs.push(Pack::suppressions()?);
        }
        let mut sources = DeclaredSources::default();
        for rule in packs.iter().flat_map(|pack| &pack.rules) {
            if let Some(first) = sources.record(rule) {
                bail!(
                    "the rule {} is in {} and in {}",
                    rule.id,
                    first.display(),
                    rule.source().display()
                );
            }
        }
        let versions = installed_pack_versions(&packs, installed);
        let mut catalog = Self {
            packs,
            project,
            style,
            versions,
            filters: Filters::default(),
        };
        catalog.select(filters)?;
        Ok(catalog)
    }

    fn rule_is_version_active(&self, pack: &Pack, rule: &Rule) -> bool {
        rule_applies_to_version(rule, self.versions.get(&pack.module))
    }

    /// Rules of `pack` that are active for the installed version and current filters.
    pub(crate) fn active_rules<'a>(&'a self, pack: &'a Pack) -> impl Iterator<Item = &'a Rule> {
        let version = self.versions.get(&pack.module);
        pack.rules
            .iter()
            .filter(move |rule| rule_matches(pack, rule, version, self.style, &self.filters))
    }

    /// Whether `pack` is a workflow-only pack (`feature-engineering` or `time-series`) explicitly
    /// selected via `--rule`.
    pub(crate) fn is_explicit_workflow_pack(&self, pack: &Pack) -> bool {
        !self.filters.rules.is_empty()
            && pack::WORKFLOW_PACKS.contains(&pack.module.as_str())
            && self.active_rules(pack).next().is_some()
    }

    /// Clones embedded packs matching `rules` with a narrower rule filter for targeted verification.
    pub(crate) fn with_rules_filter(&self, rules: Vec<String>) -> Self {
        let mut wanted_packs: Option<HashSet<&str>> = Some(HashSet::new());
        for selector in &rules {
            if let Some((pkg, _)) = selector.split_once('/') {
                if let Some(set) = wanted_packs.as_mut() {
                    set.insert(pkg);
                }
            } else if self.packs.iter().any(|p| p.module == selector.as_str()) {
                if let Some(set) = wanted_packs.as_mut() {
                    set.insert(selector.as_str());
                }
            } else {
                wanted_packs = None;
                break;
            }
        }
        let packs = match wanted_packs {
            Some(set) => self
                .packs
                .iter()
                .filter(|pack| set.contains(pack.module.as_str()))
                .cloned()
                .collect(),
            None => self.packs.clone(),
        };
        Self {
            packs,
            project: None,
            style: self.style,
            versions: self.versions.clone(),
            filters: Filters {
                rules,
                severity: self.filters.severity,
            },
        }
    }

    /// Versioned-out rules of `pack` that still consume suppression comments.
    pub(crate) fn inactive_rules<'a>(&'a self, pack: &'a Pack) -> impl Iterator<Item = &'a Rule> {
        let version = self.versions.get(&pack.module);
        pack.rules
            .iter()
            .filter(move |rule| !rule_applies_to_version(rule, version))
    }

    /// Package checks of `pack` that match the current filters.
    pub(crate) fn active_package_checks<'a>(
        &'a self,
        pack: &'a Pack,
    ) -> impl Iterator<Item = &'a PackageCheck> {
        pack.package_checks.iter().filter(|check| {
            self.filters
                .keeps(&pack.module, &check.id, pack::PACKAGE_CHECK_SEVERITY)
        })
    }

    fn knows_selector(&self, selector: &str) -> bool {
        self.packs.iter().any(|pack| {
            let checks = pack.package_checks.iter().map(|check| check.id.as_str());
            let mut ids = pack
                .rules
                .iter()
                .filter(|rule| self.rule_is_version_active(pack, rule))
                .map(|rule| rule.id.name())
                .chain(checks);
            ids.any(|id| names(selector, &pack.module, id))
        })
    }

    /// Keeps the rules and package checks that `filters` select. A filtered catalog no longer
    /// reports unused suppression comments, because a comment may be for a rule that is left
    /// out of the run.
    fn select(&mut self, filters: &Filters) -> Result<()> {
        if filters.is_empty() {
            return Ok(());
        }
        self.packs
            .retain(|pack| pack.unused_suppression().is_none());
        for selector in &filters.rules {
            if !self.knows_selector(selector) {
                bail!(
                    "no rule or package is named {selector}. Run `uvx xpd@latest find \"<query>\" --kind rule` to search rules"
                );
            }
        }
        self.filters = filters.clone();
        let Self {
            packs,
            style,
            versions,
            filters: active_filters,
            ..
        } = self;
        let style = *style;
        packs.retain(|pack| {
            let version = versions.get(&pack.module);
            pack.rules
                .iter()
                .any(|rule| rule_matches(pack, rule, version, style, active_filters))
                || pack.package_checks.iter().any(|check| {
                    active_filters.keeps(&pack.module, &check.id, pack::PACKAGE_CHECK_SEVERITY)
                })
        });
        Ok(())
    }

    /// Checks an editor's rule document with the project's utilities and declared IDs.
    pub(crate) fn validate_document(&self, path: &Path, text: &str) -> Result<()> {
        let Some(project) = &self.project else {
            return Ok(());
        };
        let rules = project.check_document(path, text)?;
        let mut sources = DeclaredSources::default();
        for rule in self.packs.iter().flat_map(|pack| &pack.rules) {
            let _ = sources.record(rule);
        }
        for rule in &rules {
            if let Some(other) = sources.record(rule) {
                bail!(
                    "duplicate rule id in {}: the rule {} is also in {}",
                    rule.source().display(),
                    rule.id,
                    other.display()
                );
            }
        }
        Ok(())
    }
}

#[derive(Default)]
struct DeclaredSources<'a>(HashMap<&'a RuleId, &'a Path>);

impl<'a> DeclaredSources<'a> {
    fn record(&mut self, rule: &'a Rule) -> Option<&'a Path> {
        let first = *self
            .0
            .entry(&rule.declared_id)
            .or_insert_with(|| rule.source());
        (first != rule.source()).then_some(first)
    }
}

#[derive(Debug)]
pub(crate) enum HelpLink {
    Url(String),
    File(std::path::PathBuf),
}

impl Catalog {
    pub(crate) fn help(&self, id: &RuleId) -> Option<(&str, Option<HelpLink>)> {
        let name = id.name();
        let find = |rule: &&Rule| {
            if id.source().is_some() {
                rule.id == *id
            } else {
                rule.id.name() == name
            }
        };
        let (pack, rule) = self
            .packs
            .iter()
            .filter(|pack| pack.module == id.package())
            .find_map(|pack| {
                let rule = self.active_rules(pack).find(find);
                (rule.is_some() || (id.source().is_none() && pack.doc(name).is_some()))
                    .then_some((pack, rule))
            })?;
        let doc = pack.doc(name).or_else(|| {
            rule.map(|rule| rule.config.note.as_deref().unwrap_or(&rule.config.message))
        })?;
        let url = pack
            .page(name)
            .or_else(|| rule.and_then(|rule| rule.config.url.clone()));
        let link = url
            .map(HelpLink::Url)
            .or_else(|| rule.map(|rule| HelpLink::File(rule.source().to_owned())));
        Some((doc, link))
    }
}

/// What finds the matches of a rule. A rule with documents of several engines reports the last one
/// in this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Engine {
    /// Rust code.
    Native,
    /// The compiled rule program of [`xpd_lint`].
    Compiled,
    /// The matchers of ast-grep, for a rule of a project that does not compile and for a rule that
    /// is not about Python.
    AstGrep,
}

impl Engine {
    fn of(rule: &Rule) -> Self {
        if rule.rust_analyzer {
            Self::Native
        } else if rule.compiled.is_some() {
            Self::Compiled
        } else {
            Self::AstGrep
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Native => "native",
            Self::Compiled => "compiled",
            Self::AstGrep => "ast-grep",
        }
    }
}

/// One rule as the catalog lists it. A rule file may hold several documents with the same id,
/// one for each form the rule matches, and the catalog lists them as one rule: the highest
/// severity of its documents, the message of its first, the least safe fix, and the lowest
/// `since`, which is no version at all when one document applies to every version.
#[derive(Debug)]
pub(crate) struct Entry<'a> {
    pub(crate) id: RuleId,
    category: RuleCategory,
    /// The severity that the catalog's run reports the rule with.
    severity: Severity,
    /// What `metadata.style` marks the rule as. `None` for a rule that is not about style.
    style: Option<Mark>,
    /// The severity without a style setting, and the one with `style = "strict"`.
    by_style: [Severity; 2],
    message: &'a str,
    /// `None` when no document of the rule has a fix.
    fix: Option<Applicability>,
    /// Whether a document of the rule carries a `fixPlan`, which `xpd check --plan` and the MCP
    /// `fix_plan` tool turn into an edit.
    plan: bool,
    since: Option<&'a Version>,
    engine: Engine,
    /// The page about the rule. `None` for a local rule without `url`.
    url: Option<String>,
    /// The rule's Markdown, which its published page shows, or the `note` of a local rule.
    doc: Option<&'a str>,
}

impl Entry<'_> {
    pub(crate) fn categories(&self, policy: &Categories) -> BTreeSet<Category> {
        self.category.resolve(policy, &self.id)
    }

    /// One line per rule, such as
    /// `error [pandas/chained-assignment] (unsafe fix) Chained assignment writes to a copy ...`.
    pub(crate) fn line(&self) -> String {
        let fix = match self.remediation() {
            "none" => String::new(),
            "plan" => " (fix plan)".to_owned(),
            fix => format!(" ({fix} fix)"),
        };
        let since = self
            .since
            .map_or_default(|since| format!(" (since {since})"));
        format!(
            "{} [{}]{fix}{since} {}",
            self.severity, self.id, self.message
        )
    }

    /// How the rule's findings get fixed: `safe` or `unsafe` for the least safe direct fix of its
    /// documents, `plan` when they carry only a `fixPlan`, and `none` otherwise.
    pub(crate) fn remediation(&self) -> &'static str {
        match (self.fix, self.plan) {
            (Some(fix), _) => fix.as_str(),
            (None, true) => "plan",
            (None, false) => "none",
        }
    }

    pub(crate) fn to_json(&self) -> Value {
        json!({
            "package": self.id.package(),
            "rule": self.id.name(),
            "severity": self.severity.as_str(),
            "style": self.style.map(Mark::as_str),
            "severities": {
                Style::Default.as_str(): self.by_style[0].as_str(),
                Style::Strict.as_str(): self.by_style[1].as_str(),
            },
            "message": self.message,
            "fix": self.fix.map(Applicability::as_str),
            "remediation": self.remediation(),
            "since": self.since.map(ToString::to_string),
            "engine": self.engine.as_str(),
            "url": self.url,
            "doc": self.doc,
        })
    }

    /// Serializes this rule entry without its Markdown body, matching `xpd://rules` resources.
    pub(crate) fn to_summary_json(&self) -> Value {
        json!({
            "package": self.id.package(),
            "rule": self.id.name(),
            "severity": self.severity.as_str(),
            "style": self.style.map(Mark::as_str),
            "severities": {
                Style::Default.as_str(): self.by_style[0].as_str(),
                Style::Strict.as_str(): self.by_style[1].as_str(),
            },
            "message": self.message,
            "fix": self.fix.map(Applicability::as_str),
            "remediation": self.remediation(),
            "since": self.since.map(ToString::to_string),
            "engine": self.engine.as_str(),
            "url": self.url,
        })
    }

    /// Returns the rule's summary message.
    pub(crate) fn message(&self) -> &str {
        self.message
    }

    /// Returns the rule's Markdown documentation when available.
    pub(crate) fn doc(&self) -> Option<&str> {
        self.doc
    }
}

impl Catalog {
    /// The entries in `category`, or all of them. They carry their categories when `labelled` is
    /// set or a category is asked for.
    pub(crate) fn entries_in(
        &self,
        category: Option<Category>,
        labelled: bool,
    ) -> Result<Vec<(Entry<'_>, Option<BTreeSet<Category>>)>> {
        let project = self
            .project
            .as_ref()
            .map(|project| project.config.as_path());
        let policy = (labelled || category.is_some())
            .then(|| load_categories(project))
            .transpose()?;
        Ok(self
            .entries()
            .into_iter()
            .map(|entry| {
                let labels = policy.as_ref().map(|policy| entry.categories(policy));
                (entry, labels)
            })
            .filter(|(_, labels)| {
                category.is_none_or(|wanted| {
                    labels
                        .as_ref()
                        .is_some_and(|labels| labels.contains(&wanted))
                })
            })
            .collect())
    }

    /// Every rule of each pack and then its package checks, pack by pack.
    pub(crate) fn entries(&self) -> Vec<Entry<'_>> {
        let mut entries: Vec<Entry<'_>> = Vec::new();
        for pack in &self.packs {
            let first = entries.len();
            let page = |id: &str| pack.page(id);
            for rule in self.active_rules(pack) {
                let id = rule.id.name();
                let effective = rule.severity_under(self.style);
                let since = rule.since.as_ref();
                let by_style =
                    [Style::Default, Style::Strict].map(|style| rule.severity_under(style));
                match entries[first..]
                    .iter_mut()
                    .find(|entry| entry.id.name() == id)
                {
                    Some(entry) => {
                        entry.severity = entry.severity.max(effective);
                        entry.style = entry.style.or(rule.style);
                        for (highest, severity) in entry.by_style.iter_mut().zip(by_style) {
                            *highest = (*highest).max(severity);
                        }
                        entry.fix = entry.fix.max(rule.fix);
                        entry.plan |= rule.fix_plan.is_some();
                        entry.since = entry.since.zip(since).map(|(a, b)| a.min(b));
                        entry.engine = entry.engine.max(Engine::of(rule));
                    }
                    None => entries.push(Entry {
                        id: rule.id.clone(),
                        category: pack.rule_category(),
                        severity: effective,
                        style: rule.style,
                        by_style,
                        message: &rule.config.message,
                        fix: rule.fix,
                        plan: rule.fix_plan.is_some(),
                        since,
                        engine: match pack.unused_suppression() {
                            Some(_) => Engine::Native,
                            None => Engine::of(rule),
                        },
                        url: page(id).or_else(|| rule.config.url.clone()),
                        doc: pack.doc(id).or(rule.config.note.as_deref()),
                    }),
                }
            }
            entries.extend(self.active_package_checks(pack).map(|check| Entry {
                id: RuleId::qualified(&pack.module, &check.id),
                category: RuleCategory::Default(pack.default_category),
                severity: pack::PACKAGE_CHECK_SEVERITY,
                style: None,
                by_style: [pack::PACKAGE_CHECK_SEVERITY, pack::PACKAGE_CHECK_SEVERITY],
                message: &check.message,
                fix: None,
                plan: true,
                since: None,
                engine: match check.when.only_where {
                    Some(_) => Engine::AstGrep,
                    None => Engine::Native,
                },
                url: page(&check.id),
                doc: pack.doc(&check.id),
            }));
        }
        entries
    }
}

fn rule_applies_to_version(rule: &Rule, version: Option<&Version>) -> bool {
    version.map_or_else(
        || rule.applies_to_newest(),
        |installed| rule.applies_to(installed),
    )
}

fn rule_matches(
    pack: &Pack,
    rule: &Rule,
    version: Option<&Version>,
    style: Style,
    filters: &Filters,
) -> bool {
    rule_applies_to_version(rule, version)
        && filters.keeps(&pack.module, rule.id.name(), rule.severity_under(style))
}

fn installed_pack_versions(
    packs: &[Arc<Pack>],
    installed: Option<&Distributions>,
) -> HashMap<String, Version> {
    let Some(installed) = installed else {
        return HashMap::new();
    };
    let mut versions = HashMap::new();
    for pack in packs {
        if let Some(version) = installed.version(&pack.module) {
            versions
                .entry(pack.module.clone())
                .or_insert_with(|| version.clone());
        }
    }
    versions
}
