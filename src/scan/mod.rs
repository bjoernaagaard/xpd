//! Walks paths, fixes and lints each file with the rule packs that apply to it.

pub(crate) use crate::text_edit::{EditBatch, Fix, Replacement};
use crate::text_edit::{apply_fixes, fits_after};

use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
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

use crate::catalog::Catalog;
use crate::fix_safety::Applicability;
use crate::names::FileIndex;
use crate::pack::Pack;
use crate::pack_names::OWN_PACK;
use crate::package_check::Calls;
use crate::python_ast::{is_optuna_integration_symbol, is_optuna_search_cv, resolved_call};
use crate::report::{Issue, Position, RelatedLocation};
use crate::rule::Rule;
use crate::rule_id::RuleId;
use crate::settings::Settings;
use crate::severity::Severity;
use crate::source::{File, files_under, is_python, language_of, read_source};
use crate::suppression::FileSuppressions;
use crate::syntax::{Node, Root, parse_as, parses_python_cells, repeated_imports, syntax_errors};
use crate::venv::Distributions;

mod auto_import;
use auto_import::{FixContext, Import, imports, unbound_names};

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
    Ok(collect_scanned(per_file))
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
    safe_numeric: bool,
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
                        (!reference_rule(rule) || settings.references.enabled(rule.id.name(), file))
                            && (!rule.safe_numeric || settings.safe_numeric)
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

fn retain_rule_matches<'p, 'r>(
    parsed: &Parsed<'r>,
    pack: &'p Pack,
    rule: &'p Rule,
    raw: Vec<NodeMatch<'r, StrDoc<SupportLang>>>,
    disk: Option<&Path>,
) -> Option<MatchedRule<'p, 'r>> {
    let mut matches = rule.retain_matches(
        parsed.root,
        raw,
        disk,
        pack.library_in(parsed.root, parsed.src, parsed.index()),
    );
    if rule.id.package() == "python"
        && rule.id.name() == "pass-through-function"
        && parsed.src.contains("__all__")
    {
        let exports = dunder_all_exports(parsed.root);
        if !exports.is_empty() {
            matches.retain(|matched| !is_exported_top_level_function(matched.get_node(), &exports));
        }
    }
    (!matches.is_empty()).then_some(MatchedRule {
        pack,
        rule,
        matches,
    })
}

fn dunder_all_exports(root: &Root) -> HashSet<String> {
    let mut exports = HashSet::new();
    for child in root.root().children() {
        if child.kind() != "expression_statement" {
            continue;
        }
        let Some(expr) = child.named_children().next() else {
            continue;
        };
        let rhs = match expr.kind().as_ref() {
            "assignment" | "augmented_assignment"
                if expr.field("left").is_some_and(|left| {
                    left.kind() == "identifier" && left.text() == "__all__"
                }) =>
            {
                expr.field("right")
            }
            "call"
                if expr.field("function").is_some_and(|func| {
                    func.kind() == "attribute"
                        && func.field("object").is_some_and(|obj| {
                            obj.kind() == "identifier" && obj.text() == "__all__"
                        })
                        && func
                            .field("attribute")
                            .is_some_and(|attr| matches!(attr.text().as_ref(), "append" | "extend"))
                }) =>
            {
                expr.field("arguments")
            }
            _ => None,
        };
        let Some(rhs) = rhs else {
            continue;
        };
        for inner in rhs.dfs() {
            if inner.kind() == "string"
                && let Some(content) = inner
                    .children()
                    .find(|part| part.kind() == "string_content")
            {
                let text = content.text();
                if !text.is_empty() {
                    exports.insert(text.into_owned());
                }
            }
        }
    }
    exports
}

fn is_exported_top_level_function(node: &Node<'_>, exports: &HashSet<String>) -> bool {
    if node.kind() != "function_definition" {
        return false;
    }
    let is_top_level = match node.parent() {
        Some(parent) if parent.kind() == "module" => true,
        Some(parent)
            if parent.kind() == "decorated_definition"
                && parent.parent().is_some_and(|gp| gp.kind() == "module") =>
        {
            !is_deprecated_decorated(&parent)
        }
        _ => false,
    };
    if !is_top_level || has_leading_deprecation_warn(node) {
        return false;
    }
    node.field("name")
        .is_some_and(|name| exports.contains(name.text().as_ref()))
}

fn is_deprecated_decorated(decorated: &Node<'_>) -> bool {
    decorated.children().any(|child| {
        if child.kind() != "decorator" {
            return false;
        }
        let Some(expr) = child.named_children().next() else {
            return false;
        };
        let target = if expr.kind() == "call" {
            let Some(func) = expr.field("function") else {
                return false;
            };
            func
        } else {
            expr
        };
        match target.kind().as_ref() {
            "identifier" => target.text() == "deprecated",
            "attribute" => target
                .field("attribute")
                .is_some_and(|attr| attr.text() == "deprecated"),
            _ => false,
        }
    })
}

fn has_leading_deprecation_warn(func: &Node<'_>) -> bool {
    let Some(body) = func.field("body") else {
        return false;
    };
    let mut seen_code = false;
    for child in body.named_children() {
        if child.kind().contains("comment") {
            continue;
        }
        if !seen_code && crate::python_ast::is_docstring(&child) {
            seen_code = true;
            continue;
        }
        if child.kind() != "expression_statement" {
            return false;
        }
        let Some(call) = child.named_children().next().filter(|n| n.kind() == "call") else {
            return false;
        };
        let is_warn = call.field("function").is_some_and(|func_node| {
            (func_node.kind() == "identifier" && func_node.text() == "warn")
                || (func_node.kind() == "attribute"
                    && func_node
                        .field("attribute")
                        .is_some_and(|attr| attr.text() == "warn"))
        });
        return is_warn
            && call.field("arguments").is_some_and(|args| {
                args.dfs().any(|item| {
                    item.kind() == "identifier"
                        && matches!(
                            item.text().as_ref(),
                            "DeprecationWarning" | "PendingDeprecationWarning"
                        )
                })
            });
    }
    false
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
                    retain_rule_matches(parsed, pack, rule, raw, file.disk)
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
                    retain_rule_matches(parsed, pack, rule, raw, file.disk)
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
    pub(crate) fix_plan: Option<crate::fix_spec::FixPlanSpec>,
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
        let primary_span = self
            .issue
            .primary_span
            .clone()
            .or_else(|| (!self.range.is_empty()).then(|| self.range.clone()));
        Issue {
            primary_span,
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
        let primary_span = self
            .issue
            .primary_span
            .or_else(|| (!self.range.is_empty()).then_some(self.range));
        Issue {
            primary_span,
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
        let range = 0..text.lines().next().map_or(0, str::len);
        Self {
            issue: Issue {
                id: RuleId::qualified(OWN_PACK, "invalid-rule"),
                category: crate::category::RuleCategory::Bundled,
                file,
                position: Some(Position { line: 1, column: 1 }),
                primary_span: (!range.is_empty()).then(|| range.clone()),
                severity: Severity::Error,
                message,
                fix: None,
                fix_plan: None,
                help: None,
                related: Vec::new(),
                symbol: None,
            },
            range,
            fix: None,
            fix_plan: None,
        }
    }
}

#[derive(Debug)]
pub(crate) enum Fixed {
    Converged { source: String, count: usize },
    PassLimit { source: String, count: usize },
}

pub(crate) fn accepts_rewrite(path: &Path, before: &str, after: &str) -> bool {
    crate::syntax::accepts_rewrite_as(language_of(path), before, after)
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
            let batch =
                validated_batch(&parsed, &mut analysis, allowed, &mut record).or_else(|| {
                    if analysis.optimize_deferred {
                        append_deferred_optimize(
                            file,
                            &parsed,
                            self.catalog,
                            mode,
                            &mut analysis.found,
                        );
                        analysis.optimize_deferred = false;
                        validated_batch(&parsed, &mut analysis, allowed, &mut record)
                    } else {
                        None
                    }
                });
            let Some((next, applied)) = batch else {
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
    /// True when `optimize/*` analysis was deferred behind pending AST-grep fixes.
    pub(crate) optimize_deferred: bool,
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
        "optuna-search-cv-missing-groups" => {
            crate::model_checks::optuna_search_cv_missing_groups(call)
        }
        "optuna-search-cv-deprecated-distributions" => call
            .ancestors()
            .any(|node| resolved_call(&node).is_some_and(|name| is_optuna_search_cv(&name))),
        _ => resolved_call(call).is_some_and(|name| is_optuna_integration_symbol(&name)),
    }
}

fn resolve_rule_message(
    rule: &Rule,
    m: &NodeMatch<'_, StrDoc<SupportLang>>,
    settings: &Settings,
) -> Option<String> {
    let detector = crate::math_opt_static::opt_rule_detector(rule.id.package(), rule.id.name());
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
        let (x, y) = crate::model_checks::early_stop_test_pair(m, rule.id.package())?;
        return Some(format!(
            "{} Held-out pair: {x}, {y}.",
            rule.config.get_message(m)
        ));
    }
    if rule.id.package() == "python" {
        match rule.id.name() {
            "source-derived-name" => return settings.references.banned_name(m),
            "import-side-effect" if crate::python_effects::builds_module_namespace(m) => {
                return None;
            }
            "repeated-block" => return crate::bloat::repeated_block_message(m),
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

fn workspace_fix_level(
    rule: &Rule,
    root: &Root,
    m: &NodeMatch<'_, StrDoc<SupportLang>>,
) -> Option<Applicability> {
    if rule.workspace_fix {
        let level = rule.fix?;
        if rule.id.package() == "python"
            && !crate::codemod::python_workspace::can_plan_locally(root, rule.id.name(), m)
        {
            return None;
        }
        Some(level)
    } else if crate::fix_spec::is_python_workspace_fix_rule(rule.id.package(), rule.id.name())
        && rule.fix.is_some()
        && crate::codemod::python_workspace::can_plan_locally(root, rule.id.name(), m)
    {
        Some(Applicability::Unsafe)
    } else {
        None
    }
}

fn ensure_fallback_plans(language: SupportLang, found: &mut [Found]) {
    for finding in found {
        if finding.id().package() == OWN_PACK
            || finding.fix.is_some()
            || finding.raw_issue().fix.is_some()
            || finding.fix_plan.is_some()
        {
            continue;
        }
        let spec = if finding.id().package() == "optimize" {
            crate::fix_spec::optimize_refactor_brief(finding.id().name())
        } else if language == SupportLang::Python {
            crate::fix_spec::rule_refactor_brief(finding.id(), &finding.raw_issue().message)
        } else {
            continue;
        };
        finding.issue.fix_plan = Some(spec.kind());
        finding.fix_plan = Some(spec);
    }
}

struct MatchCtx<'a> {
    file: File<'a>,
    catalog: &'a Catalog,
    mode: ReportMode,
}

fn build_matched_issue(
    ctx: &MatchCtx<'_>,
    pack: &Pack,
    rule: &Rule,
    root: &Root,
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
        primary_span: Some(m.range()),
        severity: rule.severity_under(ctx.catalog.style),
        message,
        fix: full.then(|| workspace_fix_level(rule, root, m)).flatten(),
        fix_plan: full
            .then(|| {
                rule.fix_plan
                    .as_ref()
                    .map(crate::fix_spec::FixPlanSpec::kind)
            })
            .flatten(),
        help: full
            .then(|| {
                pack.page(rule.id.name())
                    .or_else(|| rule.config.url.clone())
            })
            .flatten(),
        related: Vec::new(),
        symbol: None,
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
            safe_numeric: settings.safe_numeric,
        },
        file,
        settings,
    );
    let calls = find_package_calls(file.path, root, &applicable, cache, edits, mode);

    let context = FixContext {
        parsed,
        import_offset: OnceCell::new(),
    };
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
            let Some(message) = resolve_rule_message(rule, &m, settings) else {
                continue;
            };
            let fix = level.and_then(|level| context.build(rule, &m, pack, &unbound, level));
            let ctx = MatchCtx {
                file,
                catalog,
                mode,
            };
            let issue = build_matched_issue(&ctx, pack, rule, root, &m, message);
            push_matched_found(&mut found, rule, &m, src, issue, fix, mode);
        }
    }
    let mut optimize_deferred = false;
    if mode == ReportMode::Full {
        optimize_deferred = append_rust_analyzer_findings(file, parsed, catalog, edits, &mut found);
        if matches!(edits, Edits::Report) {
            parsed.validate(found.iter_mut().map(|finding| &mut finding.fix));
            ensure_fallback_plans(language, &mut found);
        }
    }
    Linted {
        found,
        calls,
        cross_file,
        optimize_deferred,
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
        fix_plan: Option<crate::fix_spec::FixPlanSpec>,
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
        let fix_plan_name = fix_plan.as_ref().map(crate::fix_spec::FixPlanSpec::kind);
        self.found.push(Found {
            issue: Issue {
                id: rule.id.clone(),
                category: pack.rule_category(),
                file: self.file.path.to_path_buf(),
                position: Some(Position {
                    line: primary_line,
                    column: 1,
                }),
                primary_span: (!range.is_empty()).then(|| range.clone()),
                severity: rule.severity_under(self.catalog.style),
                message,
                fix: None,
                fix_plan: fix_plan_name,
                help: pack
                    .page(rule.id.name())
                    .or_else(|| rule.config.url.clone()),
                related,
                symbol: None,
            },
            range,
            fix,
            fix_plan,
        });
    }
}

fn push_mock_echo(
    sink: &mut RustAnalyzerSink<'_>,
    file: File<'_>,
    parsed: &Parsed<'_>,
    catalog: &Catalog,
) {
    if parsed.language == SupportLang::Python
        && parsed.src.contains("unittest")
        && let Some((pack, rules)) = active_pack_rules(catalog, "python")
        && let Some(&rule) = rules.get("mock-return-echo")
        && rule.runs_on(file.path)
    {
        for (line, primary_span, message) in
            crate::mock_echo::mock_return_echo_findings(parsed.root)
        {
            sink.push_with_fix(
                pack,
                rule,
                AnalyzerLocation {
                    lines: &[line],
                    primary_span: Some(primary_span),
                },
                message,
                None,
                rule.fix_plan.clone(),
            );
        }
    }
}

fn push_python_class_analyzers(
    sink: &mut RustAnalyzerSink<'_>,
    file: File<'_>,
    parsed: &Parsed<'_>,
    catalog: &Catalog,
) {
    let Some((pack, rules)) = active_pack_rules(catalog, "python") else {
        return;
    };
    if let Some(&rule) = rules.get("default-only-subclass")
        && rule.runs_on(file.path)
    {
        for (line, primary_span, message) in
            crate::bloat::default_only_subclass_findings(&parsed.root.root())
        {
            sink.push_with_fix(
                pack,
                rule,
                AnalyzerLocation {
                    lines: &[line],
                    primary_span: Some(primary_span),
                },
                message,
                None,
                rule.fix_plan.clone(),
            );
        }
    }
    if parsed.src.contains("staticmethod")
        && let Some(&rule) = rules.get("staticmethod-namespace-class")
        && rule.runs_on(file.path)
    {
        for (line, primary_span, message) in
            crate::bloat::staticmethod_namespace_class_findings(&parsed.root.root())
        {
            sink.push_with_fix(
                pack,
                rule,
                AnalyzerLocation {
                    lines: &[line],
                    primary_span: Some(primary_span),
                },
                message,
                None,
                rule.fix_plan.clone(),
            );
        }
    }
}

fn append_rust_analyzer_findings(
    file: File<'_>,
    parsed: &Parsed<'_>,
    catalog: &Catalog,
    edits: Edits,
    found: &mut Vec<Found>,
) -> bool {
    let src = parsed.src;
    if crate::zones::is_generated_content(file.path, src)
        || crate::zones::is_minified_js(file.path, src)
    {
        return false;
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

    if optimize_pass == OptimizePass::Run {
        push_optimize(&mut sink, file, parsed, catalog, edits, &existing_by_line);
    }
    push_harden(&mut sink, file, parsed, catalog, edits, &existing_by_line);
    if language == SupportLang::Python && src.contains("class ") {
        push_python_class_analyzers(&mut sink, file, parsed, catalog);
    }
    push_mock_echo(&mut sink, file, parsed, catalog);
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
    optimize_pass == OptimizePass::Defer
}

fn append_deferred_optimize(
    file: File<'_>,
    parsed: &Parsed<'_>,
    catalog: &Catalog,
    edits: Edits,
    found: &mut Vec<Found>,
) {
    let src = parsed.src;
    if crate::zones::is_generated_content(file.path, src)
        || crate::zones::is_minified_js(file.path, src)
    {
        return;
    }
    let existing_by_line = existing_rules_by_line(found);
    let suppressions = src
        .contains("ast-grep-ignore")
        .then(|| FileSuppressions::parse(src, parsed.language));
    let mut sink = RustAnalyzerSink {
        file,
        src,
        catalog,
        suppressions,
        consumed_lines: HashSet::new(),
        found,
    };
    push_optimize(&mut sink, file, parsed, catalog, edits, &existing_by_line);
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

fn push_optimize(
    sink: &mut RustAnalyzerSink<'_>,
    file: File<'_>,
    parsed: &Parsed<'_>,
    catalog: &Catalog,
    edits: Edits,
    existing_by_line: &HashMap<usize, Vec<(String, String)>>,
) {
    let language = parsed.language;
    let src = parsed.src;
    if let Some((pack, rules)) = active_pack_rules(catalog, "optimize") {
        let effects = if language == SupportLang::Python {
            crate::python_effects::Effects::of(parsed.root)
        } else {
            crate::python_effects::Effects::default()
        };
        let findings = crate::optimize::check_file(file.path, language, parsed.root, &effects);
        let mut used_names = if !findings.is_empty() && language == SupportLang::Python {
            crate::rewrite::native_fixes::collect_identifiers(parsed.root)
        } else {
            std::collections::BTreeSet::new()
        };
        for finding in findings {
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
                    &effects,
                    src,
                    &finding.lines,
                    &finding.spans,
                    &mut used_names,
                )
                .filter(|f| edits.includes(f.level));
                let fix_plan = fix
                    .is_none()
                    .then(|| crate::fix_spec::optimize_refactor_brief(finding.rule));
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
}

fn push_harden(
    sink: &mut RustAnalyzerSink<'_>,
    file: File<'_>,
    parsed: &Parsed<'_>,
    catalog: &Catalog,
    edits: Edits,
    existing_by_line: &HashMap<usize, Vec<(String, String)>>,
) {
    let language = parsed.language;
    let src = parsed.src;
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

/// The source of one file as a fix sees it.
pub(super) struct Parsed<'s> {
    root: &'s Root,
    packs: OnceCell<Vec<usize>>,
    imported: OnceCell<Vec<String>>,
    index: OnceCell<FileIndex<'s>>,
    tokens: OnceCell<HashSet<&'s str>>,
    imports: OnceCell<Option<Vec<Import>>>,
    pub(super) src: &'s str,
    language: SupportLang,
    /// The number of syntax errors that tree-sitter finds in `src`.
    errors: usize,
    /// Whether libcst parses `src` as Python, found out for the first fix that asks.
    python: OnceCell<bool>,
    /// How often `src` imports a name that it has imported already.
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
        self.imported
            .get_or_init(|| crate::python_ast::imported_python_modules(self.root))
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

    pub(super) fn index(&self) -> &FileIndex<'s> {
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
