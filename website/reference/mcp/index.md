Start `xpd mcp` to expose xpd's API discovery gate and ManimGX animation tools over the [Model Context Protocol](https://modelcontextprotocol.io) (FastMCP 4.2). Every tool delegates to the matching `xpd` binary, and agents continue to run lint, audit, search, and ledger commands in their shell. See [`xpd mcp`](../commands/mcp/) for server flags.

```sh
claude mcp add xpd -- uvx xpd mcp
```

## How a call runs

Each tool validates that every file path stays inside the project root (`--root`, `XPD_MCP_ROOT`, client MCP roots when `PLUGIN_ROOT` is set, or the working directory), executes the matching `xpd` command, and returns typed JSON or media artifacts.

```mermaid
sequenceDiagram
    participant Agent
    participant Server as xpd mcp
    participant Binary as xpd binary
    Agent->>Server: animate_render(scene="CacheMiss", source="cache_miss.py")
    Server->>Server: Verify path stays inside project root
    Server->>Binary: xpd animate render --json --profile=preview -- cache_miss.py CacheMiss
    Binary-->>Server: JSON render manifest and job ID
    Server-->>Agent: Structured render result and resource URIs
```

## Errors and background tasks

Paths outside the project root and non-result binary failures return MCP tool errors with the command message. Failing discovery gate checks return as normal structured results. Clients can run `animate_render` as a background task with progress updates.
