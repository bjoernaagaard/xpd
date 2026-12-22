//! Project root resolution and path-boundary enforcement for `xpd mcp`.
//!
//! Every local path passed by an MCP client must resolve inside the active project root,
//! whether configured via `--root` / `XPD_MCP_ROOT`, client roots (`XPD_MCP_USE_CLIENT_ROOTS`),
//! or the working directory.

use std::path::{Component, Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use rmcp::RoleServer;
use rmcp::model::{InputRequiredResult, InputResponses};
use rmcp::service::RequestContext;

use super::client_roots;

/// Canonicalized project directory bounding all local file reads and writes.
#[derive(Debug, Clone)]
pub(crate) struct ProjectRoot {
    path: PathBuf,
}

impl ProjectRoot {
    /// Canonicalizes an existing directory as the project root.
    ///
    /// # Errors
    ///
    /// Returns an error if `path` does not exist or is not a directory.
    pub(crate) fn at(path: &Path) -> Result<Self> {
        let canonical = path
            .canonicalize()
            .with_context(|| format!("xpd-mcp: invalid project root '{}'", path.display()))?;
        if !canonical.is_dir() {
            bail!(
                "xpd-mcp: project root '{}' is not a directory",
                canonical.display()
            );
        }
        Ok(Self { path: canonical })
    }

    /// Returns the canonical root path.
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// Resolves `raw` inside this root and returns its relative POSIX path (`"."` for the root).
    ///
    /// # Errors
    ///
    /// Returns an error if `raw` escapes the project root or cannot be canonicalized.
    pub(crate) fn relative_inside(&self, raw: &str) -> Result<String> {
        let candidate = if Path::new(raw).is_absolute() {
            PathBuf::from(raw)
        } else {
            self.path.join(raw)
        };
        let normalized = canonicalize_allowing_missing(&candidate)?;
        let Ok(rel) = normalized.strip_prefix(&self.path) else {
            bail!(
                "{raw} is outside the project root {}. Pass a path inside it.",
                self.path.display()
            );
        };
        if rel.as_os_str().is_empty() {
            return Ok(".".to_owned());
        }
        let parts: Vec<String> = rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect();
        Ok(parts.join("/"))
    }

    /// Validates and normalizes every path in `paths` relative to this root.
    ///
    /// # Errors
    ///
    /// Returns an error if any path resolves outside the project root.
    pub(crate) fn all_inside(&self, paths: &[String]) -> Result<Vec<String>> {
        paths.iter().map(|raw| self.relative_inside(raw)).collect()
    }
}

/// Strategy determining where a request's project root comes from.
#[derive(Debug, Clone)]
pub(crate) enum ProjectPolicy {
    /// Folder from `--root`, `XPD_MCP_ROOT` or the working directory.
    Fixed(ProjectRoot),
    /// Deprecated by SEP-2577: folder from MCP client roots, set by `XPD_MCP_USE_CLIENT_ROOTS`.
    ClientRoots,
}

/// Outcome of resolving a project root for an incoming MCP request.
#[derive(Debug)]
pub(crate) enum RootResolution {
    Ready(ProjectRoot),
    InputRequired(InputRequiredResult),
}

impl ProjectPolicy {
    /// Returns the fixed project root when configured without client roots.
    pub(crate) fn fixed_root(&self) -> Option<&ProjectRoot> {
        match self {
            Self::Fixed(root) => Some(root),
            Self::ClientRoots => None,
        }
    }

    /// Resolves the project root, requesting `roots/list` via MRTR (`2026-07-28`)
    /// or legacy server-to-client request (`<= 2025-11-25`) when configured for client roots.
    ///
    /// # Errors
    ///
    /// Returns an error if client roots cannot be retrieved or contain no local directory.
    pub(crate) async fn resolve(
        &self,
        context: &RequestContext<RoleServer>,
        input_responses: Option<&InputResponses>,
    ) -> Result<RootResolution> {
        match self {
            Self::Fixed(root) => Ok(RootResolution::Ready(root.clone())),
            Self::ClientRoots => client_roots::resolve(context, input_responses).await,
        }
    }
}

fn canonicalize_allowing_missing(path: &Path) -> Result<PathBuf> {
    if let Ok(canon) = path.canonicalize() {
        return Ok(canon);
    }
    let mut existing = path.to_path_buf();
    let mut tail: Vec<std::ffi::OsString> = Vec::new();
    while !existing.exists() {
        let Some(name) = existing.file_name() else {
            bail!("xpd-mcp: cannot resolve path '{}'", path.display());
        };
        tail.push(name.to_os_string());
        if !existing.pop() {
            bail!("xpd-mcp: cannot resolve path '{}'", path.display());
        }
    }
    let mut resolved = existing
        .canonicalize()
        .with_context(|| format!("xpd-mcp: cannot canonicalize '{}'", existing.display()))?;
    for part in tail.into_iter().rev() {
        match Path::new(&part).components().next() {
            Some(Component::ParentDir) => {
                resolved.pop();
            }
            Some(Component::CurDir) | None => {}
            _ => resolved.push(part),
        }
    }
    Ok(resolved)
}
