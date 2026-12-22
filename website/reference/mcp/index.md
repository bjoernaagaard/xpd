Start `uvx xpd@latest mcp` to expose xpd's full static linter, fixer, audit loop, structural mapper, package indexer, API/rule/recipe search, equivalence verifier, discovery gate, rule catalog resources, and workflow prompts over the [Model Context Protocol](https://modelcontextprotocol.io) (`2026-07-28`, built natively in Rust on `rmcp`). Every tool runs in-process inside the `xpd` binary with self-contained server instructions and structured `next` guidance, requiring no external skill files. See [`xpd mcp`](../commands/mcp/) for server flags.

```sh
claude mcp add xpd -- uvx xpd@latest mcp
```

## How a call runs

Each tool validates that every file path stays inside the project root (`--root`, `XPD_MCP_ROOT`, client MCP roots when `XPD_MCP_USE_CLIENT_ROOTS` is set, or the working directory), executes the matching `xpd` analyzer in-process, and returns typed JSON (`structuredContent`).

```mermaid
sequenceDiagram
    participant Agent
    participant Server as xpd mcp (in-process)
    participant Engine as xpd analyzer
    Agent->>Server: audit(paths=["pipeline.py"], strict_clean=true)
    Server->>Server: Verify path stays inside project root
    Server->>Engine: collect_in(root, NextStepSurface::Mcp)
    Engine-->>Server: AuditReport with next.tool + next.arguments
    Server-->>Agent: Structured audit and next MCP call
```

## Errors

Paths outside the project root and invalid arguments return tool results with `isError: true` and a message that says what to change, so an agent can correct the call. An unknown tool name returns the JSON-RPC error `-32601`. Failing discovery gate checks return as normal structured results.
