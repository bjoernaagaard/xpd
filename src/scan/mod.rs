//! Walks paths, fixes and lints each file with the rule packs that apply to it.

use xpd_fix::edit::{range_of, text_of};
pub(crate) use xpd_fix::{Batch, FileFix, MAX_FIX_PASSES};
use xpd_fix::{Consent, Draft, FileSource, Layer, Settled, converge};

use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock, RwLock};

use anyhow::{Context, Result};
use ast_grep_config::CombinedScan;
use ast_grep_core::matcher::MatcherExt;
use ast_grep_core::tree_sitter::StrDoc;
use ast_grep_core::{Language, Matcher, NodeMatch};
use ast_grep_language::SupportLang;
use xpd_facts::FactsHost;
use xpd_facts::calls::CallEffects;
use xpd_project::codemod::python_workspace::{FilePlanCache, can_plan_locally_cached};
use xpd_project::notebook::{CellOffsets, NotebookFile};
use xpd_python::{PyNode, SyntaxView};
use xpd_rules::fixers::native;
use xpd_rules::{bloat, harden, import_side_effect, math_opt, mock_echo, optimize, steps};

use crate::catalog::Catalog;
use crate::detection::Detected;
use crate::fix_safety::Applicability;
use crate::names::FileIndex;
use crate::pack::{Pack, WORKFLOW_PACKS};
use crate::pack_names::OWN_PACK;
use crate::package_check::Calls;
use crate::python_ast::{is_optuna_integration_symbol, is_optuna_search_cv, resolved_call};
use crate::report::{Issue, Position, RelatedLocation};
use crate::rule::{FactsOf, Rule};
use crate::rule_id::RuleId;
use crate::settings::Settings;
use crate::severity::Severity;
use crate::source::{File, files_under, is_notebook, is_python, language_of, read_source};
use crate::suppression::FileSuppressions;
use crate::syntax::{Node, Root, parse_as, parses_python_cells, repeated_imports, syntax_errors};
use crate::venv::Distributions;

mod auto_import;
mod canonical_api;
mod compiled;
pub(crate) mod consent;
use auto_import::{FixContext, Import, imports, unbound_names};
use consent::consent_of;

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
        if is_notebook(path) {
            return fs::read_to_string(path).is_ok_and(|raw| NotebookFile::from_json(&raw).is_ok());
        }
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

/// Maps `items` across Rayon workers in dynamic longest-processing-time-first order, preserving
/// the input order in the returned vector.
pub(crate) fn par_map_lpt<T: Sync, R: Send>(
    items: &[T],
    weight: impl Fn(&T) -> usize,
    work: impl Fn(&T) -> R + Sync,
) -> Vec<R> {
    if items.len() <= 1 {
        return items.iter().map(work).collect();
    }
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by(|&a, &b| weight(&items[b]).cmp(&weight(&items[a])));
    let next = AtomicUsize::new(0);
    let per_worker: Vec<Vec<(usize, R)>> = rayon::broadcast(|_| {
        let mut local = Vec::new();
        loop {
            let pos = next.fetch_add(1, Ordering::Relaxed);
            if pos >= order.len() {
                break;
            }
            let idx = order[pos];
            local.push((idx, work(&items[idx])));
        }
        local
    });
    let mut slots: Vec<Option<R>> = (0..items.len()).map(|_| None).collect();
    for worker_items in per_worker {
        for (idx, result) in worker_items {
            slots[idx] = Some(result);
        }
    }
    slots
        .into_iter()
        .map(|slot| slot.expect("every item processed once"))
        .collect()
}

/// Lints each file, after applying fixes up to `fix` when it is set and writing them back.
pub(crate) fn scan(
    root: &Path,
    files: &[PathBuf],
    catalog: &Catalog,
    settings: &Settings,
    fix: Option<Applicability>,
) -> Result<Scanned> {
    use rayon::iter::{IntoParallelRefIterator, ParallelIterator};

    let cache = ScanCache::new(catalog).in_project(root);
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
    loaded: impl FnMut(&str) -> bool + Send,
) -> Result<ScannedFile> {
    let Some(source) = source else {
        return Ok(None);
    };
    let Some(allowed) = fix else {
        return Ok(Some((cache.report(file, source, settings), 0, None)));
    };
    let disk = file.disk.context("missing file path for fix")?;
    let mut notebook = if is_notebook(file.path) {
        let raw = fs::read_to_string(disk)?;
        let book = NotebookFile::from_json(&raw)?;
        anyhow::ensure!(
            book.source_code() == source,
            "{} changed during the scan",
            file.path.display()
        );
        Some(book)
    } else {
        None
    };
    let Some((fixed, report)) = on_worker(|| {
        cache.fix_inner(
            file,
            source.to_owned(),
            allowed,
            settings,
            FixReport::Emit,
            loaded,
            |_| {},
            notebook.as_mut(),
        )
    })?
    else {
        return Ok(None);
    };
    let (source, count, limit) = match fixed {
        Fixed::Converged { source, count } => (source, count, None),
        Fixed::PassLimit { source, count } => (source, count, Some(file.path.to_owned())),
    };
    if count > 0 {
        let contents = match notebook {
            Some(mut book) => book.apply_edits(&[])?,
            None => source,
        };
        fs::write(disk, contents)
            .with_context(|| format!("cannot write {}", file.path.display()))?;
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

struct PythonNodeKinds {
    call: usize,
    attribute: usize,
    identifier: usize,
    keyword_argument: usize,
    dotted_name: usize,
}

fn python_node_kinds() -> &'static PythonNodeKinds {
    static KINDS: OnceLock<PythonNodeKinds> = OnceLock::new();
    KINDS.get_or_init(|| {
        let parsed = parse_as("from a.b import c\na.b(k=1)", SupportLang::Python);
        let mut call = 0;
        let mut attribute = 0;
        let mut identifier = 0;
        let mut keyword_argument = 0;
        let mut dotted_name = 0;
        for node in parsed.root().dfs() {
            match node.kind().as_ref() {
                "call" => call = usize::from(node.kind_id()),
                "attribute" => attribute = usize::from(node.kind_id()),
                "identifier" => identifier = usize::from(node.kind_id()),
                "keyword_argument" => keyword_argument = usize::from(node.kind_id()),
                "dotted_name" => dotted_name = usize::from(node.kind_id()),
                _ => {}
            }
        }
        PythonNodeKinds {
            call,
            attribute,
            identifier,
            keyword_argument,
            dotted_name,
        }
    })
}

fn python_call_leaf<'a>(node: &Node<'_>, src: &'a str, kinds: &PythonNodeKinds) -> Option<&'a str> {
    let func = node.field("function")?;
    let func_kind = usize::from(func.kind_id());
    if func_kind == kinds.identifier {
        Some(&src[func.range()])
    } else if func_kind == kinds.attribute {
        let attr = func.field("attribute")?;
        Some(&src[attr.range()])
    } else {
        None
    }
}

fn python_attr_leaf<'a>(node: &Node<'_>, src: &'a str) -> Option<&'a str> {
    let attr = node.field("attribute")?;
    Some(&src[attr.range()])
}

fn python_attr_parent_leaf<'a>(
    node: &Node<'_>,
    src: &'a str,
    kinds: &PythonNodeKinds,
) -> Option<&'a str> {
    let obj = node.field("object")?;
    if usize::from(obj.kind_id()) != kinds.attribute {
        return None;
    }
    let parent_attr = obj.field("attribute")?;
    Some(&src[parent_attr.range()])
}

fn python_attr_obj_ident<'a>(
    node: &Node<'_>,
    src: &'a str,
    kinds: &PythonNodeKinds,
) -> Option<&'a str> {
    let obj = node.field("object")?;
    if usize::from(obj.kind_id()) != kinds.identifier {
        return None;
    }
    Some(&src[obj.range()])
}

fn python_kwarg_name<'a>(node: &Node<'_>, src: &'a str) -> Option<&'a str> {
    let name = node.field("name")?;
    Some(&src[name.range()])
}

type PackRule<'c> = (&'c Pack, &'c Rule);

/// Runs rules with the matchers of ast-grep, in one walk of the tree.
struct AstGrepScanner<'c> {
    rules: Vec<PackRule<'c>>,
    rule_kinds: Vec<Vec<usize>>,
    kind_to_slot: Vec<Option<usize>>,
    num_slots: usize,
    python_kinds: Option<&'static PythonNodeKinds>,
}

/// The rules to run on the files with one [`ScanKey`].
struct ScanPlan<'c> {
    selected: Vec<PackRule<'c>>,
    /// The rules that report nothing but can use up a suppression comment.
    inactive: Vec<PackRule<'c>>,
    /// The rule that reports the unused suppression comments of the file.
    unused: Option<PackRule<'c>>,
    language: SupportLang,
    suppressions: bool,
    /// Runs every selected rule on a file that the compiled rules cannot read.
    all: OnceLock<AstGrepScanner<'c>>,
    /// [`ScanPlan::all`] for a file with suppression comments.
    combined: OnceLock<CombinedScan<'c, SupportLang>>,
    /// Runs the selected and then the inactive rules that have no compiled form.
    interpreted: OnceLock<AstGrepScanner<'c>>,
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
    project: Option<PathBuf>,
    unused: Option<(&'c Pack, &'c Rule)>,
    restricted: Vec<(&'c Pack, &'c Rule)>,
    /// The bundled packs that a file can activate.
    modules: HashSet<&'c str>,
    plans: RwLock<HashMap<ScanKey, Arc<ScanPlan<'c>>>>,
    facts: FactsHost,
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
            project: None,
            unused: catalog
                .packs
                .iter()
                .find_map(|pack| pack.unused_suppression().map(|rule| (pack.as_ref(), rule))),
            restricted,
            modules: catalog
                .packs
                .iter()
                .filter(|pack| {
                    !pack.is_local()
                        && (!WORKFLOW_PACKS.contains(&pack.module.as_str())
                            || catalog.is_explicit_workflow_pack(pack))
                })
                .map(|pack| pack.module.as_str())
                .collect(),
            plans: RwLock::default(),
            facts: FactsHost::new(Path::new("/")),
        }
    }

    pub(crate) fn in_project(self, root: &Path) -> Self {
        Self {
            project: Some(root.to_path_buf()),
            facts: FactsHost::new(root),
            ..self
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
                        .map(|rule| (pack, rule)),
                );
            }
        }
        let plan = ScanPlan {
            selected,
            inactive,
            unused: (self.unused).filter(|_| key.suppressions && key.edits == Edits::Report),
            language: key.language,
            suppressions: key.suppressions,
            all: OnceLock::new(),
            combined: OnceLock::new(),
            interpreted: OnceLock::new(),
        };
        Arc::clone(
            self.plans
                .write()
                .expect("scan cache write lock")
                .entry(key)
                .or_insert_with(|| Arc::new(plan)),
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
    facts: &FactsOf<'_>,
) -> Option<MatchedRule<'p, 'r>> {
    let mut matches = rule.retain_matches(
        parsed.root,
        raw,
        disk,
        pack.library_in(parsed.root, parsed.src),
        facts,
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

type RawMatch<'r> = NodeMatch<'r, StrDoc<SupportLang>>;

struct MatchedRule<'p, 'r> {
    pack: &'p Pack,
    rule: &'p Rule,
    matches: Vec<NodeMatch<'r, StrDoc<SupportLang>>>,
}

struct DirectDispatch<'r> {
    by_slot: Vec<Vec<usize>>,
    call_by_name: HashMap<&'r str, Vec<usize>>,
    attr_by_name: HashMap<&'static str, Vec<usize>>,
    attr_parent_by_name: HashMap<&'static str, Vec<usize>>,
    attr_obj_by_name: HashMap<&'r str, Vec<usize>>,
    kwarg_by_name: HashMap<&'static str, Vec<usize>>,
    dotted_by_name: HashMap<&'static str, Vec<usize>>,
    ident_by_name: HashMap<&'static str, Vec<usize>>,
    any_active: bool,
}

impl<'r> DirectDispatch<'r> {
    fn build(parsed: &Parsed<'r>, scanner: &AstGrepScanner<'_>) -> Self {
        let tokens = parsed.ident_tokens();
        let mut table = Self {
            by_slot: vec![Vec::new(); scanner.num_slots],
            call_by_name: HashMap::new(),
            attr_by_name: HashMap::new(),
            attr_parent_by_name: HashMap::new(),
            attr_obj_by_name: HashMap::new(),
            kwarg_by_name: HashMap::new(),
            dotted_by_name: HashMap::new(),
            ident_by_name: HashMap::new(),
            any_active: false,
        };
        for (idx, (_, rule)) in scanner.rules.iter().enumerate() {
            if !rule.matches_tokens(tokens) {
                continue;
            }
            if let Some(pk) = scanner.python_kinds
                && table.register_python_rule(parsed, pk, idx, rule, &scanner.rule_kinds[idx])
            {
                continue;
            }
            for &kind in &scanner.rule_kinds[idx] {
                if let Some(slot) = scanner.kind_to_slot[kind] {
                    table.by_slot[slot].push(idx);
                    table.any_active = true;
                }
            }
        }
        table
    }

    fn register_python_rule(
        &mut self,
        parsed: &Parsed<'r>,
        pk: &PythonNodeKinds,
        idx: usize,
        rule: &Rule,
        kinds: &[usize],
    ) -> bool {
        match rule.node_dispatch {
            crate::rule::NodeDispatchRef::Call(names) if kinds == [pk.call] => {
                for &name in names {
                    self.call_by_name.entry(name).or_default().push(idx);
                }
                self.any_active = true;
                true
            }
            crate::rule::NodeDispatchRef::CallOrAliasedFrom { names, module }
                if kinds == [pk.call] =>
            {
                for &name in names {
                    self.call_by_name.entry(name).or_default().push(idx);
                }
                for &alias in parsed.import_facts().aliases_from_module(module) {
                    if !names.contains(&alias) {
                        self.call_by_name.entry(alias).or_default().push(idx);
                    }
                }
                self.any_active = true;
                true
            }
            crate::rule::NodeDispatchRef::Attr(names) if kinds == [pk.attribute] => {
                for &name in names {
                    self.attr_by_name.entry(name).or_default().push(idx);
                }
                self.any_active = true;
                true
            }
            crate::rule::NodeDispatchRef::AttrParentAttr(names) if kinds == [pk.attribute] => {
                for &name in names {
                    self.attr_parent_by_name.entry(name).or_default().push(idx);
                }
                self.any_active = true;
                true
            }
            crate::rule::NodeDispatchRef::AttrObjectModule(module) if kinds == [pk.attribute] => {
                self.register_attr_object_module(parsed, module, idx);
                true
            }
            crate::rule::NodeDispatchRef::AttrOrFromImport { names, module }
                if !parsed.has_from_import_of(module) =>
            {
                if kinds.contains(&pk.attribute) {
                    for &name in names {
                        self.attr_by_name.entry(name).or_default().push(idx);
                    }
                    self.any_active = true;
                }
                true
            }
            crate::rule::NodeDispatchRef::Kwarg(names) if kinds == [pk.keyword_argument] => {
                for &name in names {
                    self.kwarg_by_name.entry(name).or_default().push(idx);
                }
                self.any_active = true;
                true
            }
            crate::rule::NodeDispatchRef::DottedName(names) if kinds == [pk.dotted_name] => {
                for &name in names {
                    self.dotted_by_name.entry(name).or_default().push(idx);
                }
                self.any_active = true;
                true
            }
            crate::rule::NodeDispatchRef::Ident(names) if kinds == [pk.identifier] => {
                for &name in names {
                    self.ident_by_name.entry(name).or_default().push(idx);
                }
                self.any_active = true;
                true
            }
            _ => false,
        }
    }

    fn register_attr_object_module(
        &mut self,
        parsed: &Parsed<'r>,
        module: &'static str,
        idx: usize,
    ) {
        let imports = parsed.import_facts();
        if let Some((_, leaf)) = module.rsplit_once('.') {
            self.attr_parent_by_name.entry(leaf).or_default().push(idx);
            for &binding in imports.bindings_of(module) {
                self.attr_obj_by_name.entry(binding).or_default().push(idx);
            }
        } else {
            self.attr_obj_by_name.entry(module).or_default().push(idx);
            for &binding in imports.bindings_of(module) {
                if binding != module {
                    self.attr_obj_by_name.entry(binding).or_default().push(idx);
                }
            }
        }
        self.any_active = true;
    }

    fn scan_node(
        &self,
        node: &Node<'r>,
        src: &'r str,
        scanner: &AstGrepScanner<'_>,
        raw_by_rule: &mut [Vec<NodeMatch<'r, StrDoc<SupportLang>>>],
    ) {
        let kind = usize::from(node.kind_id());
        if let Some(&Some(slot)) = scanner.kind_to_slot.get(kind) {
            match_rule_list(node, scanner, &self.by_slot[slot], raw_by_rule);
        }
        let Some(pk) = scanner.python_kinds else {
            return;
        };
        if kind == pk.attribute {
            if !self.attr_by_name.is_empty()
                && let Some(rules) =
                    python_attr_leaf(node, src).and_then(|leaf| self.attr_by_name.get(leaf))
            {
                match_rule_list(node, scanner, rules, raw_by_rule);
            }
            if !self.attr_parent_by_name.is_empty()
                && let Some(rules) = python_attr_parent_leaf(node, src, pk)
                    .and_then(|leaf| self.attr_parent_by_name.get(leaf))
            {
                match_rule_list(node, scanner, rules, raw_by_rule);
            }
            if !self.attr_obj_by_name.is_empty()
                && let Some(rules) = python_attr_obj_ident(node, src, pk)
                    .and_then(|ident| self.attr_obj_by_name.get(ident))
            {
                match_rule_list(node, scanner, rules, raw_by_rule);
            }
            return;
        }
        let dispatched = if !self.call_by_name.is_empty() && kind == pk.call {
            python_call_leaf(node, src, pk).and_then(|leaf| self.call_by_name.get(leaf))
        } else if !self.kwarg_by_name.is_empty() && kind == pk.keyword_argument {
            python_kwarg_name(node, src).and_then(|name| self.kwarg_by_name.get(name))
        } else if !self.dotted_by_name.is_empty() && kind == pk.dotted_name {
            self.dotted_by_name.get(&src[node.range()])
        } else if !self.ident_by_name.is_empty() && kind == pk.identifier {
            self.ident_by_name.get(&src[node.range()])
        } else {
            None
        };
        if let Some(rules) = dispatched {
            match_rule_list(node, scanner, rules, raw_by_rule);
        }
    }
}

fn match_rule_list<'r>(
    node: &Node<'r>,
    scanner: &AstGrepScanner<'_>,
    rule_indices: &[usize],
    raw_by_rule: &mut [Vec<NodeMatch<'r, StrDoc<SupportLang>>>],
) {
    for &idx in rule_indices {
        if let Some(matched) = scanner.rules[idx].1.config.matcher.match_node(node.clone()) {
            raw_by_rule[idx].push(matched);
        }
    }
}

impl<'c> AstGrepScanner<'c> {
    fn new(rules: Vec<PackRule<'c>>, language: SupportLang) -> Self {
        let mut max_kind = 0usize;
        let rule_kinds: Vec<Vec<usize>> = rules
            .iter()
            .map(|(_, rule)| {
                let kinds = rule.config.matcher.potential_kinds();
                let list: Vec<usize> = kinds.iter().flatten().collect();
                max_kind = list.iter().copied().fold(max_kind, usize::max);
                list
            })
            .collect();
        let mut kind_to_slot: Vec<Option<usize>> = vec![None; max_kind + 1];
        let mut num_slots = 0usize;
        for &kind in rule_kinds.iter().flatten() {
            if kind_to_slot[kind].is_none() {
                kind_to_slot[kind] = Some(num_slots);
                num_slots += 1;
            }
        }
        Self {
            rules,
            rule_kinds,
            kind_to_slot,
            num_slots,
            python_kinds: (language == SupportLang::Python).then(python_node_kinds),
        }
    }

    /// The matches of each rule.
    fn scan<'r>(&self, parsed: &Parsed<'r>) -> Vec<Vec<RawMatch<'r>>> {
        let mut found: Vec<Vec<RawMatch<'r>>> = self.rules.iter().map(|_| Vec::new()).collect();
        if self.rules.is_empty() {
            return found;
        }
        let table = DirectDispatch::build(parsed, self);
        if table.any_active {
            for node in parsed.root.root().dfs() {
                table.scan_node(&node, parsed.src, self, &mut found);
            }
        }
        found
    }
}

/// The rules of `plan` that report in the parsed file, each with its matches. The matches that a
/// suppression comment names are left out.
fn matched_rules<'p, 'r>(
    parsed: &Parsed<'r>,
    plan: &ScanPlan<'p>,
    file: File<'_>,
    facts: &FactsOf<'_>,
) -> Vec<MatchedRule<'p, 'r>> {
    let raw = match parsed.detected {
        Some(detected) => plan.compiled_matches(parsed, detected),
        None => plan.ast_grep_matches(parsed),
    };
    raw.into_iter()
        .filter(|(_, raw)| !raw.is_empty())
        .filter_map(|((pack, rule), raw)| {
            retain_rule_matches(parsed, pack, rule, raw, file.disk, facts)
        })
        .collect()
}

/// One issue with the place of its match in the source, which a caller that edits the text
/// needs, as the language server does.
#[derive(Debug)]
pub(crate) struct Found {
    issue: Issue,
    /// The bytes of the source that the rule matched.
    pub(crate) range: Range<usize>,
    /// What the rule's fix writes for this match. `None` when the issue has no fix.
    pub(crate) fix: Option<FileFix>,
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

    pub(crate) fn issue(&self) -> Issue {
        Self {
            issue: self.issue.clone(),
            range: self.range.clone(),
            fix: self.fix.clone(),
            fix_plan: None,
        }
        .into_issue()
    }

    pub(crate) fn into_issue(self) -> Issue {
        let fix = self.fix.map(|fix| fix.level()).or(self.issue.fix);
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

struct FixPass {
    next: String,
    count: usize,
    cell_edits: Vec<(Range<usize>, String)>,
}

fn validated_batch(
    parsed: &Parsed<'_>,
    analysis: &mut Linted,
    allowed: Applicability,
    record: &mut impl FnMut(&RuleId),
) -> Option<FixPass> {
    fn select(
        analysis: &Linted,
        allowed: Applicability,
        notebook: bool,
    ) -> (Batch<'_>, Vec<&RuleId>) {
        let mut batch = Batch::default();
        let mut ids = Vec::new();
        let mut adds_imports = false;
        for (found, fix) in analysis.proposals(allowed) {
            if notebook && adds_imports && !fix.imports().is_empty() {
                continue;
            }
            if batch.fits(fix) {
                adds_imports |= !fix.imports().is_empty();
                batch.push(fix);
                ids.push(found.id());
            }
        }
        (batch, ids)
    }
    let notebook = parsed.cells.is_some();
    let accepted = |next, batch: &Batch<'_>| {
        let cell_edits = if notebook {
            batch
                .fixes()
                .iter()
                .flat_map(|fix| fix.edits(parsed.src))
                .map(|edit| (range_of(&edit), text_of(&edit).to_owned()))
                .collect()
        } else {
            Vec::new()
        };
        FixPass {
            next,
            count: batch.len(),
            cell_edits,
        }
    };
    let (batch, ids) = select(analysis, allowed, notebook);
    if batch.is_empty() {
        return None;
    }
    let next = batch.apply(parsed.src);
    if parsed.accepts(&next, Some(batch.fixes())) {
        ids.into_iter().for_each(record);
        return Some(accepted(next, &batch));
    }
    parsed.validate(analysis.found.iter_mut().map(|found| &mut found.fix));
    let (batch, ids) = select(analysis, allowed, notebook);
    if batch.is_empty() {
        return None;
    }
    let next = batch.apply(parsed.src);
    if parsed.accepts(&next, Some(batch.fixes())) {
        ids.into_iter().for_each(record);
        return Some(accepted(next, &batch));
    }
    let mut kept = Batch::default();
    let mut current = parsed.src.to_owned();
    for (fix, id) in batch.fixes().iter().copied().zip(ids) {
        let mut more = kept.clone();
        more.push(fix);
        let next = more.apply(parsed.src);
        if parsed.accepts(&next, Some(more.fixes())) {
            record(id);
            current = next;
            kept = more;
        }
    }
    (!kept.is_empty()).then(|| accepted(current, &kept))
}

pub(crate) fn fix_source(
    root: &Path,
    file: File<'_>,
    source: String,
    catalog: &Catalog,
    allowed: Applicability,
) -> Fixed {
    ScanCache::new(catalog)
        .in_project(root)
        .fix_without_report(
            file,
            source,
            allowed,
            &Settings::default(),
            |_| true,
            |_| {},
        )
        .expect("all packs available")
}

/// The notebook at the place of `file` on disk, while its cells still join to `source`.
fn notebook_on_disk(file: File<'_>, source: &str) -> Option<NotebookFile> {
    if !is_notebook(file.path) {
        return None;
    }
    let raw = fs::read_to_string(file.disk?).ok()?;
    NotebookFile::from_json(&raw)
        .ok()
        .filter(|book| book.source_code() == source)
}

impl ScanCache<'_> {
    /// Fixes `source` in memory. The fixes of a notebook stay inside its cells, and a notebook
    /// that cannot take them keeps its source.
    pub(crate) fn fix_without_report(
        &self,
        file: File<'_>,
        source: String,
        allowed: Applicability,
        settings: &Settings,
        loaded: impl FnMut(&str) -> bool + Send,
        record: impl FnMut(&RuleId) + Send,
    ) -> Option<Fixed> {
        let mut notebook = notebook_on_disk(file, &source);
        let unfixed = notebook.is_some().then(|| source.clone());
        let fixed = on_worker(|| {
            self.fix_inner(
                file,
                source,
                allowed,
                settings,
                FixReport::Skip,
                loaded,
                record,
                notebook.as_mut(),
            )
        });
        match fixed {
            Ok(fixed) => fixed.map(|(fixed, _)| fixed),
            Err(_) => Some(Fixed::Converged {
                source: unfixed.expect("only notebook edits fail"),
                count: 0,
            }),
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "fix loop coordinates file, source, applicability, settings, report mode and callbacks"
    )]
    fn fix_inner(
        &self,
        file: File<'_>,
        source: String,
        allowed: Applicability,
        active_settings: &Settings,
        emit_report: FixReport,
        mut loaded: impl FnMut(&str) -> bool,
        mut record: impl FnMut(&RuleId),
        mut notebook: Option<&mut NotebookFile>,
    ) -> Result<Option<(Fixed, Linted)>> {
        let language = language_of(file.path);
        let mut count = 0;
        let mut linted = Linted::default();
        let mut deferred = false;
        let settled = converge(source, |source| -> Result<Option<String>> {
            if !self.may_apply(source, language) {
                return Ok(None);
            }
            let root = parse_as(source, language);
            let detected = self.detect(source, language);
            let view = OnceCell::new();
            let parsed = Parsed::new(source, language, &root, detected.as_ref(), &view)
                .with_notebook(notebook.as_deref());
            if count > 0 && language == SupportLang::Python {
                let _ = parsed.python.set(true);
            }
            let mode = self.fix_mode(allowed, source);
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
            let Some(FixPass {
                next,
                count: applied,
                cell_edits,
            }) = batch
            else {
                if emit_report == FixReport::Emit {
                    linted = if mode == Edits::Report {
                        analysis.in_source_order()
                    } else {
                        analyze_parsed(
                            file,
                            &parsed,
                            self,
                            active_settings,
                            Edits::Report,
                            ReportMode::Full,
                        )
                        .in_source_order()
                    };
                }
                return Ok(None);
            };
            if !loaded(&next) {
                deferred = true;
                return Ok(None);
            }
            if let Some(book) = notebook.as_deref_mut() {
                book.apply_edits(&cell_edits)?;
                anyhow::ensure!(
                    book.source_code() == next,
                    "notebook edit batch disagrees with linted source"
                );
            }
            count += applied;
            Ok(Some(next))
        })?;
        if deferred {
            return Ok(None);
        }
        let Settled { text, complete, .. } = settled;
        if complete {
            let source = text;
            return Ok(Some((Fixed::Converged { source, count }, linted)));
        }
        if emit_report == FixReport::Emit {
            linted = self.report(file, &text, active_settings);
        }
        let source = text;
        Ok(Some((Fixed::PassLimit { source, count }, linted)))
    }

    pub(crate) fn report(&self, file: File<'_>, src: &str, settings: &Settings) -> Linted {
        let detected = self.detect(src, language_of(file.path));
        self.report_detected(file, src, detected.as_ref(), settings)
    }

    /// [`ScanCache::report`] for a file whose [`Detected::of`] is `detected`.
    pub(crate) fn report_detected(
        &self,
        file: File<'_>,
        src: &str,
        detected: Option<&Detected>,
        settings: &Settings,
    ) -> Linted {
        self.report_with_python_hint(file, src, detected, settings, PythonHint::Unknown)
    }

    fn may_apply(&self, src: &str, language: SupportLang) -> bool {
        self.catalog.packs.iter().any(|pack| {
            pack.may_apply(src, language)
                || (language == SupportLang::Python && self.catalog.is_explicit_workflow_pack(pack))
        })
    }

    fn detect(&self, src: &str, language: SupportLang) -> Option<Detected> {
        Detected::of(src, language, Some(&self.modules))
    }

    pub(crate) fn report_known_python(
        &self,
        file: File<'_>,
        src: &str,
        settings: &Settings,
    ) -> Linted {
        let detected = self.detect(src, language_of(file.path));
        self.report_with_python_hint(file, src, detected.as_ref(), settings, PythonHint::Valid)
    }

    fn report_with_python_hint(
        &self,
        file: File<'_>,
        src: &str,
        detected: Option<&Detected>,
        settings: &Settings,
        python_hint: PythonHint,
    ) -> Linted {
        let language = language_of(file.path);
        if !self.may_apply(src, language) {
            return Linted::default();
        }
        on_worker(|| {
            let root = parse_as(src, language);
            let notebook = notebook_on_disk(file, src);
            let view = OnceCell::new();
            let parsed =
                Parsed::new(src, language, &root, detected, &view).with_notebook(notebook.as_ref());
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
        })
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
        if !self.may_apply(src, language) {
            return Linted::default();
        }
        on_worker(|| {
            let detected = self.detect(src, language);
            analyze_parsed(
                file,
                &Parsed::new(src, language, root, detected.as_ref(), &OnceCell::new()),
                self,
                settings,
                Edits::Report,
                mode,
            )
            .in_source_order()
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FixReport {
    Skip,
    Emit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PythonHint {
    Unknown,
    Valid,
}

/// How much diagnostic metadata a report scan computes per matched rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReportMode {
    /// Compute autofixes, syntax validation, labels, and package-check calls.
    Full,
    /// Compute every finding of [`Self::Full`], but no fixes, plans, or package-check calls.
    AllFindings,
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
            .any(|found| found.fix.as_ref().is_some_and(|fix| fix.level() <= allowed))
    }

    pub(crate) fn proposals(&self, allowed: Applicability) -> Vec<(&Found, &FileFix)> {
        let mut edits: Vec<_> = self
            .found
            .iter()
            .filter_map(|found| {
                let fix = found.fix.as_ref().filter(|fix| fix.level() <= allowed)?;
                Some((found, fix))
            })
            .collect();
        edits.sort_by_key(|(_, fix)| {
            (fix.own_edits().first()).map_or(usize::MAX, |edit| range_of(edit).start)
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
    parsed: &Parsed<'_>,
    facts: &FactsOf<'_>,
    settings: &Settings,
) -> Option<String> {
    if let Some(check) = math_opt::Check::of(rule.id.package(), rule.id.name())
        && !(parsed.python_node(m)).is_some_and(|node| check.holds(node, facts))
    {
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
            "import-side-effect"
                if (parsed.python_node(m))
                    .is_some_and(import_side_effect::builds_module_namespace) =>
            {
                return None;
            }
            "repeated-block" => return bloat::repeated_block_message(parsed.python_node(m)?),
            _ => {}
        }
    }
    Some(rule.config.get_message(m))
}

fn citation_findings(
    node: &Node<'_>,
    source: &str,
    issue: &Issue,
    mut doc_fix: Option<FileFix>,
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
    parsed: &Parsed<'_>,
    m: &NodeMatch<'_, StrDoc<SupportLang>>,
) -> Option<Applicability> {
    let level = rule.fix?;
    if rule.workspace_fix && rule.id.package() != "python" {
        return Some(level);
    }
    if !rule.workspace_fix
        && !crate::fix_spec::is_python_workspace_fix_rule(rule.id.package(), rule.id.name())
    {
        return None;
    }
    let root = parsed.python_root()?;
    let node = crate::syntax::same_node(root, m)?;
    let cache = parsed.plan_cache.get_or_init(|| FilePlanCache::new(root));
    can_plan_locally_cached(rule.id.name(), node, cache).then_some(if rule.workspace_fix {
        level
    } else {
        Applicability::Unsafe
    })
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
    parsed: &Parsed<'_>,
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
        fix: full.then(|| workspace_fix_level(rule, parsed, m)).flatten(),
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

pub(crate) fn analyze(
    root: &Path,
    file: File<'_>,
    src: &str,
    catalog: &Catalog,
    settings: &Settings,
) -> Linted {
    ScanCache::new(catalog)
        .in_project(root)
        .report(file, src, settings)
}

/// Runs `work` in the Rayon pool, whose threads have the deep stacks that the facts need. A caller
/// that is in the pool already goes on in its own thread.
fn on_worker<T: Send>(work: impl FnOnce() -> T + Send) -> T {
    rayon::scope(|_| work())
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
    let calls = find_package_calls(file.path, parsed, &applicable, cache, edits, mode);

    let context = FixContext {
        parsed,
        import_offset: OnceCell::new(),
        bundled: OnceCell::new(),
        project: OnceCell::new(),
    };
    let mut found = Vec::new();
    let facts = FactsOf::new(&cache.facts, file.disk, src);
    for MatchedRule {
        pack,
        rule,
        matches,
    } in matched_rules(parsed, &plan, file, &facts)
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
            let Some(message) = resolve_rule_message(rule, &m, parsed, &facts, settings) else {
                continue;
            };
            let fix = level.and_then(|level| context.build(rule, &m, pack, &unbound, level));
            let ctx = MatchCtx {
                file,
                catalog,
                mode,
            };
            let issue = build_matched_issue(&ctx, pack, rule, parsed, &m, message);
            push_matched_found(&mut found, rule, &m, parsed, issue, fix, mode);
        }
    }
    let mut optimize_deferred = false;
    if mode != ReportMode::FindingsOnly {
        optimize_deferred =
            append_rust_analyzer_findings(file, parsed, catalog, settings, edits, &mut found);
    }
    if mode == ReportMode::Full && matches!(edits, Edits::Report) {
        parsed.validate(found.iter_mut().map(|finding| &mut finding.fix));
        ensure_fallback_plans(language, &mut found);
    }
    Linted {
        found,
        calls,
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

impl<'a> RustAnalyzerSink<'a> {
    fn new<'s: 'a>(
        file: File<'a>,
        parsed: &Parsed<'s>,
        catalog: &'a Catalog,
        found: &'a mut Vec<Found>,
    ) -> Self {
        let suppressions =
            parsed
                .src
                .contains("ast-grep-ignore")
                .then(|| match parsed.python_root() {
                    Some(root) => FileSuppressions::from_python(root),
                    None => FileSuppressions::from_root(parsed.root),
                });
        Self {
            file,
            src: parsed.src,
            catalog,
            suppressions,
            consumed_lines: HashSet::new(),
            found,
        }
    }

    fn finish(self) {
        let consumed = self.consumed_lines;
        if !consumed.is_empty() {
            self.found.retain(|item| {
                let issue = item.raw_issue();
                !(issue.id.package() == "xpd"
                    && issue.id.name() == "unused-suppression"
                    && issue
                        .position
                        .is_some_and(|pos| consumed.contains(&pos.line)))
            });
        }
    }

    fn push_with_fix(
        &mut self,
        pack: &Pack,
        rule: &Rule,
        location: AnalyzerLocation<'_>,
        message: String,
        fix: Option<FileFix>,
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
    if parsed.src.contains("unittest")
        && let Some(root) = parsed.python_root()
        && let Some((pack, rules)) = active_pack_rules(catalog, "python")
        && let Some(&rule) = rules.get("mock-return-echo")
        && rule.runs_on(file.path)
    {
        for (line, primary_span, message) in mock_echo::mock_return_echo_findings(root) {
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

/// Reports pandas pipeline steps that run in an order that raises, from `xpd_rules::steps`.
fn push_pipeline_order(
    sink: &mut RustAnalyzerSink<'_>,
    file: File<'_>,
    parsed: &Parsed<'_>,
    catalog: &Catalog,
) {
    if !parsed.src.contains(".join(") {
        return;
    }
    let Some(root) = parsed.python_root() else {
        return;
    };
    let Some((pack, rules)) = active_pack_rules(catalog, "pandas") else {
        return;
    };
    if !(parsed.applicable_packs(catalog).iter()).any(|&at| catalog.packs[at].module == "pandas") {
        return;
    }
    for pipeline in steps::read_parsed(root) {
        for finding in pipeline.findings {
            if let Some(&rule) = rules.get(finding.rule.rule_name())
                && rule.runs_on(file.path)
            {
                sink.push_with_fix(
                    pack,
                    rule,
                    AnalyzerLocation {
                        lines: &[finding.line],
                        primary_span: Some(finding.span),
                    },
                    finding.message,
                    None,
                    rule.fix_plan.clone(),
                );
            }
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
    let Some(root) = parsed.python_root() else {
        return;
    };
    if let Some(&rule) = rules.get("default-only-subclass")
        && rule.runs_on(file.path)
    {
        for (line, primary_span, message) in bloat::default_only_subclass_findings(root) {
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
        for (line, primary_span, message) in bloat::staticmethod_namespace_class_findings(root) {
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
    settings: &Settings,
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
    let optimize_pass = if matches!(edits, Edits::Apply(_))
        && found
            .iter()
            .any(|item| item.fix.as_ref().is_some_and(|f| edits.includes(f.level())))
    {
        OptimizePass::Defer
    } else {
        OptimizePass::Run
    };
    let mut sink = RustAnalyzerSink::new(file, parsed, catalog, found);

    if optimize_pass == OptimizePass::Run {
        push_optimize(&mut sink, file, parsed, catalog, edits, &existing_by_line);
    }
    push_harden(&mut sink, file, parsed, catalog, edits, &existing_by_line);
    if src.contains("class ") {
        push_python_class_analyzers(&mut sink, file, parsed, catalog);
    }
    if language == SupportLang::Python {
        canonical_api::check(&mut sink, parsed, &settings.canonical_apis);
    }
    push_mock_echo(&mut sink, file, parsed, catalog);
    push_pipeline_order(&mut sink, file, parsed, catalog);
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
    sink.finish();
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
    let mut sink = RustAnalyzerSink::new(file, parsed, catalog, found);
    push_optimize(&mut sink, file, parsed, catalog, edits, &existing_by_line);
    sink.finish();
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
    if language == SupportLang::Python && crate::source::is_test(file.path) {
        return;
    }
    if let Some((pack, rules)) = active_pack_rules(catalog, "optimize") {
        let effects = parsed.python_root().map(CallEffects::of);
        let findings = effects.as_ref().map_or_else(
            || crate::optimize::check_file(language, parsed.root),
            |effects| optimize::findings(effects),
        );
        let mut used_names = effects
            .as_ref()
            .filter(|_| !findings.is_empty())
            .map(|effects| native::collect_identifiers(effects.root()))
            .unwrap_or_default();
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
                let fix = effects
                    .as_ref()
                    .and_then(|effects| {
                        native::optimize_fix(
                            finding.rule,
                            effects,
                            &finding.lines,
                            &finding.spans,
                            &mut used_names,
                        )
                    })
                    .filter(|draft| edits.includes(draft.level))
                    .and_then(|draft| parsed.checked_fix(draft, consent_of(pack, &rule.id)));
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

fn fix_disabled_test(language: SupportLang, src: &str, line: usize) -> Option<Draft> {
    let mut span = line_byte_range(src, line);
    if span.start == src.len() || line == 0 {
        return None;
    }
    span.end = src[span.end..]
        .find('\n')
        .map_or(src.len(), |i| span.end + i + 1);
    let line_text = &src[span.clone()];
    if matches!(
        language,
        SupportLang::JavaScript | SupportLang::TypeScript | SupportLang::Tsx
    ) {
        for (bad, good) in [
            ("test.skip(", "test("),
            ("it.skip(", "it("),
            ("describe.skip(", "describe("),
            ("test.only(", "test("),
            ("it.only(", "it("),
            ("describe.only(", "describe("),
            ("xit(", "it("),
            ("fit(", "it("),
            ("xdescribe(", "describe("),
            ("fdescribe(", "describe("),
        ] {
            if let Some(pos) = line_text.find(bad) {
                let start = span.start + pos;
                return Some(Draft::new(
                    Applicability::Unsafe,
                    [xpd_fix::edit::replace(start..start + bad.len(), good)],
                ));
            }
        }
    }
    if language == SupportLang::Rust && line_text.trim_start().starts_with("#[ignore") {
        return Some(Draft::new(
            Applicability::Unsafe,
            [xpd_fix::edit::delete(span)],
        ));
    }
    if language == SupportLang::Go
        && (line_text.contains(".Skip(")
            || line_text.contains(".SkipNow()")
            || line_text.contains(".Skipf("))
    {
        return Some(Draft::new(
            Applicability::Unsafe,
            [xpd_fix::edit::delete(span)],
        ));
    }
    None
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
        let findings = parsed.python_root().map_or_else(
            || crate::harden::check_file(file.path, language, parsed.root),
            |root| {
                harden::findings(root, crate::source::is_test(file.path))
                    .into_iter()
                    .map(|found| (found.rule, found.line, found.message.to_owned()))
                    .collect()
            },
        );
        for (rule_name, line, message) in findings {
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
                let fix = match rule_name {
                    "disabled-test" => fix_disabled_test(language, src, line),
                    "flaky-test-heuristic" => parsed
                        .python_root()
                        .and_then(|root| native::harden_python_flaky(root, line)),
                    _ => None,
                }
                .filter(|draft| edits.includes(draft.level))
                .and_then(|draft| parsed.checked_fix(draft, consent_of(pack, &rule.id)));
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
    parsed: &Parsed<'_>,
    applicable: &[&Pack],
    cache: &ScanCache<'_>,
    edits: Edits,
    mode: ReportMode,
) -> Calls {
    let installed = match (edits, mode, cache.package_checks) {
        (Edits::Report, ReportMode::Full, PackageCheckScope::All) => None,
        (Edits::Report, ReportMode::Full, PackageCheckScope::Installed(installed)) => {
            Some(installed)
        }
        _ => return Calls::default(),
    };
    if applicable.iter().any(|pack| {
        pack.module == "pandas"
            && installed.is_none_or(|dist| dist.version(&pack.module).is_some())
            && cache.catalog.active_package_checks(pack).any(|check| {
                check.id == "missing-bottleneck"
                    && check.when.only_where.is_some()
                    && installed.is_none_or(|dist| dist.version(&check.package).is_none())
            })
    }) && let Some(root) = parsed.python_root()
    {
        return Calls::find_parsed(path, cache.project.as_deref(), root);
    }
    Calls::default()
}

fn push_matched_found(
    found: &mut Vec<Found>,
    rule: &Rule,
    m: &NodeMatch<'_, StrDoc<SupportLang>>,
    parsed: &Parsed<'_>,
    mut issue: Issue,
    fix: Option<FileFix>,
    mode: ReportMode,
) {
    if rule.id.package() == "python" && rule.id.name() == "citation-outside-references" {
        found.extend(citation_findings(m, parsed.src, &issue, fix));
        return;
    }
    let mut fix_plan = (mode == ReportMode::Full)
        .then(|| rule.fix_plan.clone())
        .flatten();
    if matches!(
        fix_plan,
        Some(crate::fix_spec::FixPlanSpec::MigrateScopeRng)
    ) && parsed
        .python_node(m)
        .is_some_and(xpd_fix::rewrite::LegacyRandom::has_shared_seed)
    {
        fix_plan = None;
        issue.fix_plan = None;
    }
    found.push(Found {
        issue,
        range: m.range(),
        fix,
        fix_plan,
    });
}

struct PythonImportFacts<'s> {
    from_modules: HashSet<&'s str>,
    from_aliases: HashMap<&'s str, Vec<&'s str>>,
    module_bindings: HashMap<String, Vec<&'s str>>,
}

impl<'s> PythonImportFacts<'s> {
    fn aliases_from_module(&self, module: &str) -> &[&'s str] {
        self.from_aliases.get(module).map_or(&[], Vec::as_slice)
    }

    fn bindings_of(&self, module: &str) -> &[&'s str] {
        self.module_bindings.get(module).map_or(&[], Vec::as_slice)
    }
}

/// The source of one file as a fix sees it.
pub(super) struct Parsed<'s> {
    root: &'s Root,
    cells: Option<&'s CellOffsets>,
    /// What the compiled rules found, unless only ast-grep can read the file.
    detected: Option<&'s Detected>,
    view: &'s OnceCell<SyntaxView>,
    packs: OnceCell<Vec<usize>>,
    imported: OnceCell<Vec<String>>,
    import_facts: OnceCell<PythonImportFacts<'s>>,
    index: OnceCell<FileIndex<'s>>,
    plan_cache: OnceCell<FilePlanCache<'s>>,
    tokens: OnceCell<HashSet<&'s str>>,
    imports: OnceCell<Option<Vec<Import>>>,
    pub(super) src: &'s str,
    language: SupportLang,
    /// The number of syntax errors that tree-sitter finds in `src`.
    errors: usize,
    /// Whether `src` is valid Python, found out for the first fix that asks.
    python: OnceCell<bool>,
    /// How often `src` imports a name that it has imported already.
    repeats: OnceCell<usize>,
}

impl<'s> Parsed<'s> {
    fn new(
        src: &'s str,
        language: SupportLang,
        root: &'s Root,
        detected: Option<&'s Detected>,
        view: &'s OnceCell<SyntaxView>,
    ) -> Self {
        Self {
            root,
            cells: None,
            detected,
            view,
            packs: OnceCell::new(),
            imported: OnceCell::new(),
            import_facts: OnceCell::new(),
            index: OnceCell::new(),
            plan_cache: OnceCell::new(),
            tokens: OnceCell::new(),
            imports: OnceCell::new(),
            src,
            language,
            errors: syntax_errors(root),
            python: OnceCell::new(),
            repeats: OnceCell::new(),
        }
    }

    fn with_notebook(mut self, notebook: Option<&'s NotebookFile>) -> Self {
        if let Some(book) = notebook {
            self.cells = Some(book.cell_offsets());
            let _ = self.view.set(book.syntax_view());
        }
        self
    }

    fn imported_modules(&self) -> &[String] {
        if let Some(detected) = self.detected {
            return &detected.imported;
        }
        self.imported
            .get_or_init(|| crate::python_ast::imported_python_modules(self.root))
    }

    fn import_facts(&self) -> &PythonImportFacts<'s> {
        self.import_facts.get_or_init(|| {
            let mut from_modules = HashSet::new();
            let mut from_aliases: HashMap<&'s str, Vec<&'s str>> = HashMap::new();
            let mut module_bindings: HashMap<String, Vec<&'s str>> = HashMap::new();
            if self.language == SupportLang::Python && self.src.contains("import") {
                for node in self.root.root().dfs() {
                    match node.kind().as_ref() {
                        "import_statement" => {
                            for child in node.children() {
                                if child.kind() == "aliased_import"
                                    && let Some(name) = child.field("name")
                                    && let Some(alias) = child.field("alias")
                                {
                                    let entry = module_bindings
                                        .entry(self.src[name.range()].to_owned())
                                        .or_default();
                                    let alias_text = &self.src[alias.range()];
                                    if !entry.contains(&alias_text) {
                                        entry.push(alias_text);
                                    }
                                }
                            }
                        }
                        "import_from_statement" => {
                            if let Some(mod_node) = node.field("module_name") {
                                let mod_text = &self.src[mod_node.range()];
                                from_modules.insert(mod_text);
                                for item in node.field_children("name") {
                                    if item.kind() == "aliased_import"
                                        && let Some(name) = item.field("name")
                                        && let Some(alias) = item.field("alias")
                                    {
                                        let name_text = &self.src[name.range()];
                                        let alias_text = &self.src[alias.range()];
                                        let aliases = from_aliases.entry(mod_text).or_default();
                                        if !aliases.contains(&alias_text) {
                                            aliases.push(alias_text);
                                        }
                                        let key = format!("{mod_text}.{name_text}");
                                        let bindings = module_bindings.entry(key).or_default();
                                        if !bindings.contains(&alias_text) {
                                            bindings.push(alias_text);
                                        }
                                    } else {
                                        let name_text = &self.src[item.range()];
                                        let key = format!("{mod_text}.{name_text}");
                                        let bindings = module_bindings.entry(key).or_default();
                                        if !bindings.contains(&name_text) {
                                            bindings.push(name_text);
                                        }
                                    }
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            PythonImportFacts {
                from_modules,
                from_aliases,
                module_bindings,
            }
        })
    }

    fn has_from_import_of(&self, module: &str) -> bool {
        self.import_facts().from_modules.contains(module)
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

    /// What Ruff reads in the file. `None` when it is not Python.
    fn view(&self) -> Option<&'s SyntaxView> {
        (self.language == SupportLang::Python)
            .then(|| self.view.get_or_init(|| SyntaxView::parse(self.src)))
    }

    /// The top node of [`Parsed::view`].
    fn python_root(&self) -> Option<PyNode<'s>> {
        self.view().map(|view| view.root(self.src))
    }

    /// The fix that `draft` makes, or `None` when it deletes code without `consent`.
    fn checked_fix(&self, draft: Draft, consent: Consent<'_>) -> Option<FileFix> {
        let source = match (self.python_root(), self.cells) {
            (Some(root), Some(cells)) => FileSource::notebook(root, cells),
            (Some(root), None) => FileSource::python(root),
            (None, _) => FileSource::text(self.src),
        };
        FileFix::new(&source, draft, consent).ok()
    }

    /// The node of [`Parsed::view`] that is `node` in the tree-sitter tree.
    fn python_node(&self, node: &Node<'_>) -> Option<PyNode<'_>> {
        crate::syntax::same_node(self.python_root()?, node)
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
    /// with the parser of Ruff, so a file with a syntax error before the fixes gets no fix. The
    /// magic lines of a file that runs cell by cell do not count ([`parses_python_cells`]).
    /// tree-sitter recovers from errors that Python does not accept, so it is the check only for
    /// the other languages.
    /// A fix that renames an imported name to one the file imports already would import it
    /// twice, so Python code may not repeat more imports than it did.
    fn accepts(&self, after: &str, fixes: Option<&[&FileFix]>) -> bool {
        if self.language == SupportLang::Python {
            *self.python.get_or_init(|| parses_python_cells(self.src))
                && parses_python_cells(after)
                && (fixes.is_some_and(|group| !self.touches_imports(group))
                    || crate::syntax::repeated_imports_in_source(after)
                        <= *self.repeats.get_or_init(|| {
                            repeated_imports(self.python_root().expect("Python file"))
                        }))
        } else {
            syntax_errors(&parse_as(after, self.language)) <= self.errors
        }
    }

    fn touches_imports(&self, fixes: &[&FileFix]) -> bool {
        fixes.iter().any(|fix| {
            !fix.imports().is_empty()
                || fix.own_edits().iter().any(|edit| {
                    let range = range_of(edit);
                    text_of(edit).contains("import")
                        || self.src[range.clone()].contains("import")
                        || self.index().import_nodes.iter().any(|node| {
                            let statement = node.range();
                            statement.start <= range.end && range.start <= statement.end
                        })
                })
        })
    }

    /// Validate nonoverlapping edits together, bisecting each group that does not parse.
    fn validate<'f>(&self, fixes: impl Iterator<Item = &'f mut Option<FileFix>>) {
        let mut ordered: Vec<_> = fixes.filter(|slot| slot.is_some()).collect();
        if ordered.is_empty() {
            return;
        }
        if self.language == SupportLang::Python
            && !*self.python.get_or_init(|| parses_python_cells(self.src))
        {
            for slot in ordered {
                *slot = None;
            }
            return;
        }
        ordered.sort_by_key(|slot| {
            let first = range_of(&fix_in(slot.as_ref()).own_edits()[0]);
            (first.start, first.end)
        });
        let mut layers: Vec<Vec<&mut Option<FileFix>>> = Vec::new();
        for slot in ordered {
            let fix = fix_in(slot.as_ref());
            let fits = |layer: &&mut Vec<&mut Option<FileFix>>| {
                let layer: Batch<'_> = layer.iter().map(|prev| fix_in(prev.as_ref())).collect();
                layer.fits(fix)
            };
            match layers.iter_mut().find(fits) {
                Some(layer) => layer.push(slot),
                None => layers.push(vec![slot]),
            }
        }
        for (layer_id, mut layer) in layers.into_iter().enumerate() {
            if !self.validate_layer_by_statements(&mut layer, layer_id) {
                self.validate_group(&mut layer, Some(layer_id));
            }
        }
    }

    fn enclosing_validation_slice(&self, fix: &FileFix) -> Option<ValidationSlice<'s>> {
        if !fix.imports().is_empty() || self.errors != 0 || self.language != SupportLang::Python {
            return None;
        }
        if fix
            .own_edits()
            .iter()
            .any(|edit| text_of(edit).contains("__future__"))
        {
            return None;
        }
        let ranges = || fix.own_edits().iter().map(range_of);
        let min_start = ranges().map(|range| range.start).min()?;
        let max_end = ranges().map(|range| range.end).max()?;
        let bytes = self.src.as_bytes();
        for child in self.root.root().children() {
            let r = child.range();
            if r.start <= min_start && max_end <= r.end {
                if child.kind() == "future_import_statement" {
                    return None;
                }
                let class_node = if child.kind() == "class_definition" {
                    Some(child.clone())
                } else if child.kind() == "decorated_definition" {
                    child
                        .field("definition")
                        .filter(|def| def.kind() == "class_definition")
                } else {
                    None
                };
                if let Some(cls) = class_node
                    && let Some(body) = cls.field("body")
                    && body.kind() == "block"
                {
                    for member in body.children() {
                        let mr = member.range();
                        if mr.start <= min_start && max_end <= mr.end {
                            let mut line_start = mr.start;
                            while line_start > 0 && matches!(bytes[line_start - 1], b' ' | b'\t') {
                                line_start -= 1;
                            }
                            let indented_on_own_line = line_start > 0
                                && bytes[line_start - 1] == b'\n'
                                && line_start < mr.start;
                            let ends_at_eol = mr.end == self.src.len()
                                || matches!(bytes.get(mr.end), Some(b'\n' | b'\r'));
                            if indented_on_own_line
                                && ends_at_eol
                                && !self.src[line_start..mr.end].contains('\r')
                            {
                                return Some(ValidationSlice {
                                    range: line_start..mr.end,
                                    class_indent: Some(&self.src[line_start..mr.start]),
                                });
                            }
                            break;
                        }
                        if mr.start > min_start {
                            break;
                        }
                    }
                }
                let starts_at_bol = r.start == 0 || bytes.get(r.start - 1) == Some(&b'\n');
                let ends_at_eol =
                    r.end == self.src.len() || matches!(bytes.get(r.end), Some(b'\n' | b'\r'));
                return (starts_at_bol && ends_at_eol).then_some(ValidationSlice {
                    range: r,
                    class_indent: None,
                });
            }
            if r.start > min_start {
                break;
            }
        }
        None
    }

    fn apply_fixes_to_slice(
        &self,
        slice: &ValidationSlice<'s>,
        group: &[&FileFix],
    ) -> Option<String> {
        let mut edits: Vec<(Range<usize>, &str)> = group
            .iter()
            .flat_map(|fix| fix.own_edits())
            .map(|edit| (range_of(edit), text_of(edit)))
            .collect();
        edits.sort_by_key(|(range, _)| (range.start, range.end));
        if edits.windows(2).any(|pair| pair[0].0.end > pair[1].0.start) {
            return None;
        }
        let prefix = if slice.class_indent.is_some() {
            "class _:\n"
        } else {
            ""
        };
        let extra = prefix.len() + slice.class_indent.map_or(0, |ind| ind.len() + 7);
        let mut edited = String::with_capacity(slice.range.len() + extra);
        edited.push_str(prefix);
        edited.push_str(&self.src[slice.range.clone()]);
        let prefix_len = prefix.len();
        for (range, text) in edits.into_iter().rev() {
            let rel_start = prefix_len + range.start.checked_sub(slice.range.start)?;
            let rel_end = prefix_len + range.end.checked_sub(slice.range.start)?;
            edited.replace_range(rel_start..rel_end, text);
        }
        if let Some(indent) = slice.class_indent {
            edited.push('\n');
            edited.push_str(indent);
            edited.push_str("pass\n");
        }
        Some(edited)
    }

    fn validate_slice_group(
        &self,
        slice: &ValidationSlice<'s>,
        group: &mut [&mut Option<FileFix>],
    ) -> bool {
        let applied: Vec<_> = group.iter().map(|slot| fix_in(slot.as_ref())).collect();
        if self
            .apply_fixes_to_slice(slice, &applied)
            .is_some_and(|edited| parses_python_cells(&edited))
        {
            return true;
        }
        if let [slot] = group {
            **slot = None;
            return false;
        }
        let (first, second) = group.split_at_mut(group.len() / 2);
        let ok_a = self.validate_slice_group(slice, first);
        let ok_b = self.validate_slice_group(slice, second);
        ok_a && ok_b
    }

    fn validate_layer_by_statements(
        &self,
        layer: &mut [&mut Option<FileFix>],
        layer_id: usize,
    ) -> bool {
        if self.language != SupportLang::Python || self.errors != 0 || layer.is_empty() {
            return false;
        }
        let applied: Vec<_> = layer.iter().map(|slot| fix_in(slot.as_ref())).collect();
        if self.touches_imports(&applied) {
            return false;
        }
        let mut slices: Vec<ValidationSlice<'s>> = Vec::with_capacity(applied.len());
        for fix in &applied {
            let Some(slice) = self.enclosing_validation_slice(fix) else {
                return false;
            };
            slices.push(slice);
        }
        let mut unique_bytes = 0usize;
        let mut seen_starts: HashSet<usize> = HashSet::new();
        for slice in &slices {
            if seen_starts.insert(slice.range.start) {
                unique_bytes += slice.range.len();
            }
        }
        if unique_bytes * 2 >= self.src.len() {
            return false;
        }
        let mut by_stmt: Vec<(ValidationSlice<'s>, Vec<usize>)> = Vec::new();
        for (idx, slice) in slices.into_iter().enumerate() {
            if let Some(last) = by_stmt.last_mut()
                && last.0 == slice
            {
                last.1.push(idx);
            } else if let Some(existing) = by_stmt.iter_mut().find(|(s, _)| *s == slice) {
                existing.1.push(idx);
            } else {
                by_stmt.push((slice, vec![idx]));
            }
        }
        let mut all_valid = true;
        let mut slot_refs: Vec<Option<&mut Option<FileFix>>> =
            layer.iter_mut().map(|s| Some(&mut **s)).collect();
        for (slice, indices) in by_stmt {
            let mut stmt_slots: Vec<&mut Option<FileFix>> = indices
                .into_iter()
                .filter_map(|i| slot_refs[i].take())
                .collect();
            if !self.validate_slice_group(&slice, &mut stmt_slots) {
                all_valid = false;
            }
        }
        drop(slot_refs);
        if all_valid {
            let len = layer.len();
            for slot in layer.iter_mut() {
                if let Some(fix) = slot.as_mut() {
                    fix.set_layer(Layer { id: layer_id, len });
                }
            }
        }
        true
    }

    fn statement_slice_rejects(&self, fix: &FileFix) -> bool {
        let Some(slice) = self.enclosing_validation_slice(fix) else {
            return false;
        };
        if slice.range.len() * 2 >= self.src.len() {
            return false;
        }
        self.apply_fixes_to_slice(&slice, &[fix])
            .is_some_and(|edited| !parses_python_cells(&edited))
    }

    fn validate_group(&self, group: &mut [&mut Option<FileFix>], whole_layer: Option<usize>) {
        let applied: Vec<_> = group.iter().map(|slot| fix_in(slot.as_ref())).collect();
        if self.accepts(&batch_of(&applied).apply(self.src), Some(&applied)) {
            if let Some(layer_id) = whole_layer {
                let len = group.len();
                for slot in group.iter_mut() {
                    if let Some(fix) = slot.as_mut() {
                        fix.set_layer(Layer { id: layer_id, len });
                    }
                }
            }
            return;
        }
        if let [slot] = group {
            **slot = None;
            return;
        }
        if whole_layer.is_some() && self.language == SupportLang::Python && self.errors == 0 {
            let mut dropped_any = false;
            for slot in group.iter_mut() {
                if let Some(fix) = slot.as_ref()
                    && self.statement_slice_rejects(fix)
                {
                    **slot = None;
                    dropped_any = true;
                }
            }
            if dropped_any {
                let mut surviving: Vec<&mut Option<FileFix>> = group
                    .iter_mut()
                    .filter(|slot| slot.is_some())
                    .map(|slot| &mut **slot)
                    .collect();
                if !surviving.is_empty() {
                    self.validate_group(&mut surviving, None);
                }
                return;
            }
        }
        let (first, second) = group.split_at_mut(group.len() / 2);
        self.validate_group(first, None);
        self.validate_group(second, None);
    }
}

#[derive(PartialEq, Eq)]
struct ValidationSlice<'s> {
    range: Range<usize>,
    class_indent: Option<&'s str>,
}

fn batch_of<'f>(fixes: &[&'f FileFix]) -> Batch<'f> {
    fixes.iter().copied().collect()
}

fn fix_in(slot: Option<&FileFix>) -> &FileFix {
    slot.expect("validation groups contain edits")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::Style;
    use serde_json::json;

    /// The source and the number of fixes of `fix_source` for a file `name` that holds `disk`.
    fn fixed(name: &str, disk: &str, source: &str) -> (String, usize) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name);
        fs::write(&path, disk).unwrap();
        let catalog = Catalog::load(None, None, Style::Default).unwrap();
        let file = File {
            path: Path::new(name),
            disk: Some(&path),
        };
        let fixed = fix_source(
            dir.path(),
            file,
            source.to_owned(),
            &catalog,
            Applicability::Unsafe,
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), disk);
        let Fixed::Converged { source, count } = fixed else {
            panic!("expected a converged fix: {fixed:?}");
        };
        (source, count)
    }

    #[test]
    fn fix_source_keeps_notebook_fixes_inside_their_cells() {
        let cells = [
            "import numpy as np\na = np.ones(3)",
            "d = np.log(",
            "1 + a)",
            "e = np.log(1 + a)",
        ];
        let book = json!({
            "nbformat": 4,
            "nbformat_minor": 5,
            "metadata": {},
            "cells": cells.map(|cell| json!({
                "cell_type": "code",
                "metadata": {},
                "execution_count": null,
                "outputs": [],
                "source": cell,
            })),
        })
        .to_string();
        let source = format!("{}\n", cells.join("\n"));

        assert_eq!(
            fixed("book.ipynb", &book, &source),
            (
                "import numpy as np\na = np.ones(3)\nd = np.log(\n1 + a)\ne = np.log1p(a)\n"
                    .to_owned(),
                1
            )
        );
        assert_eq!(
            fixed("script.py", &source, &source),
            (
                "import numpy as np\na = np.ones(3)\nd = np.log1p(a)\ne = np.log1p(a)\n".to_owned(),
                2
            ),
            "the edit that the notebook rejects spans two cells"
        );
    }
}
