//! The project's Python virtual environment. `profile` and `equiv` run its Python, and `check`
//! reads the installed versions from it without starting Python.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::version::Version;

/// A Python virtual environment folder.
#[derive(Debug)]
pub(crate) struct Venv {
    root: PathBuf,
}

impl Venv {
    /// The venv in `$VIRTUAL_ENV`, or else the nearest `.venv` above the working directory.
    pub(crate) fn find() -> Option<Self> {
        Self::active().or_else(|| Self::above(&env::current_dir().ok()?))
    }

    /// The venv in `$VIRTUAL_ENV`, or else the nearest `.venv` in or above `dir`. The language
    /// server starts from the folder of the project and not from its own working directory.
    pub(crate) fn find_from(dir: &Path) -> Option<Self> {
        Self::active().or_else(|| Self::above(dir))
    }

    fn active() -> Option<Self> {
        let root = env::var_os("VIRTUAL_ENV")?;
        Some(Self { root: root.into() })
    }

    fn above(dir: &Path) -> Option<Self> {
        dir.ancestors()
            .map(|dir| dir.join(".venv"))
            .find(|root| root.is_dir())
            .map(|root| Self { root })
    }

    /// The venv folder. The folder that holds it is the project.
    pub(crate) fn root(&self) -> &Path {
        &self.root
    }

    fn python(&self) -> Option<PathBuf> {
        ["bin/python", "Scripts/python.exe"]
            .map(|rel| self.root.join(rel))
            .into_iter()
            .find(|python| python.is_file())
    }

    /// Lists what is installed, from the `<name>-<version>.dist-info` folders.
    pub(crate) fn distributions(&self) -> Distributions {
        let mut dist_infos: Vec<PathBuf> = self
            .site_dirs()
            .iter()
            .filter_map(|dir| fs::read_dir(dir).ok())
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .collect();
        dist_infos.sort();
        let found = dist_infos
            .into_iter()
            .filter_map(|dist_info| {
                let folder = dist_info
                    .file_name()?
                    .to_str()?
                    .strip_suffix(".dist-info")?;
                let (name, version) = folder.split_once('-')?;
                Some(Distribution {
                    name: normalized(name),
                    version: version.parse().ok()?,
                    dist_info,
                    modules: OnceLock::new(),
                })
            })
            .collect();
        Distributions { found }
    }

    /// `Lib/site-packages` on Windows, `lib/python3.x/site-packages` elsewhere, and
    /// `lib64/python3.x/site-packages`, where Fedora and similar systems put compiled packages.
    pub(crate) fn site_dirs(&self) -> Vec<PathBuf> {
        let mut dirs = vec![self.root.join("Lib").join("site-packages")];
        for lib in ["lib", "lib64"] {
            if let Ok(entries) = fs::read_dir(self.root.join(lib)) {
                dirs.extend(entries.flatten().map(|e| e.path().join("site-packages")));
            }
        }
        dirs
    }
}

/// What a venv has installed.
#[derive(Debug)]
pub(crate) struct Distributions {
    found: Vec<Distribution>,
}

/// One installed distribution.
#[derive(Debug)]
struct Distribution {
    /// Normalized, such as `pandas_stubs`.
    name: String,
    version: Version,
    dist_info: PathBuf,
    /// The modules it installs, read on the first lookup by module name.
    modules: OnceLock<Vec<String>>,
}

impl Distributions {
    /// The installed version of `name`, which is a distribution name such as `pandas-stubs`, or
    /// a module name that a distribution installs, as scikit-learn installs `sklearn`. A
    /// distribution name wins over a module name.
    pub(crate) fn version(&self, name: &str) -> Option<&Version> {
        let name = normalized(name);
        self.found
            .iter()
            .find(|dist| dist.name == name)
            .or_else(|| self.found.iter().find(|dist| dist.installs(&name)))
            .map(|dist| &dist.version)
    }

    /// The importable names that the distribution `name` installs, `None` when the venv lacks it.
    pub(crate) fn modules_of(&self, name: &str) -> Option<&[String]> {
        let name = normalized(name);
        self.found
            .iter()
            .find(|dist| dist.name == name)
            .map(|dist| {
                dist.modules
                    .get_or_init(|| top_level_modules(&dist.dist_info))
                    .as_slice()
            })
    }
}

impl Distribution {
    fn installs(&self, module: &str) -> bool {
        self.modules
            .get_or_init(|| top_level_modules(&self.dist_info))
            .iter()
            .any(|found| found == module)
    }
}

/// The importable names a distribution installs. `top_level.txt` lists them when the wheel has
/// one. A wheel built without setuptools, such as scikit-learn's, has none, so the first part of
/// each path in `RECORD` gives them.
fn top_level_modules(dist_info: &Path) -> Vec<String> {
    if let Ok(text) = fs::read_to_string(dist_info.join("top_level.txt")) {
        return text.lines().map(|line| line.trim().to_owned()).collect();
    }
    let record = fs::read_to_string(dist_info.join("RECORD")).unwrap_or_default();
    let mut modules: Vec<String> = record
        .lines()
        .filter_map(|line| {
            let path = line.split(',').next()?;
            let (first, rest) = path.split_once('/').unwrap_or((path, ""));
            if rest.is_empty() {
                first.strip_suffix(".py").map(str::to_owned)
            } else {
                Some(first.to_owned())
            }
        })
        .collect();
    modules.sort_unstable();
    modules.dedup();
    modules
}

/// Distribution names compare without case, and `-`, `.` and `_` count as the same character.
pub(crate) fn normalized(name: &str) -> String {
    name.to_ascii_lowercase().replace(['-', '.'], "_")
}

/// The Python that `profile` and `equiv` run: the venv's, or else `python3` on `PATH`.
pub(crate) fn project_python() -> PathBuf {
    env::current_dir().ok().map_or_else(
        || {
            Venv::find()
                .and_then(|venv| venv.python())
                .or_else(path_python)
                .unwrap_or_else(|| PathBuf::from("python3"))
        },
        |dir| project_python_from(&dir),
    )
}

/// The Python interpreter for a specific project directory: its venv's, or else `python3` on `PATH`.
pub(crate) fn project_python_from(dir: &Path) -> PathBuf {
    Venv::find_from(dir)
        .and_then(|venv| venv.python())
        .or_else(path_python)
        .unwrap_or_else(|| PathBuf::from("python3"))
}

fn path_python() -> Option<PathBuf> {
    let path = env::var_os("PATH")?;
    env::split_paths(&path)
        .flat_map(|dir| ["python3", "python3.exe"].map(|name| dir.join(name)))
        .find(|python| python.is_file())
}
