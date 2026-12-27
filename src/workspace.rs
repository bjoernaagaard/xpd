//! Project workspace discovery, rule catalog loading, caching, and parallel file scanning.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Result;

use crate::catalog::{Catalog, Filters};
use crate::check_cache::CheckCache;
use crate::detection::{Demand, Detected};
use crate::fix_safety::Applicability;
use crate::pack;
use crate::package_check::{self, Calls};
use crate::report::{Issue, Position, RelatedLocation};
use crate::scan::{self, Fixed, Linted, Scanned};
use crate::service::{Session, SessionVenv};
use crate::settings::Settings;
use crate::source::{File, language_of};
use crate::style::Style;
use crate::venv::{Distributions, Venv};
use crate::version::Version;
use xpd_project::codemod::python_workspace::WorkspaceFixSite;
use xpd_project::codemod::{files, python_workspace, symbol_rename};

#[derive(Debug)]
pub(crate) struct Workspace {
    pub(crate) root: PathBuf,
    pub(crate) settings: Settings,
    pub(crate) catalog: Arc<Catalog>,
    environment: Inventory,
    venv_origin: Option<PathBuf>,
}

impl Workspace {
    /// Reviews proposed fixes lazily, compiling only packs referenced by cache-miss files.
    pub(crate) fn scan_check_with_review(
        session: &Session,
        paths: &[PathBuf],
        allowed: Applicability,
    ) -> Result<(Self, Scanned)> {
        crate::review::ensure_terminal()?;
        let mut ctx = prepare_check_context(session, paths)?;
        let installed = distributions(&ctx.environment);
        let (mut check_cache, cache_keys, preloaded) = lookup_check_cache(
            &ctx.root,
            ctx.config.as_deref(),
            &ctx.settings,
            &session.filters,
            installed,
            &ctx.files,
            &ctx.sources,
        );
        let misses = cache_miss_indices(&ctx.sources, &preloaded);
        let mut needed = needed_packs(&ctx, &misses);
        let demand = Demand::union(ctx.detect(&misses).1);
        let local = ctx.catalog.packs.clone();
        if misses.is_empty() {
            ctx.catalog
                .add_manifest_package_checks(ctx.selected.as_ref(), installed)?;
        } else {
            ctx.catalog.load_check_packs(
                &local,
                &needed,
                ctx.selected.as_ref(),
                installed,
                Some(&demand),
            )?;
        }
        let mut lazy = crate::review::LazyPacks {
            local: &local,
            needed: &mut needed,
            selected: ctx.selected.as_ref(),
            installed,
            demand,
        };
        let request = crate::review::ReviewRequest {
            root: &ctx.root,
            files: &ctx.files,
            sources: &ctx.sources,
            cache_keys: &cache_keys,
            settings: &ctx.settings,
            allowed,
        };
        let scanned = crate::review::review_with_lazy_packs(
            &request,
            preloaded,
            &mut check_cache,
            &mut ctx.catalog,
            &mut lazy,
        )?;
        Ok((ctx.into_workspace(), scanned))
    }

    /// Collects files using local rule languages, then loads the bundled packs their text can activate.
    pub(crate) fn scan_check_with_fix(
        session: &Session,
        paths: &[PathBuf],
        allowed: Applicability,
    ) -> Result<(Self, Scanned)> {
        let (workspace, files, results) =
            Self::map_check_sources(session, paths, |file, source, cache, settings, loaded| {
                scan::scan_source(file, source, cache, settings, Some(allowed), loaded)
            })?;
        let scanned = scan::collect_scanned(results);
        let scanned = attach_workspace_rules(
            &workspace.root,
            paths,
            &workspace.catalog,
            &workspace.settings,
            &files,
            None,
            scanned,
        )?;
        Ok((workspace, scanned))
    }

    /// Reports issues without fixing them. Files whose text the cache knows are not scanned again.
    pub(crate) fn scan_check(session: &Session, paths: &[PathBuf]) -> Result<(Self, Scanned)> {
        let mut ctx = prepare_check_context(session, paths)?;
        let installed = distributions(&ctx.environment);
        let (mut check_cache, cache_keys, mut results) = lookup_check_cache(
            &ctx.root,
            ctx.config.as_deref(),
            &ctx.settings,
            &session.filters,
            installed,
            &ctx.files,
            &ctx.sources,
        );
        let misses = cache_miss_indices(&ctx.sources, &results);
        if misses.is_empty() {
            ctx.catalog
                .add_manifest_package_checks(ctx.selected.as_ref(), installed)?;
            ctx.catalog.add_untangle_pack(ctx.selected.as_ref())?;
        } else {
            let needed = needed_packs(&ctx, &misses);
            let (detected, demands) = ctx.detect(&misses);
            let local = ctx.catalog.packs.clone();
            ctx.catalog.load_check_packs(
                &local,
                &needed,
                ctx.selected.as_ref(),
                installed,
                Some(&Demand::union(demands)),
            )?;
            let cache = scan::ScanCache::for_env(&ctx.catalog, installed).in_project(&ctx.root);
            let work: Vec<_> = misses.iter().copied().zip(detected).collect();
            let scanned_misses: Vec<(usize, Linted)> = scan::par_map_lpt(
                &work,
                |(idx, _)| ctx.sources[*idx].as_deref().map_or(0, str::len),
                |(idx, detected)| {
                    let idx = *idx;
                    let path = &ctx.files[idx];
                    let disk = ctx.root.join(path);
                    let src = ctx.sources[idx].as_deref().expect("miss has source");
                    let linted = cache.report_detected(
                        File {
                            path,
                            disk: Some(&disk),
                        },
                        src,
                        detected.as_ref(),
                        &ctx.settings,
                    );
                    (idx, linted)
                },
            );
            for (idx, linted) in scanned_misses {
                results[idx] = Some(linted);
            }
            if check_cache.is_enabled() {
                let updates: Vec<(String, &Linted)> = misses
                    .iter()
                    .filter_map(|&idx| {
                        let key = cache_keys[idx].clone()?;
                        let linted = results[idx].as_ref()?;
                        Some((key, linted))
                    })
                    .collect();
                check_cache.save_updates(updates);
            }
        }
        let per_file: Vec<scan::ScannedFile> = results
            .into_iter()
            .map(|linted| linted.map(|l| (l, 0, None)))
            .collect();
        let scanned = attach_workspace_rules(
            &ctx.root,
            paths,
            &ctx.catalog,
            &ctx.settings,
            &ctx.files,
            Some(&ctx.sources),
            scan::collect_scanned(per_file),
        )?;
        Ok((ctx.into_workspace(), scanned))
    }

    /// Runs file operations in parallel and retries from the original source when a rewrite activates a pack.
    pub(crate) fn map_check_sources<T: Send>(
        session: &Session,
        paths: &[PathBuf],
        visit: impl Fn(
            File<'_>,
            Option<&str>,
            &scan::ScanCache<'_>,
            &Settings,
            &mut (dyn FnMut(&str) -> bool + Send),
        ) -> Result<T>
        + Sync,
    ) -> Result<(Self, Vec<PathBuf>, Vec<T>)> {
        use rayon::prelude::*;

        let mut ctx = prepare_check_context(session, paths)?;
        let installed = distributions(&ctx.environment);
        let all_indices: Vec<usize> = (0..ctx.files.len()).collect();
        let mut needed = needed_packs(&ctx, &all_indices);
        let mut demand = Demand::union(ctx.detect(&all_indices).1);
        let local = ctx.catalog.packs.clone();
        let mut pending: Vec<usize> = all_indices;
        let mut results = Vec::with_capacity(ctx.files.len());
        loop {
            ctx.catalog.load_check_packs(
                &local,
                &needed,
                ctx.selected.as_ref(),
                installed,
                Some(&demand),
            )?;
            let cache = scan::ScanCache::for_env(&ctx.catalog, installed).in_project(&ctx.root);
            let pass = pending
                .into_par_iter()
                .map(|idx| {
                    let path = &ctx.files[idx];
                    let disk = ctx.root.join(path);
                    let file = File {
                        path,
                        disk: Some(&disk),
                    };
                    let mut missing = HashSet::new();
                    let mut more = Demand::default();
                    let scanned = visit(
                        file,
                        ctx.sources[idx].as_deref(),
                        &cache,
                        &ctx.settings,
                        &mut |after| {
                            let language = language_of(path);
                            missing.extend(pack::source_modules(after, language).filter(
                                |module| {
                                    !needed.contains(module)
                                        && ctx.selected.as_ref().is_none_or(|s| s.contains(module))
                                },
                            ));
                            let detected = Detected::of(after, language, ctx.selected.as_ref());
                            let after = Demand::of(after, language, detected.as_ref());
                            let covered = demand.covers(&after);
                            if !covered {
                                more.extend(after);
                            }
                            missing.is_empty() && covered
                        },
                    )?;
                    let more = (!missing.is_empty() || !more.is_empty()).then_some(more);
                    Ok((idx, missing, more, scanned))
                })
                .collect::<Result<Vec<_>>>()?;
            pending = Vec::new();
            for (idx, missing, more, scanned) in pass {
                if let Some(more) = more {
                    needed.extend(missing);
                    demand.extend(more);
                    pending.push(idx);
                } else {
                    results.push(scanned);
                }
            }
            if pending.is_empty() {
                break;
            }
        }
        let files = std::mem::take(&mut ctx.files);
        Ok((ctx.into_workspace(), files, results))
    }

    pub(crate) fn bundled(style: Style) -> Result<Self> {
        Ok(Self {
            root: PathBuf::new(),
            settings: Settings {
                style,
                ..Settings::default()
            },
            catalog: Arc::new(Catalog::load(None, None, style)?),
            environment: None,
            venv_origin: None,
        })
    }

    pub(crate) fn collect_files(&self, paths: &[PathBuf]) -> Result<Vec<PathBuf>> {
        scan::collect_files(&self.root, paths, &self.catalog, &self.settings)
    }

    pub(crate) fn scan_files(
        &self,
        files: &[PathBuf],
        fix: Option<Applicability>,
    ) -> Result<Scanned> {
        scan::scan(&self.root, files, &self.catalog, &self.settings, fix)
    }

    pub(crate) fn analyze(&self, file: File<'_>, source: &str) -> Linted {
        scan::analyze(&self.root, file, source, &self.catalog, &self.settings)
    }

    /// Creates a reusable scanner cache shared across all files in one survey.
    pub(crate) fn scan_cache(&self) -> scan::ScanCache<'_> {
        scan::ScanCache::new(&self.catalog).in_project(&self.root)
    }

    pub(crate) fn fix(&self, file: File<'_>, source: String, allowed: Applicability) -> Fixed {
        scan::fix_source(&self.root, file, source, &self.catalog, allowed)
    }

    /// `untangle/unused-dependency` warnings for the nearest `pyproject.toml`, silent without a venv.
    pub(crate) fn dependency_issues(&self) -> Result<Vec<Issue>> {
        self.environment.as_ref().map_or_else(
            || Ok(Vec::new()),
            |(_, installed)| crate::dependency_use::unused(&self.catalog, installed, &self.root),
        )
    }

    pub(crate) fn package_issues(&self, calls: &Calls) -> Result<Vec<Issue>> {
        self.environment.as_ref().map_or_else(
            || Ok(Vec::new()),
            |(venv, installed)| {
                package_check::missing(
                    &self.catalog,
                    venv,
                    installed,
                    &self.root,
                    self.venv_origin.as_deref().unwrap_or(&self.root),
                    calls,
                )
            },
        )
    }
}

type Inventory = Option<(Venv, Distributions)>;

fn inventory(venv: Option<Venv>) -> Inventory {
    venv.map(|venv| {
        let installed = venv.distributions();
        (venv, installed)
    })
}

fn distributions(environment: &Inventory) -> Option<&Distributions> {
    environment.as_ref().map(|(_, installed)| installed)
}

struct CheckContext {
    root: PathBuf,
    settings: Settings,
    environment: Inventory,
    venv_origin: Option<PathBuf>,
    config: Option<PathBuf>,
    catalog: Catalog,
    selected: Option<HashSet<&'static str>>,
    files: Vec<PathBuf>,
    sources: Vec<Option<String>>,
}

impl CheckContext {
    /// What the compiled rules find in the files at `indices`, and which documents each file needs.
    fn detect(&self, indices: &[usize]) -> (Vec<Option<Detected>>, Vec<Demand>) {
        use rayon::prelude::*;

        indices
            .par_iter()
            .map(|&idx| {
                let language = language_of(&self.files[idx]);
                let src = self.sources[idx].as_deref().unwrap_or_default();
                let detected = Detected::of(src, language, self.selected.as_ref());
                let demand = Demand::of(src, language, detected.as_ref());
                (detected, demand)
            })
            .unzip()
    }

    fn into_workspace(self) -> Workspace {
        Workspace {
            root: self.root,
            settings: self.settings,
            catalog: Arc::new(self.catalog),
            environment: self.environment,
            venv_origin: self.venv_origin,
        }
    }
}

pub(crate) fn attach_workspace_rules(
    root: &Path,
    paths: &[PathBuf],
    catalog: &Catalog,
    settings: &Settings,
    files: &[PathBuf],
    preloaded_sources: Option<&[Option<String>]>,
    mut scanned: Scanned,
) -> Result<Scanned> {
    use rayon::prelude::*;

    let has_dir = paths.iter().any(|path| root.join(path).is_dir());
    let has_py_ws_candidates = scanned.issues.iter().any(|issue| {
        issue.fix == Some(Applicability::Unsafe)
            && crate::fix_spec::is_python_workspace_fix_rule(issue.id.package(), issue.id.name())
    });
    let has_generic_verb = scanned.issues.iter().any(|issue| {
        issue.id.package() == "python"
            && issue.id.name() == "generic-verb-name"
            && language_of(&issue.file) == ast_grep_language::SupportLang::Python
    });
    let run_untangle = !files.is_empty() && crate::workspace_rules::has_active_rules(catalog);
    if !run_untangle && !has_py_ws_candidates && !has_generic_verb {
        return Ok(scanned);
    }
    let loaded;
    let sources = if let Some(existing) = preloaded_sources {
        existing
    } else {
        loaded = files
            .par_iter()
            .map(|path| {
                let disk = root.join(path);
                crate::source::read_source(File {
                    path,
                    disk: Some(&disk),
                })
            })
            .collect::<Vec<_>>();
        &loaded
    };
    if has_py_ws_candidates || has_generic_verb {
        reconcile_python_workspace_issues(
            root,
            paths,
            files,
            sources,
            has_dir,
            has_py_ws_candidates,
            has_generic_verb,
            &mut scanned.issues,
        );
    }
    if !run_untangle {
        return Ok(scanned);
    }
    let pass =
        crate::workspace_rules::run(root, paths, catalog, files, sources, &settings.untangle)?;
    if !pass.issues.is_empty() {
        scanned.issues.extend(pass.issues);
    }
    if !pass.consumed_suppressions.is_empty() {
        crate::suppression::drop_consumed_unused(&mut scanned.issues, &pass.consumed_suppressions);
    }
    Ok(scanned)
}

/// Checks Python findings against the whole project.
fn reconcile_python_workspace_issues(
    root: &Path,
    paths: &[PathBuf],
    files: &[PathBuf],
    sources: &[Option<String>],
    has_dir: bool,
    has_py_ws_candidates: bool,
    has_generic_verb: bool,
    issues: &mut [crate::report::Issue],
) {
    use rayon::prelude::*;

    let ws_root =
        python_workspace::project_root(root, paths).unwrap_or_else(|_| root.to_path_buf());
    let ws_root_canon = std::fs::canonicalize(&ws_root).unwrap_or_else(|_| ws_root.clone());
    let covers_root = has_dir
        && paths.iter().any(|p| {
            std::fs::canonicalize(root.join(p)).ok().as_deref() == Some(ws_root_canon.as_path())
        });
    let (base, parsed_ws) = if covers_root {
        let mut workspace = python_workspace::parse_python_workspace(root, files, sources);
        if has_py_ws_candidates && workspace.read_stub_importers().is_err() {
            return;
        }
        (root, workspace)
    } else {
        let Ok(all_py) = files::collect_python_files(&ws_root) else {
            return;
        };
        let ws_files: Vec<PathBuf> = all_py
            .iter()
            .map(|p| p.strip_prefix(&ws_root).unwrap_or(p).to_path_buf())
            .collect();
        let ws_sources: Vec<Option<String>> = all_py
            .par_iter()
            .map(|p| std::fs::read_to_string(p).ok())
            .collect();
        (
            ws_root.as_path(),
            python_workspace::parse_python_workspace(&ws_root, &ws_files, &ws_sources),
        )
    };
    if has_py_ws_candidates {
        let candidates: Vec<_> = issues
            .iter_mut()
            .filter(|issue| {
                issue.fix == Some(Applicability::Unsafe)
                    && crate::fix_spec::is_python_workspace_fix_rule(
                        issue.id.package(),
                        issue.id.name(),
                    )
            })
            .collect();
        let sites: Vec<_> = candidates
            .iter()
            .map(|issue| WorkspaceFixSite {
                file: &issue.file,
                rule: issue.id.name(),
                position: issue.position,
            })
            .collect();
        let feasible = python_workspace::reconcile_workspace_fixes_parsed(base, &parsed_ws, &sites);
        for (issue, can_fix) in candidates.into_iter().zip(feasible) {
            if !can_fix {
                issue.fix = None;
                issue
                    .fix_plan
                    .get_or_insert(crate::fix_spec::FixPlanKind::RefactorBrief);
            }
        }
    }
    if has_generic_verb {
        let verbs: Vec<_> = issues
            .iter_mut()
            .filter_map(|issue| {
                let line = issue.position?.line;
                (issue.id.package() == "python" && issue.id.name() == "generic-verb-name")
                    .then_some((issue, line))
            })
            .collect();
        let sites: Vec<_> = verbs
            .iter()
            .map(|(issue, line)| (issue.file.as_path(), *line))
            .collect();
        let collisions = symbol_rename::find_generic_verb_collisions(base, &parsed_ws, &sites);
        for ((issue, _), collision) in verbs.into_iter().zip(collisions) {
            let Some(collision) = collision else { continue };
            let note = collision.note();
            if !issue.message.contains(&note) {
                issue.message.push(' ');
                issue.message.push_str(&note);
            }
            let message = collision.related_message();
            let mut related: HashSet<_> = issue
                .related
                .iter()
                .filter_map(|loc| Some((loc.file.clone(), loc.position?.line)))
                .collect();
            for (file, line) in collision.others {
                if related.insert((file.clone(), line)) {
                    issue.related.push(RelatedLocation {
                        file,
                        position: Some(Position { line, column: 1 }),
                        message: message.clone(),
                    });
                }
            }
        }
    }
}

fn prepare_check_context(session: &Session, paths: &[PathBuf]) -> Result<CheckContext> {
    use rayon::prelude::*;

    let root = session.root.clone();
    let settings = Settings::find(&root)?;
    let (venv, venv_origin) = match &session.venv {
        SessionVenv::Auto => (Venv::find_from(&root), None),
        SessionVenv::Fixed { venv, origin } => (venv.clone(), Some(origin.clone())),
    };
    let environment = inventory(venv);
    let installed = distributions(&environment);
    let config = Catalog::config(&root, session.config.as_deref())?;
    let (catalog, selected) = Catalog::check_local(
        config.as_deref(),
        installed,
        settings.style,
        &session.filters,
    )?;
    let files = scan::collect_files(&root, paths, &catalog, &settings)?;
    let sources: Vec<Option<String>> = files
        .par_iter()
        .map(|path| {
            let disk = root.join(path);
            crate::source::read_source(File {
                path,
                disk: Some(&disk),
            })
        })
        .collect();
    Ok(CheckContext {
        root,
        settings,
        environment,
        venv_origin,
        config,
        catalog,
        selected,
        files,
        sources,
    })
}

fn lookup_check_cache(
    root: &Path,
    config: Option<&Path>,
    settings: &Settings,
    filters: &Filters,
    installed: Option<&Distributions>,
    files: &[PathBuf],
    sources: &[Option<String>],
) -> (CheckCache, Vec<Option<String>>, Vec<Option<Linted>>) {
    use rayon::prelude::*;

    let check_cache = CheckCache::open(root, config, settings, filters, installed);
    let cache_keys: Vec<Option<String>> = if check_cache.is_enabled() {
        files
            .par_iter()
            .zip(sources)
            .map(|(path, source)| {
                let text = source.as_deref()?;
                if crate::source::is_notebook(path) {
                    let raw = std::fs::read_to_string(root.join(path)).ok()?;
                    return Some(CheckCache::key_for(path, &raw));
                }
                Some(CheckCache::key_for(path, text))
            })
            .collect()
    } else {
        vec![None; files.len()]
    };
    let preloaded: Vec<Option<Linted>> = cache_keys
        .iter()
        .map(|key| key.as_deref().and_then(|k| check_cache.get(k)))
        .collect();
    (check_cache, cache_keys, preloaded)
}

fn cache_miss_indices(sources: &[Option<String>], preloaded: &[Option<Linted>]) -> Vec<usize> {
    (0..sources.len())
        .filter(|&idx| sources[idx].is_some() && preloaded[idx].is_none())
        .collect()
}

/// The bundled packs that the files at `indices` can activate.
fn needed_packs(ctx: &CheckContext, indices: &[usize]) -> HashSet<&'static str> {
    use rayon::prelude::*;

    indices
        .par_iter()
        .flat_map_iter(|&idx| {
            pack::source_modules(
                ctx.sources[idx].as_deref().unwrap_or_default(),
                language_of(&ctx.files[idx]),
            )
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct EmbeddedRules {
    versions: Vec<Option<Version>>,
    style: Style,
}

#[derive(Debug)]
pub(crate) struct LoadedWorkspace {
    pub(crate) workspace: Arc<Workspace>,
    pub(crate) error: Option<String>,
    embedded: Option<EmbeddedRules>,
}

/// Reuse embedded rule compilations across open projects. Local rules are read afresh.
#[derive(Debug, Default)]
pub(crate) struct WorkspaceCache {
    embedded: HashMap<EmbeddedRules, Arc<Catalog>>,
}

impl WorkspaceCache {
    pub(crate) fn reload(
        &mut self,
        root: &Path,
        previous: Option<&LoadedWorkspace>,
    ) -> Result<(LoadedWorkspace, bool)> {
        let environment = inventory(Venv::find_from(root));
        let installed = distributions(&environment);
        let settings = Settings::find(root);
        let config = Catalog::config(root, None);
        let loaded = match (settings, config) {
            (Err(error), _) | (_, Err(error)) => Err(error),
            (Ok(settings), Ok(Some(config))) => {
                Catalog::load(Some(&config), installed, settings.style)
                    .map(|catalog| (Arc::new(catalog), settings, None))
            }
            (Ok(settings), Ok(None)) => {
                let key = EmbeddedRules {
                    versions: pack::installed_versions(installed),
                    style: settings.style,
                };
                let catalog = self.embedded(&key, installed)?;
                Ok((catalog, settings, Some(key)))
            }
        };
        let (catalog, settings, embedded, error, changed) = match loaded {
            Ok((catalog, settings, embedded)) => {
                let changed = previous.is_some_and(|old| {
                    embedded.is_none()
                        || embedded != old.embedded
                        || settings != old.workspace.settings
                        || old.error.is_some()
                });
                (catalog, settings, embedded, None, changed)
            }
            Err(error) => {
                let message = format!("{error:#}");
                let (catalog, settings, embedded, changed) = if let Some(old) = previous {
                    (
                        Arc::clone(&old.workspace.catalog),
                        old.workspace.settings.clone(),
                        old.embedded.clone(),
                        old.error.as_deref() != Some(&message),
                    )
                } else {
                    (
                        Arc::new(Catalog::load(None, installed, Style::Default)?),
                        Settings::default(),
                        None,
                        false,
                    )
                };
                (catalog, settings, embedded, Some(message), changed)
            }
        };
        let workspace = Arc::new(Workspace {
            root: root.to_path_buf(),
            settings,
            catalog,
            environment,
            venv_origin: None,
        });
        Ok((
            LoadedWorkspace {
                workspace,
                error,
                embedded,
            },
            changed,
        ))
    }

    fn embedded(
        &mut self,
        key: &EmbeddedRules,
        installed: Option<&Distributions>,
    ) -> Result<Arc<Catalog>> {
        if let Some(catalog) = self.embedded.get(key) {
            return Ok(Arc::clone(catalog));
        }
        let catalog = Arc::new(Catalog::load(None, installed, key.style)?);
        self.embedded.insert(key.clone(), Arc::clone(&catalog));
        Ok(catalog)
    }
}
