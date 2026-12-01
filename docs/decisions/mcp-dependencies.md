# Pin the packages of the MCP server narrowly

Status. Accepted.

The MCP server, `xpd mcp`, needs FastMCP with its tasks extra. FastMCP stays within one minor release, because a new minor release can change what the server registers.

Evidence. See `dependencies` in `pyproject.toml`.

`xpd mcp` resolves the executable to its real path before selecting Python from the same directory. This keeps the wheel launcher paired with its interpreter when an installer exposes xpd through a symbolic link. See `src/mcp.rs`.
