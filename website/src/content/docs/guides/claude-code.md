---
title: Claude Code and other agents
description: Connect xpd's self-contained 11-tool MCP server in Claude Code, Codex, OpenCode, or any MCP client.
sidebar:
  order: 1
---

Connect `xpd`'s self-contained 11-tool MCP server in Claude Code, Codex, OpenCode, or any MCP client. Every `xpd` workflow (`check`, `fix`, `fix_plan`, `fix_apply_plan`, `audit`, `map`, `index`, `find`, `catalog`, `equiv`, and `discovery_gate`) runs in-process with self-contained server instructions and structured `next` loop hints.

| Setup option | What the agent gets | Requires |
| --- | --- | --- |
| [MCP server](../mcp/) | All 11 typed tools, self-contained instructions, MCP `next` audit loop, workflow prompts, and rule resources | [uv](https://docs.astral.sh/uv/) |
| [Shell-only agents](#shell-only-agents) | Live CLI and rule discovery through `uvx xpd@latest commands` and `uvx xpd@latest catalog` | [uv](https://docs.astral.sh/uv/) |

See [`xpd find`](../../commands/find/#playbooks) for the bundled playbooks.

## House style

By default, house style rules report as `info`. Set `style = "strict"` in `pyproject.toml` (`[tool.xpd]`) or `~/.config/xpd/config.toml` to promote house style rules to warnings across `xpd check` and `xpd lsp`. See [`xpd check`](../../commands/check/#house-style) for settings precedence.

```toml
[tool.xpd]
style = "strict"
```

## Shell-only agents

If a client cannot attach MCP servers, have the agent read xpd's live, version-matched interface from the shell instead. `commands` prints the machine-readable manifest of every command and its flags, and `catalog` lists and filters the rules:

```sh
uvx xpd@latest commands
uvx xpd@latest catalog
```
