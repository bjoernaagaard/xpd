---
title: Connect an agent with MCP
description: Add xpd's native 11-tool MCP server to Claude Code or another client, configure the project root and HTTP security, and use tools, prompts, and rule resources.
sidebar:
  order: 2
---

Run `claude mcp add xpd -- uvx xpd@latest mcp` to connect xpd's native 11-tool MCP server over the Model Context Protocol (`2026-07-28`, built in Rust on `rmcp`). Every tool runs in-process inside the `xpd` binary with typed JSON Schema 2020-12 input and output schemas, SEP-2663 background tasks, SEP-2549 cache hints, rule catalog resources, and workflow prompts.

```mermaid
sequenceDiagram
    participant Agent
    participant Server as xpd mcp (in-process)
    participant Engine as xpd analyzer
    Agent->>Server: audit(paths=["pipeline.py"], strict_clean=true)
    Server->>Server: Verify path stays inside project root
    Server->>Engine: collect_in(root, NextStepSurface::Mcp)
    Engine-->>Server: AuditReport with next.tool and next.arguments
    Server-->>Agent: Structured audit and next MCP call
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

Any installed `xpd` binary runs `xpd mcp` natively without a separate Python server package.

## Available tools

Browse live schemas and examples in the [MCP reference](../../mcp/).

| Tool group | Tools | Covers |
| --- | --- | --- |
| Lint, fix, and audit | [`check`](../../mcp/tools/check/), [`fix`](../../mcp/tools/fix/), [`fix_plan`](../../mcp/tools/fix_plan/), [`fix_apply_plan`](../../mcp/tools/fix_apply_plan/), [`audit`](../../mcp/tools/audit/) | Diagnostics, safe/unsafe rewrites, typed-hole plans, and strict-clean regression loops |
| Structure and discovery | [`map`](../../mcp/tools/map/), [`index`](../../mcp/tools/xpd-index/), [`find`](../../mcp/tools/find/), [`catalog`](../../mcp/tools/catalog/) | Module graphs, local/venv indexing (including private defs and code vectors), API/clone search, and rule docs |
| Verification | [`equiv`](../../mcp/tools/equiv/), [`discovery_gate`](../../mcp/tools/discovery_gate/) | Isolated pandas/Polars equivalence checks and static imported-call verification |

The server also exposes four workflow [prompts](../../mcp/prompts/) and live rule catalog [resources](../../mcp/resources/) with argument completion.

## Get told when rules change

A client that speaks MCP `2026-07-28` can open one `subscriptions/listen` request and learn when the project's rules change, so it does not have to read them again and again.

```json
{
  "notifications": {
    "resourcesListChanged": true,
    "resourceSubscriptions": ["xpd://rules", "xpd://rules/pandas"]
  }
}
```

xpd first sends `notifications/subscriptions/acknowledged` with the part of the request that it accepts. While the subscription is open, xpd checks `sgconfig.yml`, `xpd.yml`, `pyproject.toml` and the project's rule files once per second. When one of them is added, edited or deleted, xpd sends these notifications.

| You ask for | xpd sends |
| --- | --- |
| `resourcesListChanged` | `notifications/resources/list_changed` |
| `resourceSubscriptions` | `notifications/resources/updated` for each URI you listed |

A notification means that the resource may have changed. xpd does not work out which rule an edit touched, so read the resource again to see its current text.

- You can subscribe to `xpd://rules`, `xpd://rules/{package}` and `xpd://rules/{package}/{rule}`. The package or rule does not have to exist yet.
- xpd leaves every other URI out of the acknowledgment, such as `xpd://version`, which never changes while the server runs.
- To stop, send `notifications/cancelled` with the ID of the listen request on stdio, or close the response stream on HTTP.
- With `XPD_MCP_USE_CLIENT_ROOTS` and no fixed root, xpd does not know which folder to watch. It then does not offer subscriptions and answers `subscriptions/listen` with the error `-32601`. Set `--root` or `XPD_MCP_ROOT` to use them.
- Clients on older MCP versions are not offered subscriptions, and `resources/subscribe` is not available.

## Project root and security

Every file path passed to a tool must stay inside the resolved project root.

```text
project root resolution
├── --root or XPD_MCP_ROOT is set             use that folder
├── XPD_MCP_USE_CLIENT_ROOTS is set           use the client's first local root from MCP roots
└── otherwise                                 use the server's starting working directory
```

MCP [deprecates client roots](https://github.com/modelcontextprotocol/modelcontextprotocol/pull/2577) (SEP-2577). Use `--root` or `XPD_MCP_ROOT` instead of `XPD_MCP_USE_CLIENT_ROOTS`.

When running over Streamable HTTP, set a server-side root with `--root` or `XPD_MCP_ROOT`. Binding a non-loopback `--host` or widening `XPD_MCP_ALLOWED_HOSTS` beyond loopback requires `XPD_MCP_AUTH_TOKEN` for bearer authentication. Inbound `Host` and `Origin` validation stay enforced by default.

| Flag | Environment variable | Default | Effect |
| --- | --- | --- | --- |
| `--root PATH` | `XPD_MCP_ROOT` | Working directory or client root | Sets the project root boundary |
| None | `XPD_MCP_USE_CLIENT_ROOTS` | Unset | Deprecated. Uses MCP client roots on stdio when no fixed root is set |
| None | `XPD_MCP_AUTH_TOKEN` | Unset | Bearer token for HTTP clients, required on non-loopback hosts |
| None | `XPD_MCP_ALLOWED_HOSTS` | Loopback hosts | Comma-separated extra `Host` authorities allowed over HTTP |
| None | `XPD_MCP_ALLOWED_ORIGINS` | Empty (rejects browser `Origin`) | Comma-separated RFC 6454 browser origins allowed over HTTP |
| `--transport stdio\|http` | None | `stdio` | Selects stdio or Streamable HTTP transport |
| `--host HOST` | None | `127.0.0.1` | HTTP bind address |
| `--port PORT` | None | `8000` | HTTP bind port |

## Serve over HTTP or test from a shell

```sh
# Streamable HTTP at http://127.0.0.1:8000/mcp
uvx xpd@latest mcp --root . --transport http --port 8000

# Non-loopback HTTP requires bearer authentication
XPD_MCP_AUTH_TOKEN="$(openssl rand -hex 16)" \
XPD_MCP_ALLOWED_HOSTS="xpd.internal.example" \
uvx xpd@latest mcp --root . --transport http --host 0.0.0.0 --port 8000
```
