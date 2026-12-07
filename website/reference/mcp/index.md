Start `xpd mcp` to expose xpd's API discovery gate and fix plan tools over the [Model Context Protocol](https://modelcontextprotocol.io) (FastMCP 4.2). Every tool delegates to the matching `xpd` binary, and agents continue to run lint, audit, search, and ledger commands in their shell. See [`xpd mcp`](../commands/mcp/) for server flags.

```sh
claude mcp add xpd -- uvx xpd mcp
```

## How a call runs

Each tool validates that every file path stays inside the project root (`--root`, `XPD_MCP_ROOT`, client MCP roots when `XPD_MCP_USE_CLIENT_ROOTS` is set, or the working directory), executes the matching `xpd` command, and returns typed JSON.

```mermaid
sequenceDiagram
    participant Agent
    participant Server as xpd mcp
    participant Binary as xpd binary
    Agent->>Server: fix_plan(paths=["pipeline.py"])
    Server->>Server: Verify path stays inside project root
    Server->>Binary: xpd check --plan --format json pipeline.py
    Binary-->>Server: JSON fix plans with typed holes
    Server-->>Agent: Structured plans to answer with fix_apply_plan
```

## Errors

Paths outside the project root and non-result binary failures return MCP tool errors with the command message. Failing discovery gate checks return as normal structured results.
