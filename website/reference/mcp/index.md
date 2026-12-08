Start `xpd mcp` to expose xpd's API discovery gate, fix plan tools, rule catalog resources, prompts, and embedded SEP-2640 skills over the [Model Context Protocol](https://modelcontextprotocol.io) (`2026-07-28`, built natively in Rust on `rmcp`). Every tool runs in-process inside the `xpd` binary with zero subprocess spawning, and agents continue to run lint, audit, search, and ledger commands in their shell. See [`xpd mcp`](../commands/mcp/) for server flags.

```sh
claude mcp add xpd -- uvx xpd mcp
```

## How a call runs

Each tool validates that every file path stays inside the project root (`--root`, `XPD_MCP_ROOT`, client MCP roots when `XPD_MCP_USE_CLIENT_ROOTS` is set, or the working directory), executes the matching `xpd` analyzer in-process, and returns typed JSON (`structuredContent`).

```mermaid
sequenceDiagram
    participant Agent
    participant Server as xpd mcp (in-process)
    participant Engine as xpd analyzer
    Agent->>Server: fix_plan(paths=["pipeline.py"])
    Server->>Server: Verify path stays inside project root
    Server->>Engine: collect_plans(root, ["pipeline.py"])
    Engine-->>Server: Typed fix plans with holes
    Server-->>Agent: Structured plans to answer with fix_apply_plan
```

## Errors

Paths outside the project root and invalid arguments return MCP errors. Failing discovery gate checks return as normal structured results.
