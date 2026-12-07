# Pin the packages of the MCP server narrowly

Status. Accepted.

The MCP server, `xpd mcp`, needs FastMCP with its tasks extra. FastMCP stays within one minor release, because a new minor release can change what the server registers.

Evidence. See `dependencies` in `pyproject.toml`.

`xpd mcp` resolves the executable to its real path before selecting Python from the same directory. This keeps the wheel launcher paired with its interpreter when an installer exposes xpd through a symbolic link. See `src/mcp.rs`.

`fix_apply_plan` edits local project files through libcst validation and a rollback journal without executing user code or making network calls. It is annotated with `EDITS_FILES` (`readOnlyHint=False`, `destructiveHint=False`, `idempotentHint=False`, `openWorldHint=False`) in `python/xpd/mcp/root.py`, enforced by `.github/scripts/check_protocol_surfaces.py`.
