---
title: Claude Code and other agents
description: Give a coding agent xpd's MCP tools and bundled skills in Claude Code, Codex, or any compatible client.
sidebar:
  order: 1
---

Use `xpd`'s bundled skills and 3-tool MCP server in Claude Code, Codex, or any compatible client. Agents run `xpd check` and `xpd find` directly in the shell, and use MCP for discovery gates and fix plans.

| Setup option | What the agent gets | Requires |
| --- | --- | --- |
| [MCP server](../mcp/) | Discovery gate, fix plan tools, workflow prompts, and rule/skill resources | [uv](https://docs.astral.sh/uv/) |
| [Agent skill](#agent-skill) | Lean instructions for `xpd check --strict-clean`, `xpd find`, and companion `xpo`/`xpv` routing | Nothing |

See [`xpd find`](../../commands/find/#playbooks) for the bundled playbooks.

## House style

By default, house style rules report as `info`. Set `style = "strict"` in `pyproject.toml` (`[tool.xpd]`) or `~/.config/xpd/config.toml` to promote house style rules to warnings across `xpd check` and `xpd lsp`. See [`xpd check`](../../commands/check/#house-style) for settings precedence.

```toml
[tool.xpd]
style = "strict"
```

## Agent skill

Install all bundled skills with `npx skills add https://git.cafe/dynd/xpd.git`, or export the version-matched core skill into a single project with `xpd skill`.

```sh
npx skills add https://git.cafe/dynd/xpd.git
mkdir -p .claude/skills/xpd && xpd skill > .claude/skills/xpd/SKILL.md
```

| Skill | Purpose |
| --- | --- |
| `xpd` | Everyday `xpd` CLI commands plus the shared 7-step recorded ledger router for all 9 domain workflows (`charts`, `tables`, `views`, `data-prep`, `time-series`, `feature-engineering`, `modeling`, `math-opt`, and `dspy`) |
| `xpd-look` | Improving a dashboard, chart, table, or report by rendering it and fixing what the picture shows, with no rule ledger |
| `xpd-quest` | Clarifying open-ended goals and guiding multi-workflow quests with `xpd quest` |

Every skill is also served as an MCP resource under `skill://`. See [MCP resources](../../mcp/resources/).
