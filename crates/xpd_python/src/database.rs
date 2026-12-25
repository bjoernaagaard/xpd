//! The database that ty reads files, search paths and settings through.
//!
//! It lives here because `ty_python_semantic::Db` needs a local type.

use std::io;
use std::sync::Arc;

use ruff_db::diagnostic::Diagnostic;
use ruff_db::files::{File, Files};
use ruff_db::system::{System, SystemPath};
use ruff_db::vendored::VendoredFileSystem;
use salsa::Database;
use ty_module_resolver::{FallibleStrategy, SearchPathSettings, SearchPathSettingsError};
use ty_python_core::ProgramFile;
use ty_python_core::platform::PythonPlatform;
use ty_python_core::program::{Program, ProgramSettings};
use ty_python_semantic::dependency::DependencyMetadata;
use ty_python_semantic::lint::{LintRegistry, RuleSelection};
use ty_python_semantic::{AnalysisSettings, PythonVersionWithSource, default_lint_registry};
use xpd_db::{Environment, OverlaySystem, ProjectInput};

/// What a query needs to ask both about the project and about its code.
#[salsa::db]
pub trait Db: ty_python_semantic::Db + xpd_db::Db {}

/// Everything that queries about one Python project read. A clone is a cheap handle for another
/// thread, and a write waits until every clone is dropped.
#[salsa::db]
#[derive(Clone)]
pub struct ProjectDatabase {
    storage: salsa::Storage<Self>,
    files: Arc<Files>,
    system: OverlaySystem,
    /// Set for the whole life of the database, except while [`ProjectDatabase::new`] runs.
    project: Option<ProjectInput>,
    rules: Arc<RuleSelection>,
    analysis: Arc<AnalysisSettings>,
}

impl ProjectDatabase {
    /// Opens the project at `root` with the packages of `environment`. The project's own imports
    /// resolve from `root` and from its `src` and `python` folders.
    pub fn new(
        system: OverlaySystem,
        root: &SystemPath,
        environment: Environment,
    ) -> Result<Self, SearchPathSettingsError> {
        let sources = std::iter::once(root.to_path_buf())
            .chain(["src", "python"].map(|folder| root.join(folder)))
            .filter(|folder| system.is_directory(folder))
            .collect();
        let search_paths = SearchPathSettings {
            site_packages_paths: environment.site_packages,
            ..SearchPathSettings::new(sources)
        }
        .to_search_paths(&system, ty_vendored::file_system(), &FallibleStrategy)?;
        let mut db = Self {
            storage: salsa::Storage::default(),
            files: Arc::default(),
            system,
            project: None,
            rules: Arc::new(RuleSelection::from_registry(default_lint_registry())),
            analysis: Arc::default(),
        };
        search_paths.try_register_static_roots(&db);
        db.project = Some(ProjectInput::new(
            &db,
            root.to_path_buf(),
            search_paths,
            environment.python_version,
        ));
        Ok(db)
    }

    /// Answers later queries about `path` from `text`, or from the file itself when it is `None`.
    pub fn set_text(&mut self, path: &SystemPath, text: Option<&str>) -> io::Result<()> {
        self.trigger_cancellation();
        match text {
            Some(text) => self.system.set(path, text)?,
            None => self.system.clear(path)?,
        }
        File::sync_path(self, path);
        Ok(())
    }

    fn input(&self) -> ProjectInput {
        self.project
            .expect("ProjectDatabase::new sets the project before it returns")
    }
}

#[salsa::tracked(returns(copy))]
fn project_program(db: &dyn ty_python_core::Db, project: ProjectInput) -> Program<'_> {
    Program::from_settings(
        db,
        &ProgramSettings {
            python_version: project.python_version(db).clone(),
            python_platform: PythonPlatform::default(),
            search_paths: project.search_paths(db).clone(),
            python_environment: Ok(None),
        },
    )
}

#[salsa::db]
impl salsa::Database for ProjectDatabase {}

#[salsa::db]
impl ruff_db::Db for ProjectDatabase {
    fn vendored(&self) -> &VendoredFileSystem {
        ty_vendored::file_system()
    }

    fn system(&self) -> &dyn System {
        &self.system
    }

    fn files(&self) -> &Files {
        &self.files
    }
}

#[salsa::db]
impl Db for ProjectDatabase {}

#[salsa::db]
impl ty_module_resolver::Db for ProjectDatabase {}

#[salsa::db]
impl xpd_db::Db for ProjectDatabase {
    fn project(&self) -> ProjectInput {
        self.input()
    }
}

#[salsa::db]
impl ty_python_core::Db for ProjectDatabase {
    fn should_check_file(&self, _file: File) -> bool {
        false
    }
}

#[salsa::db]
impl ty_python_semantic::Db for ProjectDatabase {
    fn check_file(&self, _file: File) -> Vec<Diagnostic> {
        Vec::new()
    }

    fn program_file(&self, file: File) -> ProgramFile<'_> {
        project_program(self, self.input()).program_file(self, file)
    }

    fn project_root(&self, _file: File) -> &SystemPath {
        self.input().root(self)
    }

    fn python_version_with_source(&self, _file: File) -> &PythonVersionWithSource {
        self.input().python_version(self)
    }

    fn rule_selection(&self, _file: File) -> &RuleSelection {
        &self.rules
    }

    fn lint_registry(&self) -> &LintRegistry {
        default_lint_registry()
    }

    fn analysis_settings(&self, _file: File) -> &AnalysisSettings {
        &self.analysis
    }

    fn dependency_metadata(&self, _file: File) -> Option<&DependencyMetadata> {
        None
    }

    fn verbose(&self) -> bool {
        false
    }

    fn is_open_file(&self, _file: File) -> bool {
        false
    }

    fn dyn_clone(&self) -> Box<dyn ty_python_semantic::Db> {
        Box::new(self.clone())
    }
}
