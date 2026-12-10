---
title: Claude Code and other agents
description: Connect xpd's self-contained 11-tool MCP server in Claude Code, Codex, OpenCode, or any MCP client without external skills.
sidebar:
  order: 1
---

Connect `xpd`'s self-contained 11-tool MCP server in Claude Code, Codex, OpenCode, or any MCP client. Every `xpd` workflow (`check`, `fix`, `fix_plan`, `fix_apply_plan`, `audit`, `map`, `index`, `find`, `catalog`, `equiv`, and `discovery_gate`) runs in-process with self-contained server instructions and structured `next` loop hints, so no external skills are needed.

| Setup option | What the agent gets | Requires |
| --- | --- | --- |
| [MCP server](../mcp/) | All 11 typed tools, self-contained instructions, MCP `next` audit loop, workflow prompts, and rule resources | [uv](https://docs.astral.sh/uv/) |
| [Optional CLI skill](#agent-skill) | Standalone CLI reference exported by `xpd skill` for shell-only setups without MCP | Nothing |

See [`xpd find`](../../commands/find/#playbooks) for the bundled playbooks.

## House style

By default, house style rules report as `info`. Set `style = "strict"` in `pyproject.toml` (`[tool.xpd]`) or `~/.config/xpd/config.toml` to promote house style rules to warnings across `xpd check` and `xpd lsp`. See [`xpd check`](../../commands/check/#house-style) for settings precedence.

```toml
[tool.xpd]
style = "strict"
```

## Agent skill

If a client cannot attach MCP servers, export the version-matched CLI skill with `xpd skill`:

```sh
mkdir -p .claude/skills/xpd && xpd skill > .claude/skills/xpd/SKILL.md
```
