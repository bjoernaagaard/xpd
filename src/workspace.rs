use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Result;

use crate::catalog::{Catalog, Filters, LocalRuleLanguages};
use crate::fix_safety::Applicability;
use crate::pack;
use crate::package_check::{self, Calls};
use crate::report::Issue;
use crate::scan::{self, Fixed, Linted, Scanned};
use crate::settings::Settings;
use crate::source::File;
use crate::style::Style;
use crate::venv::{Distributions, Venv};
use crate::version::Version;

#[derive(Debug)]
pub(crate) struct Workspace {
    pub(crate) root: PathBuf,
    pub(crate) settings: Settings,
    pub(crate) catalog: Arc<Catalog>,
    environment: Inventory,
}

impl Workspace {
    pub(crate) fn open(root: PathBuf, config: Option<&Path>, filters: &Filters) -> Result<Self> {
        Self::open_with_local_languages(root, config, filters, LocalRuleLanguages::All)
    }

    /// Opens a rule workspace without compiling excluded local rule languages.
    pub(crate) fn open_with_local_languages(
        root: PathBuf,
        config: Option<&Path>,
        filters: &Filters,
        languages: LocalRuleLanguages,
    ) -> Result<Self> {
        let settings = Settings::find(&root)?;
        let venv = Venv::find_from(&root);
        Self::load_with_local_languages(root, config, settings, venv, filters, languages)
    }

    /// Collects files using local rule languages, then loads the bundled packs their text can activate.
    pub(crate) fn scan_check_with_fix(
        root: PathBuf,
        config: Option<&Path>,
        filters: &Filters,
        paths: &[PathBuf],
        fix: Option<Applicability>,
    ) -> Result<(Self, Scanned)> {
        let (workspace, files, results) = Self::map_check_sources(
            root,
            config,
            filters,
            paths,
            |file, source, cache, settings, loaded| {
                scan::scan_source(file, source, cache, settings, fix, loaded)
            },
        )?;
        let scanned = scan::finish_scan(
            &workspace.root,
            &files,
            &workspace.catalog,
            &workspace.settings,
            fix,
            scan::collect_scanned(results),
        )?;
        Ok((workspace, scanned))
    }

    /// Runs file operations in parallel and retries from the original source when a rewrite activates a pack.
    pub(crate) fn map_check_sources<T: Send>(
        root: PathBuf,
        config: Option<&Path>,
        filters: &Filters,
        paths: &[PathBuf],
        visit: impl Fn(
            File<'_>,
            Option<&str>,
            &scan::ScanCache<'_>,
            &Settings,
            &mut dyn FnMut(&str) -> bool,
        ) -> Result<T>
        + Sync,
    ) -> Result<(Self, Vec<PathBuf>, Vec<T>)> {
        use rayon::prelude::*;
        let settings = Settings::find(&root)?;
        let environment = inventory(Venv::find_from(&root));
        let installed = distributions(&environment);
        let config = Catalog::config(&root, config)?;
        let (mut catalog, selected) =
            Catalog::check_local(config.as_deref(), installed, settings.style, filters)?;
        let files = scan::collect_files(&root, paths, &catalog)?;
        let mut sources: Vec<_> = files
            .par_iter()
            .map(|path| {
                let disk = root.join(path);
                let source = crate::source::read_source(File {
                    path,
                    disk: Some(&disk),
                });
                (path, source)
            })
            .collect();
        let mut needed: HashSet<_> = sources
            .par_iter()
            .flat_map_iter(|(_, source)| {
                pack::source_modules(source.as_deref().unwrap_or_default())
            })
            .collect();
        let local = catalog.packs.clone();
        let mut results = Vec::with_capacity(files.len());
        loop {
            catalog.add_check_packs(&local, &needed, selected.as_ref(), installed)?;
            let cache = scan::ScanCache::new(&catalog);
            let pass = sources
                .into_par_iter()
                .map(|(path, source)| {
                    let disk = root.join(path);
                    let file = File {
                        path,
                        disk: Some(&disk),
                    };
                    let mut missing = HashSet::new();
                    let scanned =
                        visit(file, source.as_deref(), &cache, &settings, &mut |after| {
                            missing.extend(pack::source_modules(after).filter(|module| {
                                !needed.contains(module)
                                    && selected.as_ref().is_none_or(|s| s.contains(module))
                            }));
                            missing.is_empty()
                        })?;
                    Ok((path, source, missing, scanned))
                })
                .collect::<Result<Vec<_>>>()?;
            sources = Vec::new();
            for (path, source, missing, scanned) in pass {
                if missing.is_empty() {
                    results.push(scanned);
                } else {
                    needed.extend(missing);
                    sources.push((path, source));
                }
            }
            if sources.is_empty() {
                break;
            }
        }
        Ok((
            Self {
                root,
                settings,
                catalog: Arc::new(catalog),
                environment,
            },
            files,
            results,
        ))
    }

    pub(crate) fn open_ledger_pack(root: PathBuf, module: &str) -> Result<Self> {
        let config = Catalog::config(&root, None)?;
        let settings = Settings::find(&root)?;
        let venv = Venv::find_from(&root);
        if let Some(config) = config {
            return Self::load_with_local_languages(
                root,
                Some(&config),
                settings,
                venv,
                &Filters {
                    rules: vec![module.to_owned()],
                    severity: None,
                },
                LocalRuleLanguages::Ledger,
            );
        }
        let environment = inventory(venv);
        let catalog = Catalog::embedded_pack(module, distributions(&environment), settings.style)?;
        Ok(Self {
            root,
            settings,
            catalog: Arc::new(catalog),
            environment,
        })
    }

    pub(crate) fn load(
        root: PathBuf,
        config: Option<&Path>,
        settings: Settings,
        venv: Option<Venv>,
        filters: &Filters,
    ) -> Result<Self> {
        Self::load_with_local_languages(
            root,
            config,
            settings,
            venv,
            filters,
            LocalRuleLanguages::All,
        )
    }

    fn load_with_local_languages(
        root: PathBuf,
        config: Option<&Path>,
        settings: Settings,
        venv: Option<Venv>,
        filters: &Filters,
        languages: LocalRuleLanguages,
    ) -> Result<Self> {
        let environment = inventory(venv);
        let config = Catalog::config(&root, config)?;
        let catalog = Catalog::load_filtered(
            config.as_deref(),
            distributions(&environment),
            settings.style,
            languages,
            filters,
        )?;
        Ok(Self {
            root,
            settings,
            catalog: Arc::new(catalog),
            environment,
        })
    }

    /// Opens a rule workspace compiled only for `selection` and modules in `needed`.
    pub(crate) fn open_workflow_rules(
        root: PathBuf,
        languages: LocalRuleLanguages,
        selection: &pack::WorkflowRuleSelection<'_>,
        needed: Option<&HashSet<&str>>,
    ) -> Result<Self> {
        let settings = Settings::find(&root)?;
        let environment = inventory(Venv::find_from(&root));
        let config = Catalog::config(&root, None)?;
        let catalog = Catalog::load_workflow_rules(
            config.as_deref(),
            distributions(&environment),
            settings.style,
            languages,
            selection,
            needed,
        )?;
        Ok(Self {
            root,
            settings,
            catalog: Arc::new(catalog),
            environment,
        })
    }

    /// Opens a bundled-only rule workspace compiled only for `selection` and modules in `needed`.
    pub(crate) fn bundled_workflow(
        style: Style,
        selection: &pack::WorkflowRuleSelection<'_>,
        needed: Option<&HashSet<&str>>,
    ) -> Result<Self> {
        let catalog = Catalog::load_workflow_rules(
            None,
            None,
            style,
            LocalRuleLanguages::Ledger,
            selection,
            needed,
        )?;
        Ok(Self {
            root: PathBuf::new(),
            settings: Settings {
                style,
                ..Settings::default()
            },
            catalog: Arc::new(catalog),
            environment: None,
        })
    }

    /// Opens a rule workspace compiled only for the rules of `track` and modules in `needed`.
    pub(crate) fn open_track_rules(
        root: PathBuf,
        languages: LocalRuleLanguages,
        track: pack::TrackRuleSet,
        needed: Option<&HashSet<&str>>,
    ) -> Result<Self> {
        let settings = Settings::find(&root)?;
        let environment = inventory(Venv::find_from(&root));
        let config = Catalog::config(&root, None)?;
        let catalog = Catalog::load_track_rules(
            config.as_deref(),
            distributions(&environment),
            settings.style,
            languages,
            track,
            needed,
        )?;
        Ok(Self {
            root,
            settings,
            catalog: Arc::new(catalog),
            environment,
        })
    }

    /// Opens a bundled-only rule workspace compiled only for `track` and modules in `needed`.
    pub(crate) fn bundled_track(
        style: Style,
        track: pack::TrackRuleSet,
        needed: Option<&HashSet<&str>>,
    ) -> Result<Self> {
        let catalog = Catalog::load_track_rules(
            None,
            None,
            style,
            LocalRuleLanguages::Ledger,
            track,
            needed,
        )?;
        Ok(Self {
            root: PathBuf::new(),
            settings: Settings {
                style,
                ..Settings::default()
            },
            catalog: Arc::new(catalog),
            environment: None,
        })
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
        })
    }

    pub(crate) fn collect_files(&self, paths: &[PathBuf]) -> Result<Vec<PathBuf>> {
        scan::collect_files(&self.root, paths, &self.catalog)
    }

    pub(crate) fn scan_files(
        &self,
        files: &[PathBuf],
        fix: Option<Applicability>,
    ) -> Result<Scanned> {
        scan::scan(&self.root, files, &self.catalog, &self.settings, fix)
    }

    pub(crate) fn analyze(&self, file: File<'_>, source: &str) -> Linted {
        scan::analyze(file, source, &self.catalog, &self.settings)
    }

    /// Creates a reusable scanner cache shared across all files in one survey.
    pub(crate) fn scan_cache(&self) -> scan::ScanCache<'_> {
        scan::ScanCache::new(&self.catalog)
    }

    pub(crate) fn fix(&self, file: File<'_>, source: String, allowed: Applicability) -> Fixed {
        scan::fix_source(file, source, &self.catalog, allowed)
    }

    pub(crate) fn package_issues(&self, calls: &Calls) -> Result<Vec<Issue>> {
        self.environment.as_ref().map_or_else(
            || Ok(Vec::new()),
            |(venv, installed)| {
                package_check::missing(&self.catalog, venv, installed, &self.root, calls)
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
