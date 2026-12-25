//! Finds the Python environment of a project and the packages installed in it.

use ruff_db::system::{System, SystemPath, SystemPathBuf};
use ty_site_packages::{PythonEnvironment, PythonVersionWithSource, SitePackagesDiscoveryError};

/// The Python environment that a project runs in. The default has no installed packages.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Environment {
    pub site_packages: Vec<SystemPathBuf>,
    pub python_version: PythonVersionWithSource,
}

/// Finds the environment of the project at `root` in the order that ty uses: `VIRTUAL_ENV`, Conda,
/// `.venv` in `root`, then the interpreter on `PATH`. Without any of them the result is the default.
pub fn discover_environment(
    system: &dyn System,
    root: &SystemPath,
) -> Result<Environment, SitePackagesDiscoveryError> {
    let Some(python) = PythonEnvironment::discover(Some(root), system)? else {
        return Ok(Environment::default());
    };
    let site_packages = python.site_packages_paths(system)?;
    let python_version = python
        .python_version_from_metadata()
        .cloned()
        .or_else(|| site_packages.python_version_from_layout())
        .unwrap_or_default();
    Ok(Environment {
        site_packages: site_packages.into_vec(),
        python_version,
    })
}

#[cfg(test)]
mod tests {
    use ruff_db::system::TestSystem;
    use ruff_python_ast::PythonVersion;

    use super::*;

    #[test]
    fn a_project_virtual_environment_gives_its_packages_and_version() {
        let system = TestSystem::default();
        system
            .memory_file_system()
            .write_files_all([
                ("/base/bin/python3.13", ""),
                (
                    "/app/.venv/pyvenv.cfg",
                    "home = /base/bin\nversion = 3.13.1\n",
                ),
                (
                    "/app/.venv/lib/python3.13/site-packages/pandas/__init__.py",
                    "",
                ),
            ])
            .unwrap();
        let found = discover_environment(&system, SystemPath::new("/app")).unwrap();
        assert_eq!(
            found.site_packages,
            [SystemPathBuf::from(
                "/app/.venv/lib/python3.13/site-packages"
            )]
        );
        assert_eq!(found.python_version.version, PythonVersion::PY313);
    }

    #[test]
    fn a_project_without_an_environment_gets_the_default() {
        let system = TestSystem::default();
        assert_eq!(
            discover_environment(&system, SystemPath::new("/app")).unwrap(),
            Environment::default()
        );
    }
}
