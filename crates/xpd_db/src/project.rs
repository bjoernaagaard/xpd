//! The project that a database answers questions about.

use ruff_db::system::SystemPathBuf;
use ty_module_resolver::SearchPaths;
use ty_site_packages::PythonVersionWithSource;

/// The facts about one project that every query may read. Changing a field through its setter
/// invalidates only the results that read it.
#[salsa::input(debug)]
pub struct ProjectInput {
    #[returns(ref)]
    pub root: SystemPathBuf,
    /// Where imports resolve, in order: the project, the standard library, installed packages.
    #[returns(ref)]
    pub search_paths: SearchPaths,
    #[returns(ref)]
    pub python_version: PythonVersionWithSource,
}

/// A database that knows its project.
#[salsa::db]
pub trait Db: ty_module_resolver::Db {
    fn project(&self) -> ProjectInput;
}
