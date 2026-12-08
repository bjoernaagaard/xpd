//! Project root resolution and path-boundary enforcement for `xpd mcp`.
//!
//! Every local path passed by an MCP client must resolve inside the active project root,
//! whether configured via `--root` / `XPD_MCP_ROOT`, client roots (`XPD_MCP_USE_CLIENT_ROOTS`),
//! or the working directory.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use percent_encoding::percent_decode_str;
use rmcp::RoleServer;
#[expect(
    deprecated,
    reason = "supports client roots on both MCP 2026-07-28 MRTR and legacy <= 2025-11-25 sessions"
)]
use rmcp::model::{
    InputRequest, InputRequiredResult, InputResponses, ListRootsRequest, ListRootsResult,
    ProtocolVersion,
};
use rmcp::service::RequestContext;

const ROOTS_INPUT_KEY: &str = "project_roots";
const NO_ROOTS_MSG: &str = "xpd does not know the project root, because the client names no folder as a root. Start the server with --root or XPD_MCP_ROOT.";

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
    Fixed(ProjectRoot),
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
    #[expect(
        deprecated,
        reason = "supports client roots on both MCP 2026-07-28 MRTR and legacy <= 2025-11-25 sessions"
    )]
    pub(crate) async fn resolve(
        &self,
        context: &RequestContext<RoleServer>,
        input_responses: Option<&InputResponses>,
    ) -> Result<RootResolution> {
        match self {
            Self::Fixed(root) => Ok(RootResolution::Ready(root.clone())),
            Self::ClientRoots => {
                if uses_mrtr(context) {
                    let Some(val) = input_responses.and_then(|map| map.get(ROOTS_INPUT_KEY)) else {
                        let mut requests = BTreeMap::new();
                        requests.insert(
                            ROOTS_INPUT_KEY.to_owned(),
                            InputRequest::ListRoots(ListRootsRequest::default()),
                        );
                        return Ok(RootResolution::InputRequired(InputRequiredResult::new(
                            Some(requests),
                            None,
                        )));
                    };
                    let listed: ListRootsResult = serde_json::from_value(val.clone())
                        .context("xpd-mcp: invalid roots/list response in inputResponses")?;
                    Ok(RootResolution::Ready(first_local_root(&listed)?))
                } else {
                    let listed = context
                        .peer
                        .list_roots()
                        .await
                        .map_err(|err| anyhow::anyhow!("{NO_ROOTS_MSG} ({err})"))?;
                    Ok(RootResolution::Ready(first_local_root(&listed)?))
                }
            }
        }
    }
}

fn uses_mrtr(context: &RequestContext<RoleServer>) -> bool {
    context
        .protocol_version()
        .is_some_and(|v| v.as_str() >= ProtocolVersion::V_2026_07_28.as_str())
}

#[expect(
    deprecated,
    reason = "reads Root::uri from ListRootsResult for client root resolution"
)]
fn first_local_root(listed: &ListRootsResult) -> Result<ProjectRoot> {
    for entry in &listed.roots {
        if let Some(dir) = file_uri_to_dir(&entry.uri) {
            return ProjectRoot::at(&dir);
        }
    }
    bail!("{NO_ROOTS_MSG}")
}

fn file_uri_to_dir(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let raw_path = rest.strip_prefix("localhost").unwrap_or(rest);
    if !raw_path.starts_with('/') {
        return None;
    }
    let decoded = percent_decode_str(raw_path).decode_utf8().ok()?;
    let path = PathBuf::from(decoded.as_ref());
    path.is_dir().then_some(path)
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
