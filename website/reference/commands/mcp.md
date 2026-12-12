Use `xpd mcp` to give a coding agent xpd's tools, rule resources, embedded skills, and prompts through the Model Context Protocol (`2026-07-28`, backward-compatible through `2024-11-05`). The server runs natively inside the `xpd` binary with zero Python runtime dependencies. The [MCP server reference](../../mcp/) lists its tools, resources and prompts.

## Examples

```sh
claude mcp add xpd -- uvx xpd@latest mcp
uvx xpd@latest mcp --transport http --port 8000
```

Set `XPD_MCP_AUTH_TOKEN` when binding `--transport http` to a non-loopback `--host`.

```console
$ uvx xpd@latest mcp --help
Start the native Rust MCP server (stdio by default, or Streamable HTTP with `--transport http`)

Usage: xpd mcp [OPTIONS]
...
```

## Exit status

Exits 0 after the transport closes cleanly, or 1 when configuration, root resolution, or listener startup fails.
