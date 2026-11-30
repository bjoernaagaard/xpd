# Pin the packages of the MCP server narrowly

Status. Accepted.

The MCP server, `xpd mcp`, needs FastMCP with its tasks extra. FastMCP stays within one minor release, because a new minor release can change what the server registers.

Evidence. See `dependencies` in `pyproject.toml`.
