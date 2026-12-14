# Native in-process MCP server on `rmcp`

Status. Accepted (supersedes the earlier Python FastMCP wrapper).

The MCP server, `xpd mcp`, runs natively in-process inside the Rust binary on `rmcp` (`3.13.0`, minimal features `server`, `transport-io`, `transport-streamable-http-server`). Every tool, resource, prompt, completion, and SEP-2663 task executes directly against the same Rust analyzers as the CLI without spawning a Python MCP host or separate CLI subprocesses.

Evidence. See `rmcp` in `Cargo.toml` and `src/mcp/`.

`fix_apply_plan` edits local project files through libcst validation and a rollback journal without executing user code or making network calls. It is annotated as local and non-destructive (`readOnlyHint=false`, `destructiveHint=false`, `idempotentHint=false`, `openWorldHint=false`) via `edits_files_annotations()` in `src/mcp/tools.rs`, enforced by `.github/scripts/check_protocol_surfaces.py`.
