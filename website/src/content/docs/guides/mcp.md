---
title: Connect an agent with MCP
description: Add xpd's MCP server to Claude Code or another client, pick the project root, and expose xpd's discovery gate and fix plan tools.
sidebar:
  order: 2
---

Run `claude mcp add xpd -- uvx xpd@latest mcp` to expose xpd's 3 MCP tools for API discovery gates and fix plans, alongside workflow prompts and rule and skill resources. Standard lint, audit, search, and ledger commands stay in the agent's shell, and the server delegates every tool call to the matching `xpd` binary.

```mermaid
sequenceDiagram
    participant Agent
    participant Server as xpd mcp
    participant Binary as xpd binary
    Agent->>Server: fix_plan(paths=["pipeline.py"])
    Server->>Server: Validate path stays inside project root
    Server->>Binary: xpd check --plan --format json pipeline.py
    Binary-->>Server: JSON fix plans with typed holes
    Server-->>Agent: Structured plans to answer with fix_apply_plan
```

## Connect a client

Add the server to Claude Code with one command (requires [uv](https://docs.astral.sh/uv/)).

```sh
claude mcp add xpd -- uvx xpd@latest mcp
```

For any other MCP client, add the same launcher under `mcpServers`.

```json
{
  "mcpServers": {
    "xpd": {
      "command": "uvx",
      "args": ["xpd@latest", "mcp"]
    }
  }
}
```

Use `uvx xpd@latest mcp`. A binary compiled directly with `cargo` ships no Python runtime and exits with `2` on `xpd mcp`.

## Available tools

Browse schemas and live examples in the [MCP reference](../../mcp/).

| Tool group | Tools | Built on |
| --- | --- | --- |
| Discovery gate | [`discovery_gate`](../../mcp/tools/discovery_gate/) | `uvx xpd@latest find --exact` and Python AST inspection |
| Fix plans | [`fix_plan`](../../mcp/tools/fix_plan/), [`fix_apply_plan`](../../mcp/tools/fix_apply_plan/) | `uvx xpd@latest check --plan` and `uvx xpd@latest check --apply-plan` |

The server also serves four workflow [prompts](../../mcp/prompts/) and rule and skill [resources](../../mcp/resources/).

## Project root and security

Every file path passed to a tool must stay inside the resolved project root.

```text
project root resolution
├── --root or XPD_MCP_ROOT is set             use that folder
├── XPD_MCP_USE_CLIENT_ROOTS is set           use the client's first local root from MCP roots
└── otherwise                                 use the server's starting working directory
```

When running over HTTP, set a server-side root. Binding a non-loopback `--host` requires `XPD_MCP_AUTH_TOKEN` for bearer authentication.

| Flag | Environment variable | Default | Effect |
| --- | --- | --- | --- |
| `--root PATH` | `XPD_MCP_ROOT` | Working directory or client root | Sets the project root boundary |
| None | `XPD_MCP_AUTH_TOKEN` | Unset | Bearer token for HTTP clients, required on non-loopback hosts |
| `--transport stdio\|http` | `FASTMCP_TRANSPORT` | `stdio` | Selects stdio or streamable HTTP transport |
| `--host HOST` | `FASTMCP_HOST` | `127.0.0.1` | HTTP bind address |
| `--port PORT` | `FASTMCP_PORT` | `8000` | HTTP bind port |

## Serve over HTTP or test from a shell

```sh
# Streamable HTTP at http://127.0.0.1:8000/mcp
uvx xpd@latest mcp --transport http --port 8000

# Inspect tools, resources, and prompts from a terminal
uvx fastmcp list --command 'uvx xpd@latest mcp' --resources --prompts
uvx fastmcp call --command 'uvx xpd@latest mcp' --target fix_plan --input-json '{"paths": ["pipeline.py"]}'
```
