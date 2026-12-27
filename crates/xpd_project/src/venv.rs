//! The project's Python virtual environment. `profile` and `equiv` run its Python, and `check`
//! reads the installed versions from it without starting Python.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::version::Version;

/// A Python virtual environment folder.
#[derive(Debug, Clone)]
pub struct Venv {
    root: PathBuf,
}

impl Venv {
    /// The nearest `.venv` above the working directory, or else the venv in `$VIRTUAL_ENV`. A
    /// project's own `.venv` wins over an activated venv of another project, as in `uv run`.
    pub fn find() -> Option<Self> {
        env::current_dir()
            .ok()
            .and_then(|dir| Self::above(&dir))
            .or_else(Self::active)
    }

    /// The nearest `.venv` in or above `dir`, or else the venv in `$VIRTUAL_ENV`. The language
    /// server starts from the folder of the project and not from its own working directory.
    pub fn find_from(dir: &Path) -> Option<Self> {
        Self::above(dir).or_else(Self::active)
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
    pub fn root(&self) -> &Path {
        &self.root
    }

    fn python(&self) -> Option<PathBuf> {
        ["bin/python", "Scripts/python.exe"]
            .map(|rel| self.root.join(rel))
            .into_iter()
            .find(|python| python.is_file())
    }

    /// Lists what is installed, from the `<name>-<version>.dist-info` folders.
    pub fn distributions(&self) -> Distributions {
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
    pub fn site_dirs(&self) -> Vec<PathBuf> {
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
pub struct Distributions {
    found: Vec<Distribution>,
}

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
    pub fn version(&self, name: &str) -> Option<&Version> {
        let name = normalized(name);
        self.found
            .iter()
            .find(|dist| dist.name == name)
            .or_else(|| self.found.iter().find(|dist| dist.installs(&name)))
            .map(|dist| &dist.version)
    }

    /// The console scripts and plugin entry points that the distribution `name` registers,
    /// `None` when the venv lacks it.
    pub fn entry_points_of(&self, name: &str) -> Option<DistEntryPoints> {
        let name = normalized(name);
        self.found
            .iter()
            .find(|dist| dist.name == name)
            .map(|dist| entry_points(&dist.dist_info))
    }

    /// The importable names that the distribution `name` installs, `None` when the venv lacks it.
    pub fn modules_of(&self, name: &str) -> Option<&[String]> {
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

/// What a distribution's `entry_points.txt` registers.
#[derive(Debug, Default)]
pub struct DistEntryPoints {
    /// The commands in `[console_scripts]` and `[gui_scripts]`, such as `dg`.
    pub scripts: Vec<String>,
    /// Whether any other group, such as `pytest11`, registers a plugin that a host loads.
    pub plugin: bool,
}

fn entry_points(dist_info: &Path) -> DistEntryPoints {
    let text = fs::read_to_string(dist_info.join("entry_points.txt")).unwrap_or_default();
    let mut found = DistEntryPoints::default();
    let mut group = "";
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with(['#', ';']) {
            continue;
        }
        if let Some(name) = line
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
        {
            group = name.trim();
        } else if matches!(group, "console_scripts" | "gui_scripts") {
            if let Some((script, _)) = line.split_once('=') {
                found.scripts.push(script.trim().to_owned());
            }
        } else {
            found.plugin = true;
        }
    }
    found
}

/// The importable names a distribution installs. An editable install (PEP 610 `direct_url.json`
/// with `dir_info.editable`) installs the packages of its source tree. Otherwise `top_level.txt`
/// lists them when the wheel has one. A wheel built without setuptools, such as scikit-learn's,
/// has none, so the first part of each path in `RECORD` gives them, without the `_editable*`
/// import hooks that build backends add.
fn top_level_modules(dist_info: &Path) -> Vec<String> {
    if let Some(source) = editable_source(dist_info) {
        return source_packages(&source);
    }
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
    modules.retain(|module| !module.starts_with("_editable") && !module.starts_with("__editable"));
    modules.sort_unstable();
    modules.dedup();
    modules
}

/// The source folder of an editable install, from the `file://` URL in `direct_url.json`.
fn editable_source(dist_info: &Path) -> Option<PathBuf> {
    let text = fs::read_to_string(dist_info.join("direct_url.json")).ok()?;
    let direct: serde_json::Value = serde_json::from_str(&text).ok()?;
    if direct["dir_info"]["editable"].as_bool() != Some(true) {
        return None;
    }
    let url = direct["url"].as_str()?;
    let (scheme, address) = url.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("file") {
        return None;
    }
    let (host, path) = address.split_at(address.find('/')?);
    let path = path.split(['?', '#']).next()?;
    let decoded = percent_encoding::percent_decode_str(path)
        .decode_utf8()
        .ok()?;
    let local = host.is_empty() || host.eq_ignore_ascii_case("localhost");
    if !cfg!(windows) {
        return local.then(|| PathBuf::from(decoded.as_ref()));
    }
    let path = if local {
        decoded
            .strip_prefix('/')
            .filter(|rest| rest.as_bytes().get(1) == Some(&b':'))
            .unwrap_or(&decoded)
            .to_owned()
    } else {
        format!("//{host}{decoded}")
    };
    Some(PathBuf::from(path.replace('/', "\\")))
}

/// The top-level import packages of a source tree: the folders with an `__init__.py` (and the
/// modules) in `src/`, or else the folders with an `__init__.py` at its root. A missing tree
/// yields none, so the dependency is skipped rather than guessed.
fn source_packages(source: &Path) -> Vec<String> {
    let src = source.join("src");
    let (base, modules_too) = if src.is_dir() {
        (src, true)
    } else {
        (source.to_path_buf(), false)
    };
    let Ok(entries) = fs::read_dir(&base) else {
        return Vec::new();
    };
    let mut packages: Vec<String> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let name = path.file_name()?.to_str()?;
            if path.join("__init__.py").is_file() {
                Some(name.to_owned())
            } else if modules_too && path.is_file() {
                name.strip_suffix(".py").map(str::to_owned)
            } else {
                None
            }
        })
        .collect();
    packages.sort_unstable();
    packages
}

/// Distribution names compare without case, and `-`, `.` and `_` count as the same character.
pub fn normalized(name: &str) -> String {
    name.to_ascii_lowercase().replace(['-', '.'], "_")
}

/// The Python that `profile` and `equiv` run: the venv's, or else `python3` on `PATH`.
pub fn project_python() -> PathBuf {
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
pub fn project_python_from(dir: &Path) -> PathBuf {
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
