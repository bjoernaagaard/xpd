//! Finds the optional Ruff and ty executables and runs them. Doctor never installs a tool: an
//! executable that is not in the project's venv or on `PATH` leaves its advice unverified.

use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::spec::Tool;
use crate::venv::Venv;

/// An executable of Ruff or ty located on disk.
#[derive(Debug, Clone)]
pub(crate) struct Installed {
    pub(crate) path: PathBuf,
}

/// One optional checker, found or not.
#[derive(Debug, Clone)]
pub(crate) struct Checker {
    pub(crate) installed: Option<Installed>,
    pub(crate) probe_error: Option<String>,
}

impl Checker {
    /// The checker in the venv of `root`, or else on `PATH`.
    pub(crate) fn find(tool: Tool, root: &Path) -> Self {
        let Some(path) = executable(tool.name(), root) else {
            return Self {
                installed: None,
                probe_error: None,
            };
        };
        let (installed, probe_error) = match Command::new(&path).arg("--version").output() {
            Ok(output) if output.status.success() => {
                let text = String::from_utf8_lossy(&output.stdout);
                if text.split_whitespace().nth(1).is_some() {
                    (Some(Installed { path }), None)
                } else {
                    (
                        None,
                        Some(format!(
                            "{} --version produced unrecognized output: {}",
                            path.display(),
                            text.trim()
                        )),
                    )
                }
            }
            Ok(output) => {
                let stderr = String::from_utf8_lossy(&output.stderr);
                let stderr = stderr.trim();
                let detail = if stderr.is_empty() {
                    format!("exited with {}", output.status)
                } else {
                    format!("exited with {}: {stderr}", output.status)
                };
                (
                    None,
                    Some(format!("{} --version failed ({detail})", path.display())),
                )
            }
            Err(error) => (
                None,
                Some(format!("{} --version failed: {error}", path.display())),
            ),
        };
        Self {
            installed,
            probe_error,
        }
    }
}

/// The executable `name` in the project's venv, or else the first on `PATH`.
fn executable(name: &str, root: &Path) -> Option<PathBuf> {
    let names = [name.to_owned(), format!("{name}.exe")];
    let venv = Venv::find_from(root).map(|venv| {
        let root = venv.root().to_path_buf();
        vec![root.join("bin"), root.join("Scripts")]
    });
    let path = env::var_os("PATH")
        .map(|path| env::split_paths(&path).collect::<Vec<_>>())
        .unwrap_or_default();
    venv.into_iter()
        .flatten()
        .chain(path)
        .flat_map(|dir| names.iter().map(move |name| dir.join(name)))
        .find(|candidate| candidate.is_file())
}
