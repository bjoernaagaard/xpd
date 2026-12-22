//! Project root from MCP client Roots, which SEP-2577 deprecates.
//!
//! Only `XPD_MCP_USE_CLIENT_ROOTS` selects this path, and only on stdio. Prefer `--root` or
//! `XPD_MCP_ROOT`. Every use of the deprecated `rmcp` Roots types stays in this module, so it can
//! go when `rmcp` drops them.

use std::collections::BTreeMap;

use anyhow::{Context as _, Result, bail};
use rmcp::RoleServer;
use rmcp::model::{
    InputRequest, InputRequiredResult, InputResponses, ListRootsRequest, ListRootsResult,
    ProtocolVersion,
};
use rmcp::service::RequestContext;

use super::root::{ProjectRoot, RootResolution};

const ROOTS_INPUT_KEY: &str = "project_roots";
const NO_ROOTS_MSG: &str = "xpd does not know the project root, because the client names no folder as a root. Start the server with --root or XPD_MCP_ROOT.";

/// Asks the client for its roots, through MRTR on `2026-07-28` and `roots/list` on older versions.
///
/// # Errors
///
/// Returns an error if client roots cannot be retrieved or contain no local directory.
pub(super) async fn resolve(
    context: &RequestContext<RoleServer>,
    input_responses: Option<&InputResponses>,
) -> Result<RootResolution> {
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

fn uses_mrtr(context: &RequestContext<RoleServer>) -> bool {
    context
        .protocol_version()
        .is_some_and(|v| v.as_str() >= ProtocolVersion::V_2026_07_28.as_str())
}

fn first_local_root(listed: &ListRootsResult) -> Result<ProjectRoot> {
    for entry in &listed.roots {
        if let Some(dir) = crate::lsp::uri::parse_path(&entry.uri).filter(|dir| dir.is_dir()) {
            return ProjectRoot::at(&dir);
        }
    }
    bail!("{NO_ROOTS_MSG}")
}
