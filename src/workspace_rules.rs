//! Stage B cached workspace-level rule pass for `xpd check` (`untangle/*`).
//!
//! Runs after per-file scanning when the target includes a directory and at least one workspace
//! rule is active in the catalog. Stores per-file facts and corpus-level results under
//! `$XDG_CACHE_HOME/xpd/workspace-facts-v14/`, keyed by the xpd build
//! (`check_cache::append_binary_stamp`) so a rebuilt binary never reads facts from older code.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::RwLock;

use anyhow::Result;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::catalog::Catalog;
use crate::category::RuleCategory;
use crate::check_cache::{
    MAX_CACHE_BYTES, append_binary_stamp, atomic_write, cache_disabled, mark_used, trim_cache,
};
use crate::embed::cache_folder;
use crate::fix_safety::Applicability;
use crate::pack::{EMBEDDED_RULES_DIGEST, Pack};
use crate::repo_tree::gix_source::{Listing, walked_repo_files};
use crate::repo_tree::{self, Tree};
use crate::report::{Issue, Position, RelatedLocation};
use crate::rule::Rule;
use crate::rule_id::RuleId;
use crate::settings::UntangleSettings;
use crate::severity::Severity;
use crate::source;
use crate::suppression::FileSuppressions;
use crate::untangle::{self, WorkspaceFileFacts};
use crate::zones::{is_generated_content, is_minified_js};

const CACHE_SUBDIR: &str = "workspace-facts-v15";
const MAX_FACT_ENTRIES: usize = 8192;

/// Output of the Stage B workspace pass: emitted issues and suppression directive lines consumed.
#[derive(Debug, Default)]
pub(crate) struct WorkspacePass {
    pub(crate) issues: Vec<Issue>,
    pub(crate) consumed_suppressions: HashMap<PathBuf, HashSet<usize>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedWorkspaceIssue {
    id: RuleId,
    category: RuleCategory,
    file: PathBuf,
    position: Option<Position>,
    #[serde(default)]
    primary_span: Option<std::ops::Range<usize>>,
    severity: Severity,
    message: String,
    #[serde(default)]
    fix: Option<Applicability>,
    #[serde(default)]
    fix_plan: Option<crate::fix_spec::FixPlanKind>,
    help: Option<String>,
    related: Vec<RelatedLocation>,
    #[serde(default)]
    symbol: Option<String>,
}

impl From<&Issue> for CachedWorkspaceIssue {
    fn from(issue: &Issue) -> Self {
        Self {
            id: issue.id.clone(),
            category: issue.category,
            file: issue.file.clone(),
            position: issue.position,
            primary_span: issue.primary_span.clone(),
            severity: issue.severity,
            message: issue.message.clone(),
            fix: issue.fix,
            fix_plan: issue.fix_plan,
            help: issue.help.clone(),
            related: issue.related.clone(),
            symbol: issue.symbol.clone(),
        }
    }
}

impl From<CachedWorkspaceIssue> for Issue {
    fn from(cached: CachedWorkspaceIssue) -> Self {
        Self {
            id: cached.id,
            category: cached.category,
            file: cached.file,
            position: cached.position,
            primary_span: cached.primary_span,
            severity: cached.severity,
            message: cached.message,
            fix: cached.fix,
            fix_plan: cached.fix_plan,
            help: cached.help,
            related: cached.related,
            symbol: cached.symbol,
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct StoredCorpusCache {
    rules_fingerprint: String,
    corpus_key: String,
    corpus_issues: Vec<CachedWorkspaceIssue>,
    consumed_suppressions: Vec<(PathBuf, Vec<usize>)>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct StoredFactsCache {
    rules_fingerprint: String,
    file_facts: HashMap<String, WorkspaceFileFacts>,
}

/// Whether the catalog has any active `untangle/*` rules.
pub(crate) fn has_active_rules(catalog: &Catalog) -> bool {
    active_untangle_rules(catalog).is_some()
}

fn active_untangle_rules(catalog: &Catalog) -> Option<(&crate::pack::Pack, HashMap<&str, &Rule>)> {
    let pack = catalog.packs.iter().find(|p| p.module == "untangle")?;
    let rules: HashMap<&str, &Rule> = catalog
        .active_rules(pack)
        .map(|rule| (rule.id.name(), rule))
        .collect();
    (!rules.is_empty()).then_some((pack.as_ref(), rules))
}

fn file_fact_key(shown: &str, text: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(shown.as_bytes());
    hasher.update([0]);
    hasher.update(text.as_bytes());
    faster_hex::hex_string(&hasher.finalize())
}

fn compute_rules_fingerprint(
    catalog: &Catalog,
    rules: &HashMap<&str, &Rule>,
    untangle_settings: &UntangleSettings,
) -> String {
    let mut names: Vec<&str> = rules.keys().copied().collect();
    names.sort_unstable();
    let mut allowed: Vec<String> = untangle_settings
        .allowed_duplicates
        .iter()
        .map(|entry| {
            let names: Vec<&str> = entry.names.iter().map(String::as_str).collect();
            format!("{}={}", names.join("+"), entry.reason)
        })
        .collect();
    allowed.sort_unstable();
    let mut raw = format!(
        "v={}\0d={}\0style={:?}\0rules={}\0allowed={}\0preferred={}\0",
        env!("CARGO_PKG_VERSION"),
        EMBEDDED_RULES_DIGEST,
        catalog.style,
        names.join(","),
        allowed.join(";"),
        untangle_settings.preferred_helpers.join(",")
    );
    append_binary_stamp(&mut raw);
    crate::fix_plan::plan::sha256_hex(raw.as_bytes())
}

fn compute_corpus_key(
    rules_fp: &str,
    entries: &[WorkspaceEntry<'_>],
    root: &Path,
    top: &Path,
    defaults: untangle::DefaultArgsMode,
) -> Result<String> {
    let mut sorted: Vec<_> = entries
        .iter()
        .map(|entry| (entry.shown.as_str(), entry.key.as_str()))
        .collect();
    sorted.sort_unstable();
    let mut hasher = Sha256::new();
    hasher.update(rules_fp.as_bytes());
    hasher.update([0]);
    if defaults == untangle::DefaultArgsMode::Include && !cache_disabled() {
        for path in crate::index::expand_index_paths(&crate::index::discover_sidecar_paths())? {
            hasher.update(Sha256::digest(fs::read(path)?));
        }
    }
    if !cache_disabled() {
        let surveyed: HashSet<_> = entries.iter().map(|entry| root.join(entry.path)).collect();
        let mut files: HashSet<_> = walked_repo_files(top)
            .into_iter()
            .filter(|path| !surveyed.contains(path))
            .filter(|path| {
                xpd_graph::names_code_from_outside(path)
                    || xpd_lang_treesitter::backend_for_path(path).is_some()
                    || path.ends_with("go.mod")
                    || path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|name| {
                            name == "package.json"
                                || name == "Cargo.toml"
                                || ((name.starts_with("tsconfig") || name.starts_with("jsconfig"))
                                    && path
                                        .extension()
                                        .is_some_and(|ext| ext.eq_ignore_ascii_case("json")))
                        })
            })
            .collect();
        let mut directories = HashSet::new();
        for path in &surveyed {
            for dir in path.ancestors().skip(1) {
                if !dir.starts_with(top) || !directories.insert(dir) {
                    break;
                }
                for name in ["pyproject.toml", "setup.cfg", "setup.py"] {
                    let manifest = dir.join(name);
                    if !surveyed.contains(&manifest) && manifest.is_file() {
                        files.insert(manifest);
                    }
                }
            }
        }
        let mut outside: Vec<_> = files
            .into_par_iter()
            .filter_map(|path| {
                let relative = path.strip_prefix(top).ok()?.to_str()?.replace('\\', "/");
                let mut digest = Sha256::new();
                let mut file = BufReader::new(fs::File::open(&path).ok()?);
                loop {
                    let bytes = file.fill_buf().ok()?;
                    if bytes.is_empty() {
                        break;
                    }
                    digest.update(bytes);
                    let count = bytes.len();
                    file.consume(count);
                }
                let hash = digest.finalize();
                Some((relative, hash))
            })
            .collect();
        outside.sort_unstable();
        for (path, hash) in outside {
            hasher.update(path.as_bytes());
            hasher.update([0]);
            hasher.update(hash);
        }
    }
    for (shown, key) in sorted {
        hasher.update(shown.as_bytes());
        hasher.update([0]);
        hasher.update(key.as_bytes());
        hasher.update([0]);
    }
    Ok(faster_hex::hex_string(&hasher.finalize()))
}

/// One non-generated source file participating in Stage B workspace evaluation.
struct WorkspaceEntry<'a> {
    shown: String,
    path: &'a PathBuf,
    text: &'a str,
    notebook_json: Option<String>,
    key: String,
}

/// Runs Stage B workspace rules over the already-collected `files` and `sources`.
/// When `paths` contains only explicit files (no directory), evaluates file-local rules
/// (`default-argument` and `duplicate-definition`) without scanning the repository graph.
pub(crate) fn run(
    root: &Path,
    paths: &[PathBuf],
    catalog: &Catalog,
    files: &[PathBuf],
    sources: &[Option<String>],
    untangle_settings: &UntangleSettings,
) -> Result<WorkspacePass> {
    if files.is_empty() {
        return Ok(WorkspacePass::default());
    }
    let Some((pack, active_rules)) = active_untangle_rules(catalog) else {
        return Ok(WorkspacePass::default());
    };
    let has_dir = paths.iter().any(|path| root.join(path).is_dir());
    let (entries, by_shown) = collect_workspace_entries(root, files, sources);
    if entries.is_empty() {
        return Ok(WorkspacePass::default());
    }
    if !has_dir {
        let top = resolve_repo_top(root, &paths[0]);
        let tree = Tree {
            top: top.as_deref(),
            shown_from: None,
        };
        let listing = Listing::of(&[], tree, top.as_deref());
        return run_file_local_entries(
            root,
            &listing,
            pack,
            catalog,
            &active_rules,
            files,
            sources,
            &entries,
            &by_shown,
            untangle_settings,
        );
    }
    let rules_fp = compute_rules_fingerprint(catalog, &active_rules, untangle_settings);
    let defaults_mode = if active_rules.contains_key("default-argument") {
        untangle::DefaultArgsMode::Include
    } else {
        untangle::DefaultArgsMode::Skip
    };
    let top = resolve_repo_top(root, &paths[0]);
    let corpus_key = compute_corpus_key(
        &rules_fp,
        &entries,
        root,
        top.as_deref().unwrap_or(root),
        defaults_mode,
    )?;
    let cache_paths = workspace_cache_paths(root);

    if let Some((corpus_path, facts_path)) = cache_paths.as_ref()
        && let Some(hit) = load_corpus_cache(corpus_path, &rules_fp, &corpus_key)
    {
        mark_used(corpus_path);
        mark_used(facts_path);
        return Ok(workspace_pass_from_cache(hit));
    }

    let tree = Tree {
        top: top.as_deref(),
        shown_from: None,
    };
    let resolved_paths: Vec<PathBuf> = paths.iter().map(|path| root.join(path)).collect();
    let listing = Listing::of(&resolved_paths, tree, top.as_deref());

    let mut stored_facts = cache_paths
        .as_ref()
        .map(|(_, facts)| load_facts_cache(facts, &rules_fp));
    let (all_facts, facts_dirty) =
        resolve_workspace_facts(root, &entries, tree, &listing, stored_facts.as_mut());
    let diagnostics = untangle::evaluate_workspace_graph(
        all_facts,
        tree,
        &listing,
        defaults_mode,
        untangle_settings,
    )?;
    let issue_ctx = WorkspaceIssueCtx {
        root,
        pack,
        catalog,
        active_rules: &active_rules,
        files,
        sources,
        by_shown: &by_shown,
    };
    let (mut issues, consumed_suppressions) = build_workspace_issues(&issue_ctx, diagnostics);
    sort_workspace_issues(&mut issues);

    if let Some((corpus_path, facts_path)) = cache_paths.as_ref() {
        save_workspace_cache(
            corpus_path,
            facts_path,
            rules_fp,
            corpus_key,
            &issues,
            &consumed_suppressions,
            stored_facts.as_ref().filter(|_| facts_dirty),
        );
    }

    Ok(WorkspacePass {
        issues,
        consumed_suppressions,
    })
}

/// The top of the repository that holds `first`, a path below `root`. Outside a repository the
/// top is `root`, or `first` when it is a folder outside `root`.
fn resolve_repo_top(root: &Path, first: &Path) -> Option<PathBuf> {
    let target = root.join(first);
    repo_tree::git_repository(&target).or_else(|| {
        let base = if target.is_dir() && !target.starts_with(root) {
            target
        } else {
            root.to_path_buf()
        };
        fs::canonicalize(&base).ok().or(Some(base))
    })
}

fn sort_workspace_issues(issues: &mut [Issue]) {
    issues.sort_by(|a, b| {
        a.file
            .cmp(&b.file)
            .then_with(|| a.position.cmp(&b.position))
            .then_with(|| a.id.to_string().cmp(&b.id.to_string()))
    });
}

fn save_workspace_cache(
    corpus_path: &Path,
    facts_path: &Path,
    rules_fingerprint: String,
    corpus_key: String,
    issues: &[Issue],
    consumed_suppressions: &HashMap<PathBuf, HashSet<usize>>,
    dirty_facts: Option<&StoredFactsCache>,
) {
    let mut consumed_vec: BTreeMap<PathBuf, Vec<usize>> = BTreeMap::new();
    for (file, lines) in consumed_suppressions {
        let mut sorted: Vec<usize> = lines.iter().copied().collect();
        sorted.sort_unstable();
        consumed_vec.insert(file.clone(), sorted);
    }
    let corpus_cache = StoredCorpusCache {
        rules_fingerprint,
        corpus_key,
        corpus_issues: issues.iter().map(CachedWorkspaceIssue::from).collect(),
        consumed_suppressions: consumed_vec.into_iter().collect(),
    };
    if let Ok(bytes) = serde_json::to_vec(&corpus_cache) {
        atomic_write(corpus_path, &bytes);
    }
    if let Some(stored_facts) = dirty_facts
        && let Ok(bytes) = serde_json::to_vec(stored_facts)
    {
        atomic_write(facts_path, &bytes);
        if let Ok(base) = cache_folder() {
            trim_cache(&base, MAX_CACHE_BYTES);
        }
    }
}

/// Reusable in-memory workspace state (filesystem listing + parsed file facts) shared across
/// repeated Stage B passes on the same project root.
#[derive(Debug)]
pub(crate) struct InMemoryWorkspaceSession {
    root: PathBuf,
    listing: Listing,
    facts: RwLock<StoredFactsCache>,
}

impl InMemoryWorkspaceSession {
    /// Builds a reusable in-memory Stage B session for `root`.
    pub(crate) fn new(root: &Path) -> Self {
        let tree = Tree {
            top: None,
            shown_from: Some(root),
        };
        let resolved_paths = vec![root.to_path_buf()];
        let listing = Listing::of(&resolved_paths, tree, None);
        Self {
            root: root.to_path_buf(),
            listing,
            facts: RwLock::new(StoredFactsCache::default()),
        }
    }

    /// Evaluates Stage B workspace rules in memory, reusing cached `WorkspaceFileFacts` for
    /// unchanged files and the cached filesystem listing.
    pub(crate) fn run(
        &self,
        catalog: &Catalog,
        files: &[PathBuf],
        sources: &[Option<String>],
        scope: untangle::WorkspaceScope,
        untangle_settings: &UntangleSettings,
    ) -> Result<WorkspacePass> {
        if files.is_empty() {
            return Ok(WorkspacePass::default());
        }
        let Some((pack, active_rules)) = active_untangle_rules(catalog) else {
            return Ok(WorkspacePass::default());
        };
        let (entries, by_shown) = collect_workspace_entries(&self.root, files, sources);
        if entries.is_empty() {
            return Ok(WorkspacePass::default());
        }
        if scope == untangle::WorkspaceScope::FilesOnly {
            if !active_rules.contains_key("default-argument")
                && !active_rules.contains_key("duplicate-definition")
                && !active_rules.contains_key("inline-project-helper")
                && !active_rules.contains_key("inline-exported-expression")
            {
                return Ok(WorkspacePass::default());
            }
            return run_file_local_entries(
                &self.root,
                &self.listing,
                pack,
                catalog,
                &active_rules,
                files,
                sources,
                &entries,
                &by_shown,
                untangle_settings,
            );
        }
        let tree = Tree {
            top: None,
            shown_from: Some(&self.root),
        };
        let all_facts =
            resolve_workspace_facts_shared(&self.root, &entries, tree, &self.listing, &self.facts);
        let defaults_mode = if active_rules.contains_key("default-argument") {
            untangle::DefaultArgsMode::Include
        } else {
            untangle::DefaultArgsMode::Skip
        };
        let diagnostics = untangle::evaluate_workspace_graph(
            all_facts,
            tree,
            &self.listing,
            defaults_mode,
            untangle_settings,
        )?;
        let issue_ctx = WorkspaceIssueCtx {
            root: &self.root,
            pack,
            catalog,
            active_rules: &active_rules,
            files,
            sources,
            by_shown: &by_shown,
        };
        let (mut issues, consumed_suppressions) = build_workspace_issues(&issue_ctx, diagnostics);
        sort_workspace_issues(&mut issues);
        Ok(WorkspacePass {
            issues,
            consumed_suppressions,
        })
    }
}

/// Evaluates Stage B workspace rules purely in memory relative to `root` (without disk cache or
/// walking up to a parent Git root). Used by workspace codemods and `verify-fixes`.
pub(crate) fn run_in_memory(
    root: &Path,
    catalog: &Catalog,
    files: &[PathBuf],
    sources: &[Option<String>],
    scope: untangle::WorkspaceScope,
    untangle_settings: &UntangleSettings,
) -> Result<WorkspacePass> {
    InMemoryWorkspaceSession::new(root).run(catalog, files, sources, scope, untangle_settings)
}

#[expect(
    clippy::too_many_arguments,
    reason = "mirrors WorkspaceIssueCtx fields alongside collected entries"
)]
fn run_file_local_entries(
    root: &Path,
    listing: &Listing,
    pack: &Pack,
    catalog: &Catalog,
    active_rules: &HashMap<&str, &Rule>,
    files: &[PathBuf],
    sources: &[Option<String>],
    entries: &[WorkspaceEntry<'_>],
    by_shown: &HashMap<String, usize>,
    untangle_settings: &UntangleSettings,
) -> Result<WorkspacePass> {
    let defaults_mode = if active_rules.contains_key("default-argument") {
        untangle::DefaultArgsMode::Include
    } else {
        untangle::DefaultArgsMode::Skip
    };
    let local_inputs: Vec<(String, PathBuf, ast_grep_language::SupportLang, &str)> = entries
        .iter()
        .map(|entry| {
            let disk = root.join(entry.path);
            let absolute = fs::canonicalize(&disk)
                .or_else(|_| std::path::absolute(&disk))
                .unwrap_or(disk);
            (
                entry.shown.clone(),
                absolute,
                source::language_of(entry.path),
                entry.text,
            )
        })
        .collect();
    let diagnostics = if active_rules.contains_key("default-argument")
        || active_rules.contains_key("duplicate-definition")
        || active_rules.contains_key("inline-project-helper")
        || active_rules.contains_key("inline-exported-expression")
    {
        untangle::evaluate_file_local(&local_inputs, listing, defaults_mode, untangle_settings)?
    } else {
        Vec::new()
    };
    let issue_ctx = WorkspaceIssueCtx {
        root,
        pack,
        catalog,
        active_rules,
        files,
        sources,
        by_shown,
    };
    let (mut issues, mut consumed_suppressions) = build_workspace_issues(&issue_ctx, diagnostics);
    let active_names: Vec<&str> = active_rules.keys().copied().collect();
    for entry in entries {
        if !entry.text.contains("ast-grep-ignore") {
            continue;
        }
        let sup = FileSuppressions::parse(entry.text, source::language_of(entry.path));
        let deferred_lines = sup.cross_file_untangle_lines(&active_names);
        if !deferred_lines.is_empty() {
            consumed_suppressions
                .entry(entry.path.clone())
                .or_default()
                .extend(deferred_lines);
        }
    }
    sort_workspace_issues(&mut issues);
    Ok(WorkspacePass {
        issues,
        consumed_suppressions,
    })
}

fn collect_workspace_entries<'a>(
    root: &Path,
    files: &'a [PathBuf],
    sources: &'a [Option<String>],
) -> (Vec<WorkspaceEntry<'a>>, HashMap<String, usize>) {
    let canonical_root = fs::canonicalize(root).ok();
    let raw: Vec<(usize, WorkspaceEntry<'a>)> = files
        .par_iter()
        .zip(sources.par_iter())
        .enumerate()
        .filter_map(|(idx, (path, source_opt))| {
            let text = source_opt.as_deref()?;
            if is_generated_content(path, text) || is_minified_js(path, text) {
                return None;
            }
            let rel = path
                .strip_prefix(root)
                .ok()
                .or_else(|| {
                    canonical_root
                        .as_deref()
                        .and_then(|canon| path.strip_prefix(canon).ok())
                })
                .unwrap_or(path);
            let raw_shown = rel.to_string_lossy().replace('\\', "/");
            let shown = raw_shown
                .strip_prefix("./")
                .unwrap_or(&raw_shown)
                .to_owned();
            let raw = source::is_notebook(path)
                .then(|| fs::read_to_string(root.join(path)).ok())
                .flatten();
            let key = file_fact_key(&shown, raw.as_deref().unwrap_or(text));
            Some((
                idx,
                WorkspaceEntry {
                    shown,
                    path,
                    text,
                    notebook_json: raw,
                    key,
                },
            ))
        })
        .collect();
    let mut entries = Vec::with_capacity(raw.len());
    let mut by_shown = HashMap::with_capacity(raw.len());
    for (idx, entry) in raw {
        by_shown.insert(entry.shown.clone(), idx);
        entries.push(entry);
    }
    (entries, by_shown)
}

fn workspace_cache_paths(root: &Path) -> Option<(PathBuf, PathBuf)> {
    if cache_disabled() {
        return None;
    }
    cache_folder().ok().map(|base| {
        let canonical = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        let project_key =
            crate::fix_plan::plan::sha256_hex(canonical.as_os_str().as_encoded_bytes());
        let dir = base.join(CACHE_SUBDIR);
        (
            dir.join(format!("{project_key}.corpus.json")),
            dir.join(format!("{project_key}.facts.json")),
        )
    })
}

fn load_corpus_cache(path: &Path, rules_fp: &str, corpus_key: &str) -> Option<StoredCorpusCache> {
    let bytes = fs::read(path).ok()?;
    let stored = serde_json::from_slice::<StoredCorpusCache>(&bytes).ok()?;
    (stored.rules_fingerprint == rules_fp && stored.corpus_key == corpus_key).then_some(stored)
}

fn load_facts_cache(path: &Path, rules_fp: &str) -> StoredFactsCache {
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<StoredFactsCache>(&bytes).ok())
        .filter(|cache| cache.rules_fingerprint == rules_fp)
        .unwrap_or_else(|| StoredFactsCache {
            rules_fingerprint: rules_fp.to_owned(),
            ..StoredFactsCache::default()
        })
}

fn extract_workspace_facts_misses(
    root: &Path,
    misses: &[(usize, &WorkspaceEntry<'_>)],
    tree: Tree<'_>,
    listing: &Listing,
) -> Vec<(usize, String, WorkspaceFileFacts)> {
    crate::scan::par_map_lpt(
        misses,
        |(_, entry)| entry.text.len(),
        |&(slot, entry)| {
            let disk = root.join(entry.path);
            let absolute = fs::canonicalize(&disk)
                .or_else(|_| std::path::absolute(&disk))
                .unwrap_or(disk);
            let facts = untangle::extract_workspace_file(
                entry.shown.clone(),
                absolute,
                source::language_of(entry.path),
                entry.text,
                entry.notebook_json.as_deref(),
                tree,
                listing,
            );
            (slot, entry.key.clone(), facts)
        },
    )
}

fn resolve_workspace_facts_shared(
    root: &Path,
    entries: &[WorkspaceEntry<'_>],
    tree: Tree<'_>,
    listing: &Listing,
    stored: &RwLock<StoredFactsCache>,
) -> Vec<WorkspaceFileFacts> {
    let mut facts_slots: Vec<Option<WorkspaceFileFacts>> = vec![None; entries.len()];
    let mut misses: Vec<(usize, &WorkspaceEntry<'_>)> = Vec::new();
    {
        let guard = stored.read().expect("workspace facts read lock");
        for (slot, entry) in entries.iter().enumerate() {
            if let Some(hit) = guard.file_facts.get(&entry.key) {
                facts_slots[slot] = Some(hit.clone());
            } else {
                misses.push((slot, entry));
            }
        }
    }
    if !misses.is_empty() {
        let computed = extract_workspace_facts_misses(root, &misses, tree, listing);
        let mut guard = stored.write().expect("workspace facts write lock");
        if guard.file_facts.len() + computed.len() > MAX_FACT_ENTRIES {
            guard.file_facts.clear();
        }
        for (slot, key, facts) in computed {
            guard.file_facts.insert(key, facts.clone());
            facts_slots[slot] = Some(facts);
        }
    }
    facts_slots.into_iter().flatten().collect()
}

fn resolve_workspace_facts(
    root: &Path,
    entries: &[WorkspaceEntry<'_>],
    tree: Tree<'_>,
    listing: &Listing,
    mut stored: Option<&mut StoredFactsCache>,
) -> (Vec<WorkspaceFileFacts>, bool) {
    let mut facts_slots: Vec<Option<WorkspaceFileFacts>> = vec![None; entries.len()];
    let mut misses: Vec<(usize, &WorkspaceEntry<'_>)> = Vec::new();
    for (slot, entry) in entries.iter().enumerate() {
        if let Some(hit) = stored
            .as_deref()
            .and_then(|cache| cache.file_facts.get(&entry.key))
        {
            facts_slots[slot] = Some(hit.clone());
        } else {
            misses.push((slot, entry));
        }
    }
    let dirty = !misses.is_empty();
    if dirty {
        let computed = extract_workspace_facts_misses(root, &misses, tree, listing);
        if let Some(cache) = stored.as_deref_mut()
            && cache.file_facts.len() + computed.len() > MAX_FACT_ENTRIES
        {
            cache.file_facts.clear();
        }
        for (slot, key, facts) in computed {
            if let Some(cache) = stored.as_deref_mut() {
                cache.file_facts.insert(key, facts.clone());
            }
            facts_slots[slot] = Some(facts);
        }
    }
    (facts_slots.into_iter().flatten().collect(), dirty)
}

struct WorkspaceIssueCtx<'a> {
    root: &'a Path,
    pack: &'a Pack,
    catalog: &'a Catalog,
    active_rules: &'a HashMap<&'a str, &'a Rule>,
    files: &'a [PathBuf],
    sources: &'a [Option<String>],
    by_shown: &'a HashMap<String, usize>,
}

fn workspace_pass_from_cache(hit: StoredCorpusCache) -> WorkspacePass {
    WorkspacePass {
        issues: hit.corpus_issues.into_iter().map(Issue::from).collect(),
        consumed_suppressions: hit
            .consumed_suppressions
            .into_iter()
            .map(|(path, lines)| (path, lines.into_iter().collect()))
            .collect(),
    }
}

type KeptDiagnostic<'a> = (
    &'a Rule,
    usize,
    Option<usize>,
    untangle::WorkspaceDiagnostic,
);

fn filter_unsuppressed_diagnostics<'a>(
    ctx: &WorkspaceIssueCtx<'a>,
    diagnostics: Vec<untangle::WorkspaceDiagnostic>,
) -> (Vec<KeptDiagnostic<'a>>, HashMap<PathBuf, HashSet<usize>>) {
    let mut suppressions_cache: HashMap<usize, FileSuppressions> = HashMap::new();
    let mut consumed_suppressions: HashMap<PathBuf, HashSet<usize>> = HashMap::new();
    let mut kept = Vec::new();
    for diagnostic in diagnostics {
        let Some(&rule) = ctx.active_rules.get(diagnostic.rule) else {
            continue;
        };
        let Some((primary_shown, primary_line)) = diagnostic.places.first() else {
            continue;
        };
        let Some(&file_idx) = ctx.by_shown.get(primary_shown.as_str()) else {
            continue;
        };
        let mut suppressed = false;
        for (place_shown, place_line) in &diagnostic.places {
            let Some(&place_idx) = ctx.by_shown.get(place_shown.as_str()) else {
                continue;
            };
            let place_path = &ctx.files[place_idx];
            if let Some(text) = ctx.sources[place_idx].as_deref()
                && text.contains("ast-grep-ignore")
            {
                let sup = suppressions_cache.entry(place_idx).or_insert_with(|| {
                    FileSuppressions::parse(text, source::language_of(place_path))
                });
                let matched_line = match place_line {
                    Some(line) => sup
                        .matching_directive_line(*line, &rule.id)
                        .or_else(|| sup.matching_file_directive_line(&rule.id)),
                    None => sup.matching_file_directive_line(&rule.id),
                };
                if let Some(dir_line) = matched_line {
                    consumed_suppressions
                        .entry(place_path.clone())
                        .or_default()
                        .insert(dir_line);
                    suppressed = true;
                }
            }
        }
        if suppressed {
            continue;
        }
        kept.push((rule, file_idx, *primary_line, diagnostic));
    }
    (kept, consumed_suppressions)
}

fn build_workspace_issues(
    ctx: &WorkspaceIssueCtx<'_>,
    diagnostics: Vec<untangle::WorkspaceDiagnostic>,
) -> (Vec<Issue>, HashMap<PathBuf, HashSet<usize>>) {
    let (kept, consumed_suppressions) = filter_unsuppressed_diagnostics(ctx, diagnostics);

    let mut check_slots: Vec<Option<usize>> = vec![None; kept.len()];
    let mut checks: Vec<crate::codemod::untangle_fixes::FeasibilityCheck<'_>> = Vec::new();
    for (idx, (rule, file_idx, _, diagnostic)) in kept.iter().enumerate() {
        if rule.workspace_fix && rule.fix.is_some() {
            check_slots[idx] = Some(checks.len());
            checks.push(crate::codemod::untangle_fixes::FeasibilityCheck {
                rule_name: rule.id.name(),
                diagnostic,
                primary_idx: *file_idx,
            });
        }
    }
    let feasible = crate::codemod::untangle_fixes::evaluate_feasibility_batch(
        ctx.root,
        ctx.files,
        ctx.sources,
        ctx.by_shown,
        &checks,
    );

    let mut issues = Vec::with_capacity(kept.len());
    for (idx, (rule, file_idx, primary_line, diagnostic)) in kept.into_iter().enumerate() {
        let primary_path = &ctx.files[file_idx];
        let related: Vec<RelatedLocation> = diagnostic
            .places
            .iter()
            .skip(1)
            .map(|(shown, line)| {
                let path = ctx
                    .by_shown
                    .get(shown.as_str())
                    .map_or_else(|| PathBuf::from(shown), |&idx| ctx.files[idx].clone());
                RelatedLocation {
                    file: path,
                    position: line.map(|l| Position { line: l, column: 1 }),
                    message: format!("Also part of {}", rule.id),
                }
            })
            .collect();
        let declared_fix = rule.workspace_fix.then_some(rule.fix).flatten();
        let fix = declared_fix.filter(|_| check_slots[idx].is_some_and(|slot| feasible[slot]));
        let fix_plan = if fix.is_some() {
            None
        } else {
            rule.fix_plan
                .as_ref()
                .map(crate::fix_spec::FixPlanSpec::kind)
                .or(Some(crate::fix_spec::FixPlanKind::RefactorBrief))
        };
        issues.push(Issue {
            id: rule.id.clone(),
            category: ctx.pack.rule_category(),
            file: primary_path.clone(),
            position: primary_line.map(|line| Position { line, column: 1 }),
            primary_span: None,
            severity: rule.severity_under(ctx.catalog.style),
            message: diagnostic.message,
            fix,
            fix_plan,
            help: ctx
                .pack
                .page(rule.id.name())
                .or_else(|| rule.config.url.clone()),
            related,
            symbol: diagnostic.symbol,
        });
    }
    (issues, consumed_suppressions)
}

/// Lightweight Python-only workspace diagnostics used by `xpd lsp` when a project opens.
pub(crate) fn lsp_workspace_issues(root: &Path, catalog: &Catalog) -> HashMap<PathBuf, Vec<Issue>> {
    let mut by_file: HashMap<PathBuf, Vec<Issue>> = HashMap::new();
    if !root.is_dir() {
        return by_file;
    }
    let paths = vec![PathBuf::from(".")];
    let settings = crate::settings::Settings::find(root).unwrap_or_default();
    let Ok(files) = crate::scan::collect_files(root, &paths, catalog, &settings) else {
        return by_file;
    };
    if files.is_empty() || files.len() > 250 {
        return by_file;
    }
    let sources: Vec<Option<String>> = files
        .par_iter()
        .map(|path| {
            source::read_source(source::File {
                path,
                disk: Some(&root.join(path)),
            })
        })
        .collect();
    let Ok(pass) = run(root, &paths, catalog, &files, &sources, &settings.untangle) else {
        return by_file;
    };
    for issue in pass.issues {
        let disk = root.join(&issue.file);
        let canonical = fs::canonicalize(&disk)
            .or_else(|_| std::path::absolute(&disk))
            .unwrap_or(disk);
        by_file.entry(canonical).or_default().push(issue);
    }
    by_file
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map::MapOptions;
    use crate::package_check::Calls;
    use crate::service::Session;
    use crate::syntax::PYTHON_TREE_SITTER_PARSES;
    use crate::venv::Venv;

    #[test]
    fn python_workspace_analysis_never_calls_tree_sitter() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        fs::create_dir(root.join("pkg"))?;
        fs::write(
            root.join("pyproject.toml"),
            "[project]\nname = 'pkg'\ndependencies = ['pandas', 'httpx']\n",
        )?;
        let site = root.join(".venv/lib/python3.13/site-packages");
        for name in ["pandas", "httpx"] {
            let info = site.join(format!("{name}-2.0.0.dist-info"));
            fs::create_dir_all(&info)?;
            fs::write(info.join("top_level.txt"), format!("{name}\n"))?;
        }
        let duplicate = r"def total(items, rate, discount):
    subtotal = 0.0
    for item in items:
        if item.quantity <= 0:
            raise ValueError(item.name)
        subtotal += item.price * item.quantity
    subtotal -= min(discount, subtotal)
    tax = subtotal * rate
    return round(subtotal + tax, 2)
";
        let inputs = [
            ("pkg/__init__.py", ""),
            (
                "pkg/helpers.py",
                r"import numpy as np

def integer_scalar(value):
    return isinstance(value, (int, np.integer)) and not isinstance(value, bool)

def capture_price(price, generation):
    return np.vdot(price, generation) / np.sum(generation)
",
            ),
            (
                "pkg/user.py",
                r#"import numpy as np
import pandas as pd

def check(rows):
    if isinstance(rows, bool) or not isinstance(rows, (int, np.integer)):
        raise TypeError

def value_factor(prices, generation):
    capture = np.vdot(prices, generation) / np.sum(generation)
    return capture / np.mean(prices)

frame = pd.DataFrame()
frame.sort_values("x", ascending=True)
frame.median()
"#,
            ),
            ("pkg/orders.py", duplicate),
            ("pkg/invoices.py", duplicate),
            (
                "demo.ipynb",
                r#"{"nbformat":4,"nbformat_minor":5,"metadata":{},"cells":[{"cell_type":"code","id":"demo","execution_count":null,"metadata":{},"outputs":[],"source":["from pkg.user import check\n","check(3)"]}]}"#,
            ),
        ];
        let files: Vec<PathBuf> = inputs.iter().map(|(path, _)| path.into()).collect();
        for (path, text) in inputs {
            fs::write(root.join(path), text)?;
        }
        let venv = Venv::find_from(root).unwrap();
        let installed = venv.distributions();
        let catalog = Catalog::load(None, Some(&installed), crate::style::Style::Default)?;
        let pool = rayon::ThreadPoolBuilder::new().num_threads(2).build()?;
        pool.install(|| -> Result<()> {
            let mut calls = Calls::default();
            let sources: Vec<_> = files
                .iter()
                .map(|file| {
                    let text =
                        source::read_source(source::File::on_disk(&root.join(file))).unwrap();
                    calls.merge(Calls::find(file, Some(root), &text));
                    Some(text)
                })
                .collect();
            let pass = run_in_memory(
                root,
                &catalog,
                &files,
                &sources,
                untangle::WorkspaceScope::FullProject,
                &UntangleSettings::default(),
            )?;
            let names: HashSet<_> = pass.issues.iter().map(|issue| issue.id.name()).collect();
            for rule in [
                "default-argument",
                "inline-project-helper",
                "inline-exported-expression",
                "duplicate-definition",
            ] {
                assert!(names.contains(rule), "missing {rule} in {names:?}");
            }
            let map = Session::new(root.to_owned()).map(&MapOptions {
                paths: vec![PathBuf::from(".")],
                oversized_lines: 100,
            })?;
            assert_eq!(map.total_files, files.len());
            assert!(
                map.files
                    .iter()
                    .any(|file| file.path.ends_with("demo.ipynb"))
            );
            let unused = crate::dependency_use::unused(&catalog, &installed, root)?;
            assert_eq!(unused.len(), 1);
            assert_eq!(unused[0].symbol.as_deref(), Some("httpx"));
            let missing =
                crate::package_check::missing(&catalog, &venv, &installed, root, root, &calls)?;
            assert!(
                missing
                    .iter()
                    .any(|issue| issue.id.name() == "missing-bottleneck")
            );
            Ok(())
        })?;
        let counts = pool.broadcast(|_| PYTHON_TREE_SITTER_PARSES.get());
        assert_eq!(counts.iter().sum::<usize>(), 0);
        Ok(())
    }
}
