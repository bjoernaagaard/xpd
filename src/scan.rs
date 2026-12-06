//! Walks paths, fixes and lints each file with the rule packs that apply to it.

use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

use anyhow::{Context, Result};
use ast_grep_config::CombinedScan;
use ast_grep_core::matcher::MatcherExt;
use ast_grep_core::tree_sitter::StrDoc;
use ast_grep_core::{Language, Matcher, NodeMatch};
use ast_grep_language::SupportLang;
use serde::{Deserialize, Serialize};

use crate::bloat::FileSizeSummary;
use crate::catalog::Catalog;
use crate::fix_safety::Applicability;
use crate::ledger::python_ast::{is_optuna_integration_symbol, is_optuna_search_cv, resolved_call};
use crate::names::FileIndex;
use crate::pack::Pack;
use crate::pack_names::OWN_PACK;
use crate::package_check::Calls;
use crate::report::{Issue, Position, RelatedLocation};
use crate::rule::Rule;
use crate::rule_id::RuleId;
use crate::settings::Settings;
use crate::severity::Severity;
use crate::source::{File, files_under, is_python, language_of, read_source};
use crate::suppression::FileSuppressions;
use crate::syntax::{Node, Root, parse_as, parses_python_cells};
use crate::venv::Distributions;

/// How a file binds a name that it imports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Binding {
    /// `import <module> as <name>` (or `import <module>` when `name == module`), used as a dotted prefix.
    Alias,
    /// `from <module> import <name>`, which a fix uses bare.
    Member,
}

/// One name that a file imports from `module` under its own name or as an alias.
#[derive(Debug)]
struct Import {
    module: String,
    name: String,
    binding: Binding,
}

/// A name that a fix of a pack may write, which the file does not bind to its module.
#[derive(Debug, Clone, Copy)]
struct Unbound<'p> {
    name: &'p str,
    module: &'p str,
    binding: Binding,
}

impl Unbound<'_> {
    fn import_statement(&self) -> String {
        match self.binding {
            Binding::Alias if self.name == self.module => format!("import {}", self.module),
            Binding::Alias => format!("import {} as {}", self.module, self.name),
            Binding::Member => format!("from {} import {}", self.module, self.name),
        }
    }
}

/// The number of syntax errors in a parsed file.
fn syntax_errors(root: &Root) -> usize {
    let top = root.root();
    if !top.get_inner_node().has_error() {
        return 0;
    }
    top.dfs()
        .filter(|node| node.is_error() || node.is_missing())
        .count()
}

/// The files under `paths` that `catalog` and `settings` select, each once: Python files,
/// languages declared by local project rules or `[tool.xpd] languages`, and JS/TS/Go/Rust files
/// automatically when no Python files exist under `paths`. A path that is a file is always taken.
/// Folders respect `.gitignore`.
pub(crate) fn collect_files(
    root: &Path,
    paths: &[PathBuf],
    catalog: &Catalog,
    settings: &Settings,
) -> Result<Vec<PathBuf>> {
    let mut languages: HashSet<SupportLang> = (catalog.packs.iter())
        .filter(|pack| pack.is_local())
        .flat_map(|pack| catalog.active_rules(pack).map(|rule| rule.config.language))
        .filter(|language| *language != SupportLang::Python)
        .collect();
    languages.extend(settings.languages.iter().copied());
    let primary = files_under(root, paths, |path| {
        is_python(path) || SupportLang::from_path(path).is_some_and(|l| languages.contains(&l))
    })?;
    if !primary.is_empty() || !settings.languages.is_empty() {
        return Ok(primary);
    }
    files_under(root, paths, |path| {
        SupportLang::from_path(path).is_some_and(|lang| {
            crate::javascript::is_js_ts(lang) || crate::native_code::is_go_rust(lang)
        })
    })
}

/// What a scan found, after any fixes it wrote.
#[derive(Debug)]
pub(crate) struct Scanned {
    pub(crate) issues: Vec<Issue>,
    /// Number of fixes written to disk.
    pub(crate) fixed: usize,
    /// Number of files that could not be read.
    pub(crate) skipped: usize,
    /// Files where autofix stopped at the pass limit.
    pub(crate) pass_limit: Vec<PathBuf>,
    /// What the `onlyWhere` shapes of the package checks matched.
    pub(crate) calls: Calls,
}

/// A fix can create a match for another fix, so fixing repeats until nothing changes, at
/// most this many times per file.
pub(crate) const MAX_FIX_PASSES: usize = 100;

/// Lints each file, after applying fixes up to `fix` when it is set and writing them back.
pub(crate) fn scan(
    root: &Path,
    files: &[PathBuf],
    catalog: &Catalog,
    settings: &Settings,
    fix: Option<Applicability>,
) -> Result<Scanned> {
    use rayon::iter::{IntoParallelRefIterator, ParallelIterator};

    let cache = ScanCache::new(catalog);
    let per_file = files
        .par_iter()
        .map(|path| {
            let disk = root.join(path);
            let file = File {
                path,
                disk: Some(&disk),
            };
            scan_source(
                file,
                read_source(file).as_deref(),
                &cache,
                settings,
                fix,
                |_| true,
            )
        })
        .collect::<Result<Vec<_>>>()?;
    finish_scan(
        root,
        files,
        catalog,
        settings,
        fix,
        collect_scanned(per_file),
    )
}

pub(crate) fn finish_scan(
    root: &Path,
    files: &[PathBuf],
    catalog: &Catalog,
    settings: &Settings,
    fix: Option<Applicability>,
    scanned: Scanned,
) -> Result<Scanned> {
    if fix.is_some() {
        let mut updated = settings.clone();
        let mut edited = 0;
        for issue in &scanned.issues {
            if issue.fix.is_some()
                && issue.id.package() == "python"
                && issue.id.name() == "module-too-large"
            {
                let disk = root.join(&issue.file);
                let file = File {
                    path: &issue.file,
                    disk: Some(&disk),
                };
                let source = fs::read_to_string(&disk)?;
                let tree = parse_as(&source, SupportLang::Python);
                let summary = crate::bloat::summarize_file_sizes(&tree.root());
                if updated.ratchet.fix_module(file, &summary)? {
                    edited += 1;
                }
            }
        }
        if edited > 0 {
            let mut checked = scan(root, files, catalog, &updated, None)?;
            checked.fixed = scanned.fixed + edited;
            checked.pass_limit = scanned.pass_limit;
            checked.pass_limit.sort();
            return Ok(checked);
        }
    }
    Ok(scanned)
}

/// A newly activated pack defers the file before any changes reach disk.
pub(crate) fn scan_source(
    file: File<'_>,
    source: Option<&str>,
    cache: &ScanCache<'_>,
    settings: &Settings,
    fix: Option<Applicability>,
    loaded: impl FnMut(&str) -> bool,
) -> Result<ScannedFile> {
    let Some(source) = source else {
        return Ok(None);
    };
    let Some(allowed) = fix else {
        return Ok(Some((cache.report(file, source, settings), 0, None)));
    };
    let Some((fixed, report)) = cache.fix(
        file,
        source.to_owned(),
        allowed,
        Some(settings),
        loaded,
        |_| {},
    ) else {
        return Ok(None);
    };
    let (source, count, limit) = match fixed {
        Fixed::Converged { source, count } => (source, count, None),
        Fixed::PassLimit { source, count } => (source, count, Some(file.path.to_owned())),
    };
    if count > 0 {
        let disk = file.disk.context("missing file path for fix")?;
        fs::write(disk, source).with_context(|| format!("cannot write {}", file.path.display()))?;
    }
    Ok(Some((report, count, limit)))
}

pub(crate) type ScannedFile = Option<(Linted, usize, Option<PathBuf>)>;

pub(crate) fn collect_scanned(per_file: Vec<ScannedFile>) -> Scanned {
    let skipped = per_file.iter().filter(|file| file.is_none()).count();
    let mut scanned = Scanned {
        issues: Vec::new(),
        fixed: 0,
        skipped,
        pass_limit: Vec::new(),
        calls: Calls::default(),
    };
    for (linted, fixed, hit_limit) in per_file.into_iter().flatten() {
        scanned.fixed += fixed;
        if let Some(path) = hit_limit {
            scanned.pass_limit.push(path);
        }
        scanned
            .issues
            .extend(linted.found.into_iter().map(Found::into_issue));
        scanned.calls.merge(linted.calls);
    }
    scanned.pass_limit.sort();
    (scanned.issues).sort_by(|a, b| (&a.file, a.position).cmp(&(&b.file, b.position)));
    scanned
}

#[derive(Hash, PartialEq, Eq)]
struct ScanKey {
    packs: Vec<usize>,
    language: SupportLang,
    edits: Edits,
    suppressions: bool,
    paths: Vec<bool>,
}

enum Scanner<'c> {
    Combined(CombinedScan<'c, SupportLang>),
    Direct {
        rule_kinds: Vec<Vec<usize>>,
        max_kind: usize,
    },
}

struct ScanPlan<'c> {
    selected: Vec<(&'c Pack, &'c Rule)>,
    scanner: Scanner<'c>,
}

/// Collects maximal ASCII identifier tokens of length at least 2 from `src`.
pub(crate) fn collect_ident_tokens<'a>(src: &'a str, out: &mut HashSet<&'a str>) {
    let bytes = src.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_alphabetic() || bytes[i] == b'_' {
            let start = i;
            i += 1;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            if i - start >= 2 {
                out.insert(&src[start..i]);
            }
        } else {
            i += 1;
        }
    }
}

/// Which package checks need `onlyWhere` AST matching during a scan.
#[derive(Clone, Copy)]
pub(crate) enum PackageCheckScope<'c> {
    All,
    None,
    Installed(&'c Distributions),
}

pub(crate) struct ScanCache<'c> {
    catalog: &'c Catalog,
    package_checks: PackageCheckScope<'c>,
    unused: Option<(&'c Pack, &'c Rule)>,
    restricted: Vec<(&'c Pack, &'c Rule)>,
    plans: RwLock<HashMap<ScanKey, Arc<ScanPlan<'c>>>>,
}

impl<'c> ScanCache<'c> {
    pub(crate) fn catalog(&self) -> &'c Catalog {
        self.catalog
    }

    pub(crate) fn new(catalog: &'c Catalog) -> Self {
        Self::with_package_checks(catalog, PackageCheckScope::All)
    }

    pub(crate) fn for_env(catalog: &'c Catalog, installed: Option<&'c Distributions>) -> Self {
        let scope = installed.map_or(PackageCheckScope::None, PackageCheckScope::Installed);
        Self::with_package_checks(catalog, scope)
    }

    fn with_package_checks(catalog: &'c Catalog, package_checks: PackageCheckScope<'c>) -> Self {
        let restricted = catalog
            .packs
            .iter()
            .flat_map(|pack| {
                pack.rules
                    .iter()
                    .filter(|rule| rule.path_restricted() || reference_rule(rule))
                    .map(|rule| (pack.as_ref(), rule))
            })
            .collect();
        Self {
            catalog,
            package_checks,
            unused: catalog
                .packs
                .iter()
                .find_map(|pack| pack.unused_suppression().map(|rule| (pack.as_ref(), rule))),
            restricted,
            plans: RwLock::default(),
        }
    }

    /// Removing an unused directive needs the report scanner to account for every rule it can silence.
    fn fix_mode(&self, allowed: Applicability, source: &str) -> Edits {
        if source.contains("ast-grep-ignore")
            && self
                .unused
                .and_then(|(_, rule)| rule.fix)
                .is_some_and(|level| level <= allowed)
        {
            Edits::Report
        } else {
            Edits::Apply(allowed)
        }
    }

    fn path_mask(&self, file: File<'_>, settings: &Settings) -> Vec<bool> {
        self.restricted
            .iter()
            .map(|(pack, rule)| {
                rule.runs_on(&pack.glob_path(file))
                    && (!reference_rule(rule) || settings.references.enabled(rule.id.name(), file))
            })
            .collect()
    }

    fn plan(&self, key: ScanKey, file: File<'_>, settings: &Settings) -> Arc<ScanPlan<'c>> {
        if let Some(plan) = self.plans.read().expect("scan cache read lock").get(&key) {
            return Arc::clone(plan);
        }
        let mut selected = Vec::new();
        let mut inactive = Vec::new();
        for &idx in &key.packs {
            let pack = self.catalog.packs[idx].as_ref();
            let path = pack.glob_path(file);
            let runs_here = |rule: &&Rule| {
                !rule.rust_analyzer && rule.config.language == key.language && rule.runs_on(&path)
            };
            selected.extend(
                self.catalog
                    .active_rules(pack)
                    .filter(runs_here)
                    .filter(|rule| {
                        !reference_rule(rule) || settings.references.enabled(rule.id.name(), file)
                    })
                    .filter(|rule| match key.edits {
                        Edits::Report => true,
                        Edits::Apply(allowed) => rule.fix.is_some_and(|level| level <= allowed),
                    })
                    .map(|rule| (pack, rule)),
            );
            if key.suppressions && key.edits == Edits::Report {
                inactive.extend(
                    self.catalog
                        .inactive_rules(pack)
                        .filter(runs_here)
                        .map(|rule| &rule.config),
                );
            }
        }
        let scanner = if key.suppressions {
            let mut combined = CombinedScan::new(
                selected
                    .iter()
                    .map(|(_, rule)| &rule.config)
                    .chain(inactive)
                    .collect(),
            );
            if key.edits == Edits::Report
                && let Some((pack, rule)) = self.unused
            {
                combined.set_unused_suppression_rule(&rule.config);
                selected.push((pack, rule));
            }
            Scanner::Combined(combined)
        } else {
            let mut max_kind = 0usize;
            let rule_kinds: Vec<Vec<usize>> = selected
                .iter()
                .map(|(_, rule)| {
                    let Some(kinds) = rule.config.matcher.potential_kinds() else {
                        return Vec::new();
                    };
                    let mut list = Vec::new();
                    for kind in &kinds {
                        max_kind = max_kind.max(kind);
                        list.push(kind);
                    }
                    list
                })
                .collect();
            Scanner::Direct {
                rule_kinds,
                max_kind,
            }
        };
        Arc::clone(
            self.plans
                .write()
                .expect("scan cache write lock")
                .entry(key)
                .or_insert_with(|| Arc::new(ScanPlan { selected, scanner })),
        )
    }
}

fn reference_rule(rule: &Rule) -> bool {
    rule.id.package() == "python"
        && matches!(
            rule.id.name(),
            "citation-outside-references" | "source-derived-name"
        )
}

struct MatchedRule<'p, 'r> {
    pack: &'p Pack,
    rule: &'p Rule,
    matches: Vec<NodeMatch<'r, StrDoc<SupportLang>>>,
}

/// The rules of `packs` that report in the parsed file `root` of `language`, each with its
/// matches. One walk of the tree, in ast-grep's scanner, matches every selected rule and drops
/// the matches that a suppression comment names.
fn matched_rules<'p, 'r>(
    parsed: &Parsed<'r>,
    plan: &ScanPlan<'p>,
    file: File<'_>,
) -> (Vec<MatchedRule<'p, 'r>>, bool) {
    let root = parsed.root;
    let mut cross_file = false;
    match &plan.scanner {
        Scanner::Combined(combined) => {
            let mut matches: HashMap<_, _> = combined
                .scan(root, false)
                .matches
                .into_iter()
                .map(|(config, matches)| (std::ptr::from_ref(config), matches))
                .collect();
            let found = plan
                .selected
                .iter()
                .copied()
                .filter_map(|(pack, rule)| {
                    let raw = matches.remove(&std::ptr::from_ref(&rule.config))?;
                    if rule.has_unless_imported() {
                        cross_file = true;
                    }
                    let matches = rule.retain_matches(
                        root,
                        raw,
                        file.disk,
                        pack.library_in(root, parsed.src, parsed.index()),
                    );
                    (!matches.is_empty()).then_some(MatchedRule {
                        pack,
                        rule,
                        matches,
                    })
                })
                .collect();
            (found, cross_file)
        }
        Scanner::Direct {
            rule_kinds,
            max_kind,
        } => {
            let tokens = parsed.ident_tokens();
            let mut active_by_kind: Vec<Vec<usize>> = vec![Vec::new(); max_kind + 1];
            let mut any_active = false;
            for (idx, (_, rule)) in plan.selected.iter().enumerate() {
                if !rule.matches_tokens(tokens) {
                    continue;
                }
                for &kind in &rule_kinds[idx] {
                    active_by_kind[kind].push(idx);
                    any_active = true;
                }
            }
            if !any_active {
                return (Vec::new(), false);
            }
            let mut raw_by_rule: Vec<Vec<NodeMatch<'r, StrDoc<SupportLang>>>> =
                (0..plan.selected.len()).map(|_| Vec::new()).collect();
            for node in root.root().dfs() {
                let kind = usize::from(node.kind_id());
                let Some(rule_indices) = active_by_kind.get(kind) else {
                    continue;
                };
                for &idx in rule_indices {
                    if let Some(matched) =
                        plan.selected[idx].1.config.matcher.match_node(node.clone())
                    {
                        raw_by_rule[idx].push(matched);
                    }
                }
            }
            let found = plan
                .selected
                .iter()
                .copied()
                .zip(raw_by_rule)
                .filter_map(|((pack, rule), raw)| {
                    if raw.is_empty() {
                        return None;
                    }
                    if rule.has_unless_imported() {
                        cross_file = true;
                    }
                    let matches = rule.retain_matches(
                        root,
                        raw,
                        file.disk,
                        pack.library_in(root, parsed.src, parsed.index()),
                    );
                    (!matches.is_empty()).then_some(MatchedRule {
                        pack,
                        rule,
                        matches,
                    })
                })
                .collect();
            (found, cross_file)
        }
    }
}

/// One issue with the place of its match in the source, which a caller that edits the text
/// needs, as the language server does.
#[derive(Debug)]
pub(crate) struct Found {
    issue: Issue,
    /// The bytes of the source that the rule matched.
    pub(crate) range: Range<usize>,
    /// What the rule's fix writes for this match. `None` when the issue has no fix.
    pub(crate) fix: Option<Fix>,
    /// Typed-hole fix plan declared by the rule, populated only in `ReportMode::Full`.
    pub(crate) fix_plan: Option<crate::rewrite::plan::FixPlanSpec>,
}

impl Found {
    pub(crate) fn id(&self) -> &RuleId {
        &self.issue.id
    }

    pub(crate) fn raw_issue(&self) -> &Issue {
        &self.issue
    }

    pub(crate) fn from_cached(issue: Issue, range: Range<usize>, fix: Option<Fix>) -> Self {
        Self {
            issue,
            range,
            fix,
            fix_plan: None,
        }
    }

    pub(crate) fn issue(&self) -> Issue {
        let fix = self.fix.as_ref().map(|fix| fix.level).or(self.issue.fix);
        Issue {
            fix,
            fix_plan: if fix.is_some() {
                None
            } else {
                self.issue.fix_plan
            },
            ..self.issue.clone()
        }
    }

    pub(crate) fn into_issue(self) -> Issue {
        let fix = self.fix.map(|fix| fix.level).or(self.issue.fix);
        Issue {
            fix,
            fix_plan: if fix.is_some() {
                None
            } else {
                self.issue.fix_plan
            },
            ..self.issue
        }
    }

    pub(crate) fn invalid_rule(file: PathBuf, text: &str, message: String) -> Self {
        Self {
            issue: Issue {
                id: RuleId::qualified(OWN_PACK, "invalid-rule"),
                category: crate::category::RuleCategory::Bundled,
                file,
                position: Some(Position { line: 1, column: 1 }),
                severity: Severity::Error,
                message,
                fix: None,
                fix_plan: None,
                help: None,
                related: Vec::new(),
            },
            range: 0..text.lines().next().map_or(0, str::len),
            fix: None,
            fix_plan: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Fix {
    pub(crate) level: Applicability,
    pub(crate) replacements: Vec<Replacement>,
    pub(crate) import_offset: usize,
    imports: BTreeMap<String, String>,
    validated_layer: Option<(usize, usize)>,
}

impl Fix {
    /// Builds a direct replacement fix with no added imports.
    pub(crate) fn simple(level: Applicability, replacements: Vec<Replacement>) -> Self {
        Self {
            level,
            replacements,
            import_offset: 0,
            imports: BTreeMap::new(),
            validated_layer: None,
        }
    }

    /// Every nonoverlapping edit that applies this fix to `src`, in source order.
    pub(crate) fn edits(&self, src: &str) -> Vec<Replacement> {
        let mut out = Vec::with_capacity(2);
        if !self.imports.is_empty() {
            let lines: Vec<&str> = self.imports.values().map(String::as_str).collect();
            out.push(import_replacement(src, self.import_offset, &lines));
        }
        out.extend_from_slice(&self.replacements);
        out.sort_by_key(|edit| (edit.range.start, edit.range.end));
        out
    }

    /// `src` with this fix and any imports it needs applied.
    pub(crate) fn apply(&self, src: &str) -> String {
        let edits = self.edits(src);
        let refs: Vec<&Replacement> = edits.iter().collect();
        splice(src, &refs)
    }
}

/// New text for a range of bytes of the source.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Replacement {
    pub(crate) range: Range<usize>,
    pub(crate) text: String,
}

#[derive(Debug)]
pub(crate) enum Fixed {
    Converged { source: String, count: usize },
    PassLimit { source: String, count: usize },
}

pub(crate) fn accepts_rewrite(path: &Path, before: &str, after: &str) -> bool {
    let language = language_of(path);
    let root = parse_as(before, language);
    Parsed::new(before, language, &root).accepts(after, None)
}

fn validated_batch(
    parsed: &Parsed<'_>,
    analysis: &mut Linted,
    allowed: Applicability,
    record: &mut impl FnMut(&RuleId),
) -> Option<(String, usize)> {
    fn select(analysis: &Linted, allowed: Applicability) -> (EditBatch<'_>, Vec<&RuleId>) {
        let mut batch = EditBatch::default();
        let mut ids = Vec::new();
        for (found, fix) in analysis.proposals(allowed) {
            if batch.fits(fix) {
                batch.push(fix);
                ids.push(found.id());
            }
        }
        (batch, ids)
    }
    let (batch, ids) = select(analysis, allowed);
    if batch.is_empty() {
        return None;
    }
    let next = batch.apply(parsed.src);
    if parsed.accepts(&next, Some(&batch.0)) {
        ids.into_iter().for_each(record);
        return Some((next, batch.len()));
    }
    parsed.validate(analysis.found.iter_mut().map(|found| &mut found.fix));
    let (batch, ids) = select(analysis, allowed);
    if batch.is_empty() {
        return None;
    }
    let next = batch.apply(parsed.src);
    if parsed.accepts(&next, Some(&batch.0)) {
        ids.into_iter().for_each(record);
        return Some((next, batch.len()));
    }
    let mut kept = Vec::new();
    let mut current = parsed.src.to_owned();
    for (fix, id) in batch.0.into_iter().zip(ids) {
        kept.push(fix);
        let next = apply_fixes(parsed.src, &kept);
        if parsed.accepts(&next, Some(&kept)) {
            record(id);
            current = next;
        } else {
            kept.pop();
        }
    }
    (!kept.is_empty()).then_some((current, kept.len()))
}

pub(crate) fn fix_source(
    file: File<'_>,
    source: String,
    catalog: &Catalog,
    allowed: Applicability,
) -> Fixed {
    ScanCache::new(catalog)
        .fix(file, source, allowed, None, |_| true, |_| {})
        .expect("all packs available")
        .0
}

impl ScanCache<'_> {
    pub(crate) fn fix(
        &self,
        file: File<'_>,
        mut source: String,
        allowed: Applicability,
        report: Option<&Settings>,
        mut loaded: impl FnMut(&str) -> bool,
        mut record: impl FnMut(&RuleId),
    ) -> Option<(Fixed, Linted)> {
        let language = language_of(file.path);
        let mut count = 0;
        let default_settings = Settings::default();
        let active_settings = report.unwrap_or(&default_settings);
        for _ in 0..MAX_FIX_PASSES {
            if !self.catalog.packs.iter().any(|pack| {
                pack.may_apply(&source, language)
                    || (language == SupportLang::Python
                        && self.catalog.is_explicit_workflow_pack(pack))
            }) {
                return Some((Fixed::Converged { source, count }, Linted::default()));
            }
            let root = parse_as(&source, language);
            let parsed = Parsed::new(&source, language, &root);
            if count > 0 && language == SupportLang::Python {
                let _ = parsed.python.set(true);
            }
            let mode = self.fix_mode(allowed, &source);
            let mut analysis =
                analyze_parsed(file, &parsed, self, active_settings, mode, ReportMode::Full);
            let Some((next, applied)) =
                validated_batch(&parsed, &mut analysis, allowed, &mut record)
            else {
                let linted = match report {
                    None => Linted::default(),
                    Some(_) if mode == Edits::Report => analysis.in_source_order(),
                    Some(requested) => analyze_parsed(
                        file,
                        &parsed,
                        self,
                        requested,
                        Edits::Report,
                        ReportMode::Full,
                    )
                    .in_source_order(),
                };
                return Some((Fixed::Converged { source, count }, linted));
            };
            if !loaded(&next) {
                return None;
            }
            count += applied;
            source = next;
        }
        let linted = report.map_or_else(Linted::default, |settings| {
            self.report(file, &source, settings)
        });
        Some((Fixed::PassLimit { source, count }, linted))
    }

    pub(crate) fn report(&self, file: File<'_>, src: &str, settings: &Settings) -> Linted {
        self.report_with_python_hint(file, src, settings, PythonHint::Unknown)
    }

    pub(crate) fn report_known_python(
        &self,
        file: File<'_>,
        src: &str,
        settings: &Settings,
    ) -> Linted {
        self.report_with_python_hint(file, src, settings, PythonHint::Valid)
    }

    fn report_with_python_hint(
        &self,
        file: File<'_>,
        src: &str,
        settings: &Settings,
        python_hint: PythonHint,
    ) -> Linted {
        let language = language_of(file.path);
        if !self.catalog.packs.iter().any(|pack| {
            pack.may_apply(src, language)
                || (language == SupportLang::Python && self.catalog.is_explicit_workflow_pack(pack))
        }) {
            return Linted::default();
        }
        let root = parse_as(src, language);
        let parsed = Parsed::new(src, language, &root);
        if python_hint == PythonHint::Valid && language == SupportLang::Python {
            let _ = parsed.python.set(true);
        }
        analyze_parsed(
            file,
            &parsed,
            self,
            settings,
            Edits::Report,
            ReportMode::Full,
        )
        .in_source_order()
    }

    /// Lints an already-parsed file, optionally skipping fixes, labels, and package-check calls.
    pub(crate) fn report_parsed(
        &self,
        file: File<'_>,
        src: &str,
        root: &Root,
        settings: &Settings,
        mode: ReportMode,
    ) -> Linted {
        let language = language_of(file.path);
        if !self.catalog.packs.iter().any(|pack| {
            pack.may_apply(src, language)
                || (language == SupportLang::Python && self.catalog.is_explicit_workflow_pack(pack))
        }) {
            return Linted::default();
        }
        analyze_parsed(
            file,
            &Parsed::new(src, language, root),
            self,
            settings,
            Edits::Report,
            mode,
        )
        .in_source_order()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PythonHint {
    Unknown,
    Valid,
}

/// How much diagnostic metadata a report scan computes per matched rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReportMode {
    /// Compute autofixes, libcst validation, labels, and package-check calls.
    Full,
    /// Compute only issue IDs, positions, severities, and messages for ledger surveys.
    FindingsOnly,
}

/// What one file's source holds for a run.
#[derive(Debug, Default)]
pub(crate) struct Linted {
    /// The issues, in the order of their positions.
    pub(crate) found: Vec<Found>,
    /// What the `onlyWhere` shapes of the package checks matched.
    pub(crate) calls: Calls,
    /// True when any matched rule inspected imported sibling files via `unlessImported`.
    pub(crate) cross_file: bool,
}

impl Linted {
    fn in_source_order(mut self) -> Self {
        self.found.sort_by_key(|found| found.issue.position);
        self
    }

    pub(crate) fn has_proposals(&self, allowed: Applicability) -> bool {
        self.found
            .iter()
            .any(|found| found.fix.as_ref().is_some_and(|fix| fix.level <= allowed))
    }

    pub(crate) fn proposals(&self, allowed: Applicability) -> Vec<(&Found, &Fix)> {
        let mut edits: Vec<_> = self
            .found
            .iter()
            .filter_map(|found| {
                let fix = found.fix.as_ref().filter(|fix| fix.level <= allowed)?;
                Some((found, fix))
            })
            .collect();
        edits.sort_by_key(|(_, fix)| {
            fix.replacements
                .first()
                .map_or(usize::MAX, |r| r.range.start)
        });
        edits
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum Edits {
    Report,
    Apply(Applicability),
}

impl Edits {
    fn includes(self, level: Applicability) -> bool {
        match self {
            Self::Report => true,
            Self::Apply(allowed) => level <= allowed,
        }
    }
}

fn optuna_integration_rule_applies(rule_name: &str, call: &Node<'_>) -> bool {
    match rule_name {
        "optuna-search-cv-missing-groups" => crate::modeling::optuna_search_cv_missing_groups(call),
        "optuna-search-cv-deprecated-distributions" => call
            .ancestors()
            .any(|node| resolved_call(&node).is_some_and(|name| is_optuna_search_cv(&name))),
        _ => resolved_call(call).is_some_and(|name| is_optuna_integration_symbol(&name)),
    }
}

fn resolve_rule_message(
    rule: &Rule,
    m: &NodeMatch<'_, StrDoc<SupportLang>>,
    root: &Root,
    file: File<'_>,
    settings: &Settings,
    file_sizes: &OnceCell<FileSizeSummary>,
    look_alikes: &OnceCell<HashMap<usize, String>>,
) -> Option<String> {
    let detector = crate::math_opt::opt_rule_detector(rule.id.package(), rule.id.name());
    if detector.is_some_and(|detect| detect(m).is_none()) {
        return None;
    }
    if rule.id.package() == "optuna_integration"
        && !optuna_integration_rule_applies(rule.id.name(), m)
    {
        return None;
    }
    if rule.id.name() == "early-stop-on-test" && matches!(rule.id.package(), "xgboost" | "lightgbm")
    {
        let (x, y) = crate::modeling::early_stop_test_pair(m, rule.id.package())?;
        return Some(format!(
            "{} Held-out pair: {x}, {y}.",
            rule.config.get_message(m)
        ));
    }
    if rule.id.package() == "python" {
        let ratchet = &settings.ratchet;
        match rule.id.name() {
            "source-derived-name" => return settings.references.banned_name(m),
            "repeated-block" => return crate::bloat::repeated_block_message(m),
            "module-too-large" => {
                let summary =
                    file_sizes.get_or_init(|| crate::bloat::summarize_file_sizes(&root.root()));
                return crate::bloat::module_size_message(summary, file, ratchet);
            }
            "function-too-large" => {
                let summary =
                    file_sizes.get_or_init(|| crate::bloat::summarize_file_sizes(&root.root()));
                return crate::bloat::function_size_message(m, summary, file, ratchet);
            }
            "look-alike-definition" => {
                let messages = look_alikes.get_or_init(|| {
                    crate::untangle::lookalikes::same_file_look_alike_messages(&root.root())
                });
                return messages.get(&(m.start_pos().line() + 1)).cloned();
            }
            _ => {}
        }
    }
    Some(rule.config.get_message(m))
}

fn citation_findings(
    node: &Node<'_>,
    source: &str,
    issue: &Issue,
    mut doc_fix: Option<Fix>,
) -> Vec<Found> {
    let start = node.start_pos();
    crate::reference_rules::citation_ranges(node)
        .into_iter()
        .map(|range| {
            let before = &source[node.range().start..range.start];
            let line = start.line() + 1 + before.bytes().filter(|b| *b == b'\n').count();
            let column = before.rsplit_once('\n').map_or_else(
                || start.column(node) + before.chars().count(),
                |(_, tail)| tail.chars().count(),
            ) + 1;
            Found {
                issue: Issue {
                    position: Some(Position { line, column }),
                    ..issue.clone()
                },
                range,
                fix: doc_fix.take(),
                fix_plan: None,
            }
        })
        .collect()
}

fn module_ratchet_fix(
    rule: &Rule,
    file: File<'_>,
    settings: &Settings,
    sizes: &OnceCell<FileSizeSummary>,
) -> Option<Applicability> {
    if rule.id.package() == "python" && rule.id.name() == "module-too-large" {
        settings
            .ratchet
            .module_edit(file, sizes.get()?)
            .map(|_| Applicability::Safe)
    } else {
        None
    }
}

fn workspace_fix_level(rule: &Rule) -> Option<Applicability> {
    if rule.workspace_fix {
        rule.fix
    } else if rule.id.package() == "python"
        && matches!(
            rule.id.name(),
            "import-alias"
                | "module-private-name"
                | "pass-through-function"
                | "symbol-alias"
                | "wildcard-import"
        )
    {
        Some(Applicability::Unsafe)
    } else {
        None
    }
}

fn ensure_optimize_fallback_plans(found: &mut [Found]) {
    for finding in found {
        if finding.id().package() == "optimize"
            && finding.fix.is_none()
            && finding.fix_plan.is_none()
        {
            let spec = optimize_refactor_brief(finding.id().name());
            finding.issue.fix_plan = Some(spec.kind_name());
            finding.fix_plan = Some(spec);
        }
    }
}

struct MatchCtx<'a> {
    file: File<'a>,
    catalog: &'a Catalog,
    settings: &'a Settings,
    file_sizes: &'a OnceCell<FileSizeSummary>,
    mode: ReportMode,
}

fn build_matched_issue(
    ctx: &MatchCtx<'_>,
    pack: &Pack,
    rule: &Rule,
    m: &NodeMatch<'_, StrDoc<SupportLang>>,
    message: String,
) -> Issue {
    let start = m.start_pos();
    let full = ctx.mode == ReportMode::Full;
    Issue {
        id: rule.id.clone(),
        category: pack.rule_category(),
        file: ctx.file.path.to_path_buf(),
        position: Some(Position {
            line: start.line() + 1,
            column: start.column(m) + 1,
        }),
        severity: rule.severity_under(ctx.catalog.style),
        message,
        fix: full
            .then(|| {
                module_ratchet_fix(rule, ctx.file, ctx.settings, ctx.file_sizes)
                    .or_else(|| workspace_fix_level(rule))
            })
            .flatten(),
        fix_plan: full
            .then(|| {
                rule.fix_plan
                    .as_ref()
                    .map(crate::rewrite::plan::FixPlanSpec::kind_name)
            })
            .flatten(),
        help: full
            .then(|| {
                pack.page(rule.id.name())
                    .or_else(|| rule.config.url.clone())
            })
            .flatten(),
        related: Vec::new(),
    }
}

pub(crate) fn analyze(file: File<'_>, src: &str, catalog: &Catalog, settings: &Settings) -> Linted {
    ScanCache::new(catalog).report(file, src, settings)
}

fn analyze_parsed(
    file: File<'_>,
    parsed: &Parsed<'_>,
    cache: &ScanCache<'_>,
    settings: &Settings,
    edits: Edits,
    mode: ReportMode,
) -> Linted {
    let catalog = cache.catalog;
    let root = parsed.root;
    let src = parsed.src;
    let language = parsed.language;
    let packs = parsed.applicable_packs(catalog).to_vec();
    let applicable: Vec<_> = packs.iter().map(|i| catalog.packs[*i].as_ref()).collect();
    let suppressions = src.contains("ast-grep-ignore");
    let plan = cache.plan(
        ScanKey {
            paths: cache.path_mask(file, settings),
            packs,
            language,
            edits,
            suppressions,
        },
        file,
        settings,
    );
    let calls = find_package_calls(file.path, root, &applicable, cache, edits, mode);

    let context = FixContext {
        parsed,
        import_offset: OnceCell::new(),
    };
    let file_sizes = OnceCell::new();
    let look_alikes = OnceCell::new();
    let mut found = Vec::new();
    let (matched, cross_file) = matched_rules(parsed, &plan, file);
    for MatchedRule {
        pack,
        rule,
        matches,
    } in matched
    {
        let level = (mode == ReportMode::Full)
            .then(|| rule.fix.filter(|level| edits.includes(*level)))
            .flatten();

        let unbound = if level.is_some() {
            let imps = parsed
                .imports
                .get_or_init(|| imports(parsed.index(), language));
            unbound_names(pack, imps.as_deref())
        } else {
            Vec::new()
        };
        for m in matches {
            let Some(message) =
                resolve_rule_message(rule, &m, root, file, settings, &file_sizes, &look_alikes)
            else {
                continue;
            };
            let fix = level.and_then(|level| context.build(rule, &m, pack, &unbound, level));
            let ctx = MatchCtx {
                file,
                catalog,
                settings,
                file_sizes: &file_sizes,
                mode,
            };
            let issue = build_matched_issue(&ctx, pack, rule, &m, message);
            push_matched_found(&mut found, rule, &m, src, issue, fix, mode);
        }
    }
    if mode == ReportMode::Full {
        append_rust_analyzer_findings(file, parsed, catalog, edits, &mut found);
        if matches!(edits, Edits::Report) {
            parsed.validate(found.iter_mut().map(|finding| &mut finding.fix));
            ensure_optimize_fallback_plans(&mut found);
        }
    }
    Linted {
        found,
        calls,
        cross_file,
    }
}

fn line_byte_range(src: &str, one_based_line: usize) -> Range<usize> {
    let target = one_based_line.saturating_sub(1);
    let mut offset = 0;
    for (idx, line) in src.split_inclusive('\n').enumerate() {
        if idx == target {
            let trimmed = line.trim_end_matches(['\r', '\n']);
            return offset..offset + trimmed.len();
        }
        offset += line.len();
    }
    src.len()..src.len()
}

fn active_pack_rules<'c>(
    catalog: &'c Catalog,
    package: &str,
) -> Option<(&'c Pack, HashMap<&'c str, &'c Rule>)> {
    let pack = catalog.packs.iter().find(|p| p.module == package)?;
    let rules: HashMap<&str, &Rule> = catalog
        .active_rules(pack)
        .map(|rule| (rule.id.name(), rule))
        .collect();
    (!rules.is_empty()).then_some((pack.as_ref(), rules))
}

fn existing_rules_by_line(found: &[Found]) -> HashMap<usize, Vec<(String, String)>> {
    let mut by_line: HashMap<usize, Vec<(String, String)>> = HashMap::new();
    for item in found {
        let issue = item.raw_issue();
        if let Some(pos) = issue.position {
            by_line
                .entry(pos.line)
                .or_default()
                .push((issue.id.package().to_owned(), issue.id.name().to_owned()));
        }
    }
    by_line
}

fn line_has_any_rule(
    by_line: &HashMap<usize, Vec<(String, String)>>,
    line: usize,
    pairs: &[(&str, &str)],
) -> bool {
    by_line.get(&line).is_some_and(|existing| {
        existing.iter().any(|(pkg, name)| {
            pairs
                .iter()
                .any(|&(p, n)| pkg.as_str() == p && name.as_str() == n)
        })
    })
}

struct RustAnalyzerSink<'a> {
    file: File<'a>,
    src: &'a str,
    catalog: &'a Catalog,
    suppressions: Option<FileSuppressions>,
    consumed_lines: HashSet<usize>,
    found: &'a mut Vec<Found>,
}

struct AnalyzerLocation<'a> {
    lines: &'a [usize],
    primary_span: Option<std::ops::Range<usize>>,
}

impl RustAnalyzerSink<'_> {
    fn push_with_fix(
        &mut self,
        pack: &Pack,
        rule: &Rule,
        location: AnalyzerLocation<'_>,
        message: String,
        fix: Option<Fix>,
        fix_plan: Option<crate::rewrite::plan::FixPlanSpec>,
    ) {
        let lines = location.lines;
        let primary_line = lines.first().copied().unwrap_or(1);
        if let Some(sup) = self.suppressions.as_ref()
            && let Some(dir_line) = sup.matching_directive_line(primary_line, &rule.id)
        {
            self.consumed_lines.insert(dir_line);
            return;
        }
        let mut seen_related = HashSet::from([primary_line]);
        let related: Vec<RelatedLocation> = lines
            .iter()
            .skip(1)
            .copied()
            .filter(|line| seen_related.insert(*line))
            .map(|line| RelatedLocation {
                file: self.file.path.to_path_buf(),
                position: Some(Position { line, column: 1 }),
                message: "Also computed here".to_owned(),
            })
            .collect();
        let range = location
            .primary_span
            .unwrap_or_else(|| line_byte_range(self.src, primary_line));
        let fix_plan_name = fix_plan
            .as_ref()
            .map(crate::rewrite::plan::FixPlanSpec::kind_name);
        self.found.push(Found {
            issue: Issue {
                id: rule.id.clone(),
                category: pack.rule_category(),
                file: self.file.path.to_path_buf(),
                position: Some(Position {
                    line: primary_line,
                    column: 1,
                }),
                severity: rule.severity_under(self.catalog.style),
                message,
                fix: None,
                fix_plan: fix_plan_name,
                help: pack
                    .page(rule.id.name())
                    .or_else(|| rule.config.url.clone()),
                related,
            },
            range,
            fix,
            fix_plan,
        });
    }
}

pub(crate) fn optimize_refactor_brief(rule: &str) -> crate::rewrite::plan::FixPlanSpec {
    let contract = match rule {
        "repeated-call" => {
            "Hoist the repeated pure call into one local variable at the lowest safe enclosing scope and reuse it without changing control-flow or exception semantics."
        }
        "repeated-mask" => {
            "Bind the repeated boolean mask or masked slice once at the lowest safe enclosing scope and reuse the local variable."
        }
        "loop-invariant-call" => {
            "Hoist the loop-invariant call outside the loop or comprehension while preserving any conditional guard or exception handling."
        }
        "materialized-for-one" => {
            "Replace the full sort, diff, or cumulative materialization with a single-pass selection (min, max, argmin, argmax, nsmallest, nlargest, or direct element arithmetic)."
        }
        "linear-scan-in-loop" => {
            "Pre-index the looped membership list or repeated frame filter into a set or grouped mapping before the loop."
        }
        _ => "Refactor the flagged optimization finding while preserving observable behavior.",
    };
    crate::rewrite::plan::FixPlanSpec::RefactorBrief {
        contract: contract.to_owned(),
        verify: Some("xpd check <file> --rule optimize".to_owned()),
    }
}

fn append_rust_analyzer_findings(
    file: File<'_>,
    parsed: &Parsed<'_>,
    catalog: &Catalog,
    edits: Edits,
    found: &mut Vec<Found>,
) {
    let src = parsed.src;
    if crate::untangle::zones::is_generated_content(file.path, src)
        || crate::untangle::zones::is_minified_js(file.path, src)
    {
        return;
    }
    let language = parsed.language;
    let existing_by_line = existing_rules_by_line(found);
    let suppressions = src
        .contains("ast-grep-ignore")
        .then(|| FileSuppressions::parse(src, language));
    let optimize_pass = if matches!(edits, Edits::Apply(_))
        && found
            .iter()
            .any(|item| item.fix.as_ref().is_some_and(|f| edits.includes(f.level)))
    {
        OptimizePass::Defer
    } else {
        OptimizePass::Run
    };
    let mut sink = RustAnalyzerSink {
        file,
        src,
        catalog,
        suppressions,
        consumed_lines: HashSet::new(),
        found,
    };

    push_optimize_and_harden(
        &mut sink,
        file,
        parsed,
        catalog,
        edits,
        optimize_pass,
        &existing_by_line,
    );
    if matches!(edits, Edits::Report)
        && language != SupportLang::Python
        && let Some((pack, rules)) = active_pack_rules(catalog, "python")
    {
        for (rule_name, line, message) in
            crate::discover::check_non_python_file(file.path, language, parsed.root)
        {
            if let Some(&rule) = rules.get(rule_name) {
                sink.push_with_fix(
                    pack,
                    rule,
                    AnalyzerLocation {
                        lines: &[line],
                        primary_span: None,
                    },
                    message,
                    None,
                    None,
                );
            }
        }
    }
    let consumed = sink.consumed_lines;
    if !consumed.is_empty() {
        found.retain(|item| {
            let issue = item.raw_issue();
            !(issue.id.package() == "xpd"
                && issue.id.name() == "unused-suppression"
                && issue
                    .position
                    .is_some_and(|pos| consumed.contains(&pos.line)))
        });
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OptimizePass {
    Run,
    Defer,
}

fn push_optimize_and_harden(
    sink: &mut RustAnalyzerSink<'_>,
    file: File<'_>,
    parsed: &Parsed<'_>,
    catalog: &Catalog,
    edits: Edits,
    optimize_pass: OptimizePass,
    existing_by_line: &HashMap<usize, Vec<(String, String)>>,
) {
    let language = parsed.language;
    let src = parsed.src;
    if optimize_pass == OptimizePass::Run
        && let Some((pack, rules)) = active_pack_rules(catalog, "optimize")
    {
        for finding in crate::optimize::check_file(file.path, language, parsed.root) {
            let primary_line = finding.lines.first().copied().unwrap_or(1);
            if finding.rule == "materialized-for-one"
                && line_has_any_rule(
                    existing_by_line,
                    primary_line,
                    &[
                        ("pandas", "sort-then-head"),
                        ("numpy", "sort-then-select"),
                        ("numpy", "reduce-last"),
                    ],
                )
            {
                continue;
            }
            if let Some(&rule) = rules.get(finding.rule) {
                let fix = crate::rewrite::native_fixes::optimize_fix(
                    finding.rule,
                    language,
                    parsed.root,
                    src,
                    &finding.lines,
                    &finding.spans,
                )
                .filter(|f| edits.includes(f.level));
                let fix_plan = fix.is_none().then(|| optimize_refactor_brief(finding.rule));
                sink.push_with_fix(
                    pack,
                    rule,
                    AnalyzerLocation {
                        lines: &finding.lines,
                        primary_span: finding.spans.first().cloned(),
                    },
                    finding.message,
                    fix,
                    fix_plan,
                );
            }
        }
    }
    if let Some((pack, rules)) = active_pack_rules(catalog, "harden") {
        for (rule_name, line, message) in
            crate::harden::check_file(file.path, language, parsed.root)
        {
            if rule_name == "flaky-test-heuristic"
                && line_has_any_rule(
                    existing_by_line,
                    line,
                    &[
                        ("python", "test-rerun"),
                        ("python", "test-sleep"),
                        ("python", "test-suppressed-health-check"),
                        ("python", "mock-import"),
                    ],
                )
            {
                continue;
            }
            if let Some(&rule) = rules.get(rule_name) {
                let fix = crate::rewrite::native_fixes::harden_fix(
                    rule_name,
                    language,
                    parsed.root,
                    src,
                    line,
                )
                .filter(|f| edits.includes(f.level));
                sink.push_with_fix(
                    pack,
                    rule,
                    AnalyzerLocation {
                        lines: &[line],
                        primary_span: None,
                    },
                    message,
                    fix,
                    None,
                );
            }
        }
    }
}

fn find_package_calls(
    path: &Path,
    root: &Root,
    applicable: &[&Pack],
    cache: &ScanCache<'_>,
    edits: Edits,
    mode: ReportMode,
) -> Calls {
    match (edits, mode, cache.package_checks) {
        (Edits::Report, ReportMode::Full, PackageCheckScope::All) => {
            Calls::find(path, root, applicable, cache.catalog, None)
        }
        (Edits::Report, ReportMode::Full, PackageCheckScope::Installed(installed)) => {
            Calls::find(path, root, applicable, cache.catalog, Some(installed))
        }
        _ => Calls::default(),
    }
}

fn push_matched_found(
    found: &mut Vec<Found>,
    rule: &Rule,
    m: &NodeMatch<'_, StrDoc<SupportLang>>,
    src: &str,
    issue: Issue,
    fix: Option<Fix>,
    mode: ReportMode,
) {
    if rule.id.package() == "python" && rule.id.name() == "citation-outside-references" {
        found.extend(citation_findings(m, src, &issue, fix));
        return;
    }
    found.push(Found {
        issue,
        range: m.range(),
        fix,
        fix_plan: (mode == ReportMode::Full)
            .then(|| rule.fix_plan.clone())
            .flatten(),
    });
}

/// Every import in the file that binds a name a fix can write anywhere in the file. An import
/// inside a function or a class binds the name only there, so it does not count. `None` for a
/// file that is not Python, where no name of a pack needs an import.
fn imports(index: &FileIndex<'_>, language: SupportLang) -> Option<Vec<Import>> {
    if language != SupportLang::Python {
        return None;
    }
    let mut imports = Vec::new();
    for node in &index.import_nodes {
        let local = |node: &Node<'_>| {
            node.ancestors()
                .any(|outer| matches!(&*outer.kind(), "function_definition" | "class_definition"))
        };
        match &*node.kind() {
            "import_statement" | "aliased_import" | "import_from_statement" if local(node) => {}
            "import_statement" => {
                for child in node.field_children("name") {
                    if child.kind() == "dotted_name" {
                        let module = child.text().into_owned();
                        if !module.contains('.') {
                            imports.push(Import {
                                name: module.clone(),
                                module,
                                binding: Binding::Alias,
                            });
                        }
                    }
                }
            }
            "aliased_import" => {
                let (Some(module), Some(alias)) = (node.field("name"), node.field("alias")) else {
                    continue;
                };
                if node
                    .parent()
                    .is_some_and(|p| p.kind() == "import_statement")
                {
                    imports.push(Import {
                        module: module.text().into_owned(),
                        name: alias.text().into_owned(),
                        binding: Binding::Alias,
                    });
                }
            }
            "import_from_statement" => {
                let Some(module) = node.field("module_name") else {
                    continue;
                };
                let members = node
                    .field_children("name")
                    .filter(|name| name.kind() == "dotted_name");
                for member in members {
                    imports.push(Import {
                        module: module.text().into_owned(),
                        name: member.text().into_owned(),
                        binding: Binding::Member,
                    });
                }
            }
            _ => {}
        }
    }
    Some(imports)
}

/// Byte offset in a Python module where new module-level imports belong: immediately after the
/// leading import block, or after any leading shebang, encoding comment, module docstring, and
/// `from __future__` imports.
fn import_insertion_offset(root: &Root, src: &str) -> Option<usize> {
    let clean_line_end = |byte: usize| -> Option<usize> {
        let next_nl = src[byte..].find('\n').map_or(src.len(), |d| byte + d);
        let rest = src[byte..next_nl].trim_start();
        if rest.is_empty() || rest.starts_with('#') {
            Some(if next_nl < src.len() {
                next_nl + 1
            } else {
                src.len()
            })
        } else {
            None
        }
    };
    let mut after_preamble = if src.starts_with('\u{feff}') { 3 } else { 0 };
    let mut after_imports: Option<usize> = None;
    let mut saw_non_comment = false;
    for child in root.root().children() {
        let kind = child.kind();
        match &*kind {
            "comment" => {
                if !saw_non_comment && after_imports.is_none() {
                    let text = child.text();
                    if (text.starts_with("#!") || text.contains("coding"))
                        && let Some(end) = clean_line_end(child.range().end)
                    {
                        after_preamble = end;
                    }
                }
            }
            "expression_statement" if !saw_non_comment && docstring(&child) => {
                saw_non_comment = true;
                after_preamble = clean_line_end(child.range().end)?;
            }
            "future_import_statement" => {
                saw_non_comment = true;
                after_preamble = clean_line_end(child.range().end)?;
            }
            "import_statement" | "import_from_statement" => {
                saw_non_comment = true;
                let Some(end) = clean_line_end(child.range().end) else {
                    break;
                };
                after_imports = Some(end);
            }
            _ => break,
        }
    }
    Some(after_imports.unwrap_or(after_preamble))
}

fn docstring(statement: &Node<'_>) -> bool {
    let Some(mut value) = statement.named_children().next() else {
        return false;
    };
    while value.kind() == "parenthesized_expression" {
        let Some(inside) = value.named_children().find(|node| node.kind() != "comment") else {
            return false;
        };
        value = inside;
    }
    matches!(&*value.kind(), "string" | "concatenated_string")
}

fn import_replacement(src: &str, offset: usize, lines: &[&str]) -> Replacement {
    let mut text = String::new();
    let newline = if src
        .split_once('\n')
        .is_some_and(|(first, _)| first.ends_with('\r'))
    {
        "\r\n"
    } else {
        "\n"
    };
    if !src[..offset].trim_start_matches('\u{feff}').is_empty() && !src[..offset].ends_with('\n') {
        text.push_str(newline);
    }
    for line in lines {
        text.push_str(line);
        text.push_str(newline);
    }
    Replacement {
        range: offset..offset,
        text,
    }
}

/// The names of the pack that the file does not bind to their module.
fn unbound_names<'p>(pack: &'p Pack, imports: Option<&[Import]>) -> Vec<Unbound<'p>> {
    let Some(imports) = imports else {
        return Vec::new();
    };
    let names = |names: &'p BTreeMap<String, String>, binding: fn() -> Binding| {
        names
            .iter()
            .filter(move |(name, module)| {
                !imports.iter().any(|import| {
                    import.binding == binding()
                        && import.module == **module
                        && import.name == **name
                })
            })
            .map(move |(name, module)| Unbound {
                name,
                module,
                binding: binding(),
            })
    };
    names(&pack.aliases, || Binding::Alias)
        .chain(names(&pack.members, || Binding::Member))
        .collect()
}

/// How often Python code imports from a module a name that the same block has imported from it
/// already, in the same statement or in an earlier one.
fn repeated_imports(root: &Root) -> usize {
    let mut seen = HashSet::new();
    let mut repeats = 0;
    for import in root.root().dfs() {
        if import.kind() != "import_from_statement" {
            continue;
        }
        let block = import.parent().map(|parent| parent.range().start);
        let module = import
            .field("module_name")
            .map(|module| module.text().into_owned());
        for name in import.field_children("name") {
            if !seen.insert((block, module.clone(), name.text().into_owned())) {
                repeats += 1;
            }
        }
    }
    repeats
}

/// The source of one file as a fix sees it.
struct Parsed<'s> {
    root: &'s Root,
    packs: OnceCell<Vec<usize>>,
    imported: OnceCell<Vec<String>>,
    index: OnceCell<FileIndex<'s>>,
    tokens: OnceCell<HashSet<&'s str>>,
    imports: OnceCell<Option<Vec<Import>>>,
    src: &'s str,
    language: SupportLang,
    /// The number of syntax errors that tree-sitter finds in `src`.
    errors: usize,
    /// Whether libcst parses `src` as Python, found out for the first fix that asks.
    python: OnceCell<bool>,
    /// How often `src` imports a name that it has imported already ([`repeated_imports`]).
    repeats: OnceCell<usize>,
}

impl<'s> Parsed<'s> {
    fn new(src: &'s str, language: SupportLang, root: &'s Root) -> Self {
        Self {
            root,
            packs: OnceCell::new(),
            imported: OnceCell::new(),
            index: OnceCell::new(),
            tokens: OnceCell::new(),
            imports: OnceCell::new(),
            src,
            language,
            errors: syntax_errors(root),
            python: OnceCell::new(),
            repeats: OnceCell::new(),
        }
    }

    fn imported_modules(&self) -> &[String] {
        self.imported.get_or_init(|| {
            if self.language != SupportLang::Python || !self.src.contains("import") {
                return Vec::new();
            }
            let mut modules = Vec::new();
            for node in self.root.root().dfs() {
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
        })
    }

    fn applicable_packs(&self, catalog: &Catalog) -> &[usize] {
        self.packs.get_or_init(|| {
            let imported = self.imported_modules();
            catalog
                .packs
                .iter()
                .enumerate()
                .filter_map(|(i, pack)| {
                    (pack.applies(self.root, self.src, self.language, imported)
                        || (self.language == SupportLang::Python
                            && catalog.is_explicit_workflow_pack(pack)))
                    .then_some(i)
                })
                .collect()
        })
    }

    fn index(&self) -> &FileIndex<'s> {
        self.index.get_or_init(|| FileIndex::new(self.root))
    }

    fn ident_tokens(&self) -> &HashSet<&'s str> {
        self.tokens.get_or_init(|| {
            let mut out = HashSet::new();
            collect_ident_tokens(self.src, &mut out);
            out
        })
    }

    /// Whether `after`, the file with some fixes applied, is still valid code. Python is parsed
    /// with libcst, which reads the grammar of Python itself, so a file that libcst cannot
    /// parse before the fixes gets no fix. The magic lines of a file that runs cell by cell are
    /// hidden from libcst first ([`hide_magics`]). tree-sitter recovers from errors that Python does
    /// not accept, so it is the check only for the other languages, which libcst does not read.
    /// A fix that renames an imported name to one the file imports already would import it
    /// twice, so Python code may not repeat more imports than it did.
    fn accepts(&self, after: &str, fixes: Option<&[&Fix]>) -> bool {
        if self.language == SupportLang::Python {
            *self.python.get_or_init(|| parses_python_cells(self.src))
                && parses_python_cells(after)
                && (fixes.is_some_and(|group| !self.touches_imports(group))
                    || repeated_imports(&crate::syntax::parse(after))
                        <= *self.repeats.get_or_init(|| repeated_imports(self.root)))
        } else {
            syntax_errors(&parse_as(after, self.language)) <= self.errors
        }
    }

    fn touches_imports(&self, fixes: &[&Fix]) -> bool {
        fixes.iter().any(|fix| {
            !fix.imports.is_empty()
                || fix.replacements.iter().any(|edit| {
                    edit.text.contains("import")
                        || self.src[edit.range.clone()].contains("import")
                        || self.index().import_nodes.iter().any(|node| {
                            let statement = node.range();
                            statement.start <= edit.range.end && edit.range.start <= statement.end
                        })
                })
        })
    }

    /// Validate nonoverlapping edits together, bisecting each group that does not parse.
    fn validate<'f>(&self, fixes: impl Iterator<Item = &'f mut Option<Fix>>) {
        let mut ordered: Vec<_> = fixes.filter(|slot| slot.is_some()).collect();
        ordered.sort_by_key(|slot| {
            let r = &fix_in(slot.as_ref()).replacements[0].range;
            (r.start, r.end)
        });
        let mut layers: Vec<Vec<&mut Option<Fix>>> = Vec::new();
        for slot in ordered {
            let fix = fix_in(slot.as_ref());
            let fits = |layer: &&mut Vec<&mut Option<Fix>>| {
                fits_after(layer.iter().map(|prev| fix_in(prev.as_ref())), fix)
            };
            match layers.iter_mut().find(fits) {
                Some(layer) => layer.push(slot),
                None => layers.push(vec![slot]),
            }
        }
        for (layer_id, mut layer) in layers.into_iter().enumerate() {
            self.validate_group(&mut layer, Some(layer_id));
        }
    }

    fn validate_group(&self, group: &mut [&mut Option<Fix>], whole_layer: Option<usize>) {
        let applied: Vec<_> = group.iter().map(|slot| fix_in(slot.as_ref())).collect();
        if self.accepts(&apply_fixes(self.src, &applied), Some(&applied)) {
            if let Some(layer_id) = whole_layer {
                let len = group.len();
                for slot in group.iter_mut() {
                    if let Some(fix) = slot.as_mut() {
                        fix.validated_layer = Some((layer_id, len));
                    }
                }
            }
            return;
        }
        if let [slot] = group {
            **slot = None;
        } else {
            let (first, second) = group.split_at_mut(group.len() / 2);
            self.validate_group(first, None);
            self.validate_group(second, None);
        }
    }
}

fn fix_in(slot: Option<&Fix>) -> &Fix {
    slot.expect("validation groups contain edits")
}

fn nonoverlapping(prev: &Fix, next: &Fix) -> bool {
    let hits_import = |edit: &Replacement, fix: &Fix| {
        !fix.imports.is_empty()
            && edit.range.start < fix.import_offset
            && fix.import_offset < edit.range.end
    };
    prev.replacements.iter().all(|a| {
        !hits_import(a, next)
            && next.replacements.iter().all(|b| {
                !(a.range.start < b.range.end && b.range.start < a.range.end
                    || a.range.is_empty() && a.range == b.range)
            })
    }) && next.replacements.iter().all(|b| !hits_import(b, prev))
        && prev
            .imports
            .iter()
            .all(|(name, line)| next.imports.get(name).is_none_or(|other| other == line))
}

fn fits_after<'a>(mut previous: impl Iterator<Item = &'a Fix>, next: &Fix) -> bool {
    previous.all(|fix| nonoverlapping(fix, next))
}

#[derive(Default)]
pub(crate) struct EditBatch<'s>(Vec<&'s Fix>);

impl<'s> EditBatch<'s> {
    pub(crate) fn fits(&self, fix: &Fix) -> bool {
        fits_after(self.0.iter().copied(), fix)
    }

    pub(crate) fn push(&mut self, fix: &'s Fix) {
        self.0.push(fix);
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }

    pub(crate) fn is_prevalidated(&self) -> bool {
        if self.0.len() <= 1 {
            return true;
        }
        let Some((layer_id, layer_len)) = self.0[0].validated_layer else {
            return false;
        };
        layer_len == self.0.len()
            && self
                .0
                .iter()
                .all(|fix| fix.validated_layer == Some((layer_id, layer_len)))
    }

    pub(crate) fn apply(&self, source: &str) -> String {
        apply_fixes(source, &self.0)
    }
}

/// `src` with `fixes` and their deduplicated module-level imports applied.
fn apply_fixes(src: &str, fixes: &[&Fix]) -> String {
    let mut by_offset: BTreeMap<usize, BTreeSet<&str>> = BTreeMap::new();
    for fix in fixes {
        if !fix.imports.is_empty() {
            let entry = by_offset.entry(fix.import_offset).or_default();
            entry.extend(fix.imports.values().map(String::as_str));
        }
    }
    let import_edits: Vec<Replacement> = by_offset
        .into_iter()
        .map(|(offset, lines)| {
            let ordered: Vec<&str> = lines.into_iter().collect();
            import_replacement(src, offset, &ordered)
        })
        .collect();
    let mut all: Vec<&Replacement> = Vec::with_capacity(fixes.len() + import_edits.len());
    for edit in &import_edits {
        all.push(edit);
    }
    for fix in fixes {
        all.extend(&fix.replacements);
    }
    all.sort_by_key(|edit| (edit.range.start, edit.range.end));
    splice(src, &all)
}

/// `src` with `fixes` applied, which do not overlap and are in the order of their positions.
fn splice(src: &str, fixes: &[&Replacement]) -> String {
    let mut out = String::with_capacity(src.len());
    let mut copied = 0;
    for fix in fixes {
        if fix.range.start < copied || fix.range.end > src.len() || fix.range.start > fix.range.end
        {
            continue;
        }
        out.push_str(&src[copied..fix.range.start]);
        out.push_str(&fix.text);
        copied = fix.range.end;
    }
    out.push_str(&src[copied..]);
    out
}

struct FixContext<'p, 's> {
    parsed: &'p Parsed<'s>,
    import_offset: OnceCell<Option<usize>>,
}

impl FixContext<'_, '_> {
    fn build(
        &self,
        rule: &Rule,
        matched: &NodeMatch<'_, StrDoc<SupportLang>>,
        pack: &Pack,
        unbound: &[Unbound<'_>],
        level: Applicability,
    ) -> Option<Fix> {
        let mut replacements = if let Some(spec) = rule.structural_fix {
            crate::rewrite::build_fix(spec, matched, self.parsed.src, self.parsed.index())?
        } else if let Some(spec) = &rule.rewrite {
            crate::rewrite::algebra::build_rewrite(
                spec,
                matched,
                self.parsed.src,
                self.parsed.index(),
            )?
        } else {
            let edit = matched.make_edit(&rule.config.matcher, rule.config.fixer.first()?);
            let range = edit.position..edit.position + edit.deleted_length;
            let text = String::from_utf8(edit.inserted_text).ok()?;
            if self.parsed.src[range.clone()] == text {
                return None;
            }
            if let Some(dedup) = dedup_import_item_fix(matched, &text, self.parsed.src) {
                dedup
            } else {
                vec![Replacement { range, text }]
            }
        };
        replacements.sort_by_key(|r| (r.range.start, r.range.end));
        let before = replacements.first()?.range.start;
        if replacements
            .windows(2)
            .any(|w| w[0].range.end > w[1].range.start)
        {
            return None;
        }
        let written = |name: &Unbound<'_>| {
            replacements
                .iter()
                .any(|r| name.written_in(r.text.as_bytes()))
        };
        let in_import_module = is_import_module_node(matched);
        if !in_import_module
            && unbound.iter().any(|name| {
                !rule
                    .fix_imports
                    .iter()
                    .any(|requested| name.name == requested)
                    && written(name)
            })
        {
            return None;
        }
        let mut imports = BTreeMap::new();
        let mut import_offset = 0;
        for requested in &rule.fix_imports {
            let (binding, module) = if let Some(module) = pack.members.get(requested) {
                (Binding::Member, module)
            } else {
                (Binding::Alias, pack.aliases.get(requested)?)
            };
            let name = Unbound {
                name: requested,
                module,
                binding,
            };
            if !written(&name) {
                continue;
            }
            let root = matched.root();
            if requires_import(self.parsed.index(), &name, before)? {
                import_offset = (*self
                    .import_offset
                    .get_or_init(|| import_insertion_offset(root, self.parsed.src)))?;
                if import_offset > before {
                    return None;
                }
                imports.insert(requested.clone(), name.import_statement());
            }
        }
        Some(Fix {
            level,
            replacements,
            import_offset,
            imports,
            validated_layer: None,
        })
    }
}

fn dedup_import_item_fix(
    matched: &Node<'_>,
    replacement: &str,
    src: &str,
) -> Option<Vec<Replacement>> {
    if !replacement
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return None;
    }
    let dotted = if matched.kind() == "dotted_name" {
        matched.clone()
    } else if matched.kind() == "identifier" {
        matched.parent().filter(|p| p.kind() == "dotted_name")?
    } else {
        return None;
    };
    let stmt = dotted
        .parent()
        .filter(|p| p.kind() == "import_from_statement")?;
    if stmt
        .field("module_name")
        .is_some_and(|m| m.range() == dotted.range())
    {
        return None;
    }
    let module_name = stmt.field("module_name")?.text().into_owned();
    let mut already_imported = stmt
        .field_children("name")
        .any(|n| n.range() != dotted.range() && n.text() == replacement);
    if !already_imported && let Some(parent) = stmt.parent() {
        already_imported = parent.named_children().any(|sibling| {
            sibling.kind() == "import_from_statement"
                && sibling.range() != stmt.range()
                && sibling
                    .field("module_name")
                    .is_some_and(|m| m.text() == module_name)
                && sibling
                    .field_children("name")
                    .any(|n| n.text() == replacement)
        });
    }
    if !already_imported {
        return None;
    }
    let kept: Vec<String> = stmt
        .field_children("name")
        .filter(|n| n.range() != dotted.range())
        .map(|n| n.text().into_owned())
        .collect();
    let range = stmt.range();
    let line_start = src[..range.start].rfind('\n').map_or(0, |pos| pos + 1);
    if kept.is_empty() {
        let mut end = range.end;
        if let Some(rest) = src.get(end..) {
            if let Some(nl) = rest.find('\n') {
                let tail = &rest[..nl];
                if tail.trim().is_empty() || tail.trim_start().starts_with('#') {
                    end += nl + 1;
                }
            } else if rest.trim().is_empty() || rest.trim_start().starts_with('#') {
                end = src.len();
            }
        }
        return Some(vec![Replacement {
            range: line_start..end,
            text: String::new(),
        }]);
    }
    Some(vec![Replacement {
        range,
        text: format!("from {module_name} import {}", kept.join(", ")),
    }])
}

fn is_import_module_node(node: &Node<'_>) -> bool {
    if matches!(
        node.kind().as_ref(),
        "import_statement" | "import_from_statement"
    ) {
        return true;
    }
    let Some(parent) = node.parent() else {
        return false;
    };
    if parent.kind() == "import_from_statement"
        && parent
            .field("module_name")
            .is_some_and(|m| m.range() == node.range())
    {
        return true;
    }
    if parent.kind() == "import_statement"
        || (parent.kind() == "aliased_import"
            && parent.parent().is_some_and(|gp| {
                matches!(
                    gp.kind().as_ref(),
                    "import_statement" | "import_from_statement"
                )
            }))
    {
        return true;
    }
    false
}

fn is_non_variable_occurrence(node: &Node<'_>) -> bool {
    if let Some(parent) = node.parent() {
        let kind = parent.kind();
        if kind == "attribute"
            && parent
                .field("attribute")
                .is_some_and(|attr| attr.range() == node.range())
        {
            return true;
        }
        if kind == "keyword_argument"
            && parent
                .field("name")
                .is_some_and(|kw| kw.range() == node.range())
        {
            return true;
        }
    }
    node.ancestors().any(|anc| {
        anc.kind() == "import_from_statement"
            && anc
                .field("module_name")
                .is_some_and(|m| m.range().contains(&node.range().start))
    })
}

/// Reuse a direct module import that precedes the fix and is the only binding of the name.
/// Otherwise insert an import only when the name is unused throughout the file.
fn requires_import(index: &FileIndex<'_>, name: &Unbound<'_>, before: usize) -> Option<bool> {
    let expected = match name.binding {
        Binding::Alias => name.module.to_owned(),
        Binding::Member => format!("{}.{}", name.module, name.name),
    };
    let mut imported = false;
    let mut seen_same_import = false;
    let mut seen = false;
    for node in index.occurrences(name.name) {
        if is_non_variable_occurrence(node) {
            continue;
        }
        seen = true;
        if !crate::names::is_bound(node) && !crate::names::is_parameter_name(node) {
            continue;
        }
        let import = node.ancestors().find(|parent| {
            matches!(
                &*parent.kind(),
                "import_statement" | "import_from_statement"
            )
        });
        if import.is_none() || crate::names::import_binding(node).as_deref() != Some(&expected) {
            return None;
        }
        if import.is_some_and(|stmt| {
            stmt.range().end <= before && stmt.parent().is_some_and(|p| p.kind() == "module")
        }) {
            imported = true;
        } else {
            seen_same_import = true;
        }
    }
    if imported {
        Some(false)
    } else if (!seen || seen_same_import) && !index.wildcard {
        Some(true)
    } else {
        None
    }
}

impl Unbound<'_> {
    /// Whether `text` uses the name: an alias as the start of a dotted name, such as `pd.col`,
    /// and a member as a whole name that is not an attribute or keyword label, such as
    /// `assert_allclose(`.
    fn written_in(&self, text: &[u8]) -> bool {
        let part_of_name = |byte: &u8| byte.is_ascii_alphanumeric() || *byte == b'_';
        let name = self.name.as_bytes();
        text.windows(name.len()).enumerate().any(|(i, window)| {
            let before = i.checked_sub(1).map(|i| &text[i]);
            let after_idx = i + name.len();
            let after = text.get(after_idx);
            window == name
                && !before.is_some_and(|byte| part_of_name(byte) || *byte == b'.')
                && match self.binding {
                    Binding::Alias => after == Some(&b'.'),
                    Binding::Member => {
                        if after.is_some_and(part_of_name) {
                            return false;
                        }
                        let rest = &text[after_idx..];
                        let trimmed = rest
                            .iter()
                            .position(|b| !b.is_ascii_whitespace())
                            .map_or(&[][..], |p| &rest[p..]);
                        !trimmed.starts_with(b"=") || trimmed.starts_with(b"==")
                    }
                }
        })
    }
}
