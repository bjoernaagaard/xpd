//! Stage B workspace-level rule pass for `xpd check` (`untangle/*`).
//!
//! Runs after per-file scanning when the target includes a directory and at least one workspace
//! rule is active in the catalog. Nothing is kept on disk: [`InMemoryWorkspaceSession`] reuses the
//! facts of unchanged files when one run evaluates the same project repeatedly.

use std::cell::OnceCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::RwLock;

use anyhow::Result;
use ast_grep_language::SupportLang;
use rayon::prelude::*;
use sha2::{Digest as _, Sha256};
use xpd_project::codemod::untangle_fixes::{FeasibilityCheck, evaluate_feasibility_batch};
use xpd_project::redundancy::{DefaultArgIndex, Method};
use xpd_project::workspace_analysis::{
    DefaultArgsMode, WorkspaceAnalysisOptions, WorkspaceDiagnostic, WorkspaceFileFacts,
    WorkspaceScope, evaluate_file_local, evaluate_workspace_graph, extract_workspace_file,
};

use crate::catalog::Catalog;
use crate::index::{self, Library};
use crate::pack::Pack;
use crate::repo_tree::gix_source::Listing;
use crate::repo_tree::{self, Tree};
use crate::report::{Issue, Position, RelatedLocation};
use crate::rule::Rule;
use crate::settings::UntangleSettings;
use crate::source;
use crate::suppression::FileSuppressions;
use crate::zones::{is_generated_content, is_minified_js};

const MAX_FACT_ENTRIES: usize = 8192;

/// Output of the Stage B workspace pass: emitted issues and suppression directive lines consumed.
#[derive(Debug, Default)]
pub(crate) struct WorkspacePass {
    pub(crate) issues: Vec<Issue>,
    pub(crate) consumed_suppressions: HashMap<PathBuf, HashSet<usize>>,
}

/// The signatures of the bundled and discovered library indexes, loaded on the first question.
#[derive(Default)]
struct LibrarySignatures(OnceCell<Library>);

impl LibrarySignatures {
    fn library(&self) -> Result<&Library> {
        if let Some(library) = self.0.get() {
            return Ok(library);
        }
        let library = index::load_with_discovered(&[])?;
        Ok(self.0.get_or_init(|| library))
    }
}

impl DefaultArgIndex for LibrarySignatures {
    fn api_parameters(&mut self, symbol: &str) -> Result<Option<Vec<String>>> {
        Ok(index::api(self.library()?, symbol)?.map(|entry| entry.parameters_written))
    }

    fn methods(&self, packages: &BTreeSet<String>) -> Result<HashMap<String, Vec<Method>>> {
        index::methods(self.library()?, packages)
    }
}

fn is_python(path: &Path) -> bool {
    source::language_of(path) == SupportLang::Python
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

/// The key of the facts of `entry` in an [`InMemoryWorkspaceSession`]: its shown path and the
/// content of the whole file.
fn file_fact_key(entry: &WorkspaceEntry<'_>) -> String {
    let mut hasher = Sha256::new();
    hasher.update(entry.shown.as_bytes());
    hasher.update([0]);
    hasher.update(entry.notebook_json.as_deref().unwrap_or(entry.text));
    faster_hex::hex_string(&hasher.finalize())
}

fn default_args_mode(active_rules: &HashMap<&str, &Rule>) -> DefaultArgsMode {
    if active_rules.contains_key("default-argument") {
        DefaultArgsMode::Include
    } else {
        DefaultArgsMode::Skip
    }
}

/// One non-generated source file participating in Stage B workspace evaluation.
struct WorkspaceEntry<'a> {
    shown: String,
    path: &'a PathBuf,
    text: &'a str,
    notebook_json: Option<String>,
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
    let top = resolve_repo_top(root, &paths[0]);
    let tree = Tree {
        top: top.as_deref(),
        shown_from: None,
    };
    let resolved_paths: Vec<PathBuf> = paths.iter().map(|path| root.join(path)).collect();
    let listing = Listing::of(&resolved_paths, tree, top.as_deref());

    let targets: Vec<&WorkspaceEntry<'_>> = entries.iter().collect();
    let all_facts = extract_workspace_facts(root, &targets, tree, &listing);
    let diagnostics = evaluate_workspace_graph(
        all_facts,
        tree,
        &listing,
        default_args_mode(&active_rules),
        WorkspaceAnalysisOptions {
            allowed_duplicates: &untangle_settings.duplicate_names(),
            preferred_helpers: &untangle_settings.preferred_helpers,
        },
        &mut LibrarySignatures::default(),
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

/// Reusable in-memory workspace state (filesystem listing + parsed file facts) shared across
/// repeated Stage B passes on the same project root.
#[derive(Debug)]
pub(crate) struct InMemoryWorkspaceSession {
    root: PathBuf,
    listing: Listing,
    facts: RwLock<HashMap<String, WorkspaceFileFacts>>,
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
            facts: RwLock::default(),
        }
    }

    /// Evaluates Stage B workspace rules in memory, reusing cached `WorkspaceFileFacts` for
    /// unchanged files and the cached filesystem listing.
    pub(crate) fn run(
        &self,
        catalog: &Catalog,
        files: &[PathBuf],
        sources: &[Option<String>],
        scope: WorkspaceScope,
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
        if scope == WorkspaceScope::FilesOnly {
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
            resolve_workspace_facts(&self.root, &entries, tree, &self.listing, &self.facts);
        let diagnostics = evaluate_workspace_graph(
            all_facts,
            tree,
            &self.listing,
            default_args_mode(&active_rules),
            WorkspaceAnalysisOptions {
                allowed_duplicates: &untangle_settings.duplicate_names(),
                preferred_helpers: &untangle_settings.preferred_helpers,
            },
            &mut LibrarySignatures::default(),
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

/// Evaluates Stage B workspace rules purely in memory relative to `root` (without walking up
/// to a parent Git root). Used by workspace codemods and `verify-fixes`.
pub(crate) fn run_in_memory(
    root: &Path,
    catalog: &Catalog,
    files: &[PathBuf],
    sources: &[Option<String>],
    scope: WorkspaceScope,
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
    let local_inputs: Vec<(String, PathBuf, &str)> = entries
        .iter()
        .filter(|entry| is_python(entry.path))
        .map(|entry| {
            let disk = root.join(entry.path);
            let absolute = fs::canonicalize(&disk)
                .or_else(|_| std::path::absolute(&disk))
                .unwrap_or(disk);
            (entry.shown.clone(), absolute, entry.text)
        })
        .collect();
    let diagnostics = if active_rules.contains_key("default-argument")
        || active_rules.contains_key("duplicate-definition")
        || active_rules.contains_key("inline-project-helper")
        || active_rules.contains_key("inline-exported-expression")
    {
        evaluate_file_local(
            &local_inputs,
            listing,
            default_args_mode(active_rules),
            WorkspaceAnalysisOptions {
                allowed_duplicates: &untangle_settings.duplicate_names(),
                preferred_helpers: &untangle_settings.preferred_helpers,
            },
            &mut LibrarySignatures::default(),
        )?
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
            Some((
                idx,
                WorkspaceEntry {
                    shown,
                    path,
                    text,
                    notebook_json: raw,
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

/// The facts of each of `entries`, in their order.
fn extract_workspace_facts(
    root: &Path,
    entries: &[&WorkspaceEntry<'_>],
    tree: Tree<'_>,
    listing: &Listing,
) -> Vec<WorkspaceFileFacts> {
    crate::scan::par_map_lpt(
        entries,
        |entry| entry.text.len(),
        |entry| {
            let disk = root.join(entry.path);
            let absolute = fs::canonicalize(&disk)
                .or_else(|_| std::path::absolute(&disk))
                .unwrap_or(disk);
            extract_workspace_file(
                entry.shown.clone(),
                absolute,
                is_python(entry.path),
                entry.text,
                entry.notebook_json.as_deref(),
                tree,
                listing,
            )
        },
    )
}

/// [`extract_workspace_facts`] that takes the facts of unchanged files from `stored` and adds
/// the others to it.
fn resolve_workspace_facts(
    root: &Path,
    entries: &[WorkspaceEntry<'_>],
    tree: Tree<'_>,
    listing: &Listing,
    stored: &RwLock<HashMap<String, WorkspaceFileFacts>>,
) -> Vec<WorkspaceFileFacts> {
    let keys: Vec<String> = entries.par_iter().map(file_fact_key).collect();
    let mut facts: Vec<Option<WorkspaceFileFacts>> = {
        let guard = stored.read().expect("workspace facts read lock");
        keys.iter().map(|key| guard.get(key).cloned()).collect()
    };
    let misses: Vec<usize> = (0..entries.len())
        .filter(|&slot| facts[slot].is_none())
        .collect();
    if !misses.is_empty() {
        let missed: Vec<&WorkspaceEntry<'_>> = misses.iter().map(|&slot| &entries[slot]).collect();
        let computed = extract_workspace_facts(root, &missed, tree, listing);
        let mut guard = stored.write().expect("workspace facts write lock");
        if guard.len() + computed.len() > MAX_FACT_ENTRIES {
            guard.clear();
        }
        for (slot, found) in misses.into_iter().zip(computed) {
            guard.insert(keys[slot].clone(), found.clone());
            facts[slot] = Some(found);
        }
    }
    facts.into_iter().flatten().collect()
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

type KeptDiagnostic<'a> = (&'a Rule, usize, Option<usize>, WorkspaceDiagnostic);

fn filter_unsuppressed_diagnostics<'a>(
    ctx: &WorkspaceIssueCtx<'a>,
    diagnostics: Vec<WorkspaceDiagnostic>,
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
    diagnostics: Vec<WorkspaceDiagnostic>,
) -> (Vec<Issue>, HashMap<PathBuf, HashSet<usize>>) {
    let (kept, consumed_suppressions) = filter_unsuppressed_diagnostics(ctx, diagnostics);

    let mut check_slots: Vec<Option<usize>> = vec![None; kept.len()];
    let mut checks: Vec<FeasibilityCheck<'_>> = Vec::new();
    for (idx, (rule, file_idx, _, diagnostic)) in kept.iter().enumerate() {
        if rule.workspace_fix && rule.fix.is_some() {
            check_slots[idx] = Some(checks.len());
            checks.push(FeasibilityCheck {
                rule_name: rule.id.name(),
                diagnostic,
                primary_idx: *file_idx,
                is_python: is_python(&ctx.files[*file_idx]),
            });
        }
    }
    let feasible =
        evaluate_feasibility_batch(ctx.root, ctx.files, ctx.sources, ctx.by_shown, &checks);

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
                WorkspaceScope::FullProject,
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
