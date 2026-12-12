---
name: xpd
description: >-
  Lints, fixes, audits, maps, and indexes Python code (pandas, NumPy, ML, Plotly, DSPy) with xpd
  check, fix, plan, audit, map, index, find, catalog, and equiv. Use for static Python checks,
  clone/bloat cleanup, API lookup, or refactor proofs; don't use for durable ML workflows (xpo),
  visual chart checks (xpv, xpd-look), quests (xpd-quest), or uv/Ruff/ty setup (python-env).
---

# xpd

Use `xpd` to lint Python library habits, apply safe/unsafe/planned fixes, run read-only
`--strict-clean` and `--since` audits, print deterministic structural maps (`xpd map`), index
local or `.venv` packages into `.xpd/indexes/` (`xpd index`), search bundled or indexed APIs,
rules, and playbooks (`xpd find`, `xpd catalog`), and prove pandas/Polars refactors equivalent
(`xpd equiv`). Inspect exact flags live with `uvx xpd@latest <command> -h` or `uvx xpd@latest commands`.

## Route by task

| Need | Action | Load reference |
| --- | --- | --- |
| Lint or auto-fix Python files | `uvx xpd@latest check <paths> --fail-on warning` or `uvx xpd@latest fix <paths> [--unsafe]` | None |
| Full cleanup loop, `--strict-clean`, `--since` regression audit, `xpd plan` / `xpd apply-plan`, built-in `optimize`/`harden`/`untangle` packs, or `[tool.xpd]` config | Run **Make a project right** or audit/plan commands | [references/check-and-audit.md](references/check-and-audit.md) |
| Structural module map, direct importers, entrypoints, oversized modules, or cleanup leads | `uvx xpd@latest map <paths> [--oversized-lines N] --format json` | [references/check-and-audit.md](references/check-and-audit.md) |
| Index a local or `.venv` package into `.xpd/indexes/` for `xpd find` and `untangle/default-argument` | `uvx xpd@latest index <target> [--package <name>] [--write-vectors] --format json` | [references/check-and-audit.md](references/check-and-audit.md) |
| Search bundled or local-indexed APIs, rules, or playbooks | `uvx xpd@latest find "<task>" [--package <pkg>]`, `uvx xpd@latest find <symbol> --exact` (recipes: `xpd/recipe/<slug>`), or `uvx xpd@latest catalog --rule <name>` | None |
| Prove a pandas/Polars refactor matches | `uvx xpd@latest equiv script.py --since HEAD` (or `old.py new.py`) | [references/check-and-audit.md](references/check-and-audit.md) |
| Durable data, time-series, feature, ML, math-opt, or DSPy workflows | Switch to `xpo` (`uvx xpo@latest workflow ...`, `xpo audit`) | None |
| 19-book chart, table, or dashboard inspection | Switch to `xpv` (`xpv look`, `xpv book`, `xpv init`) | None |
| Polish how a chart, table, or dashboard looks | Switch to `xpd-look` (render and inspect, no ledger) | None |
| Triage an open-ended cross-tool goal from rough notes | Switch to `xpd-quest` (`xpo quest`) | None |

Read a reference file only when its row matches. For a standalone install, retrieve missing files with `uvx xpd@latest skill --json`. Run equivalence checks only on trusted scripts.

## Make a project right

When the user asks to check, fix, audit, clean up, or enhance a project (alone or chained), run
this exact loop:

1. **Read-only audit**: run `uvx xpd@latest audit <paths> --strict-clean --format json` (equivalent to
   `uvx xpd@latest check <paths> --strict-clean --format json`).
2. **Check authority**. For inspection, report totals and outstanding work, then stop. Treat `next` as a proposal. Validate paths and flags, never evaluate generated shell text. For requested fixes, apply in-scope steps under the contract below. Get approval before deletion or new suppressions.
3. **Repeat** after changes. Claim clean only on exit 0 with `next: null`. Report unresolved findings if blocked or no progress is possible.

- Diagnose ordinary CLI or syntax failures directly instead of stopping.
- Never add `# ast-grep-ignore: <pack>/<rule>` solely to pass; keep an ignore only when the code
  is intentionally right as written.
- Close with the final audit totals and every `next` command run.

## 3-mode fix contract and MCP boundary

| Mode | Command | Behavior |
| --- | --- | --- |
| Safe rewrites | `uvx xpd@latest fix <paths>` (or `uvx xpd@latest check <paths> --fix`) | Applies verified behavior-preserving fixes |
| Unsafe rewrites | `uvx xpd@latest fix <paths> --unsafe` (or `uvx xpd@latest check <paths> --fix --unsafe-fixes`) | Applies behavior-changing fixes; review the diff |
| Judgment plans and RefactorBriefs | `uvx xpd@latest plan <paths> --format json` then `uvx xpd@latest apply-plan <file\|->` (or `uvx xpd@latest check --plan` / `--apply-plan`) | Fills typed holes (`plan_id`, `params`, `file_sha256`) atomically via rollback journal; apply `RefactorBrief` items directly and verify |

- Always pass `--fail-on warning` on standalone `xpd check` runs and report every `error` and
  `warning`. Built-in `optimize`, `harden`, and `untangle` packs (including
  `untangle/duplicate-definition`, `untangle/single-use-wrapper`, and
  `python/default-only-subclass`) run inside `xpd check` with zero ledgers.
- Project settings live in `[tool.xpd]` of `pyproject.toml`: `style = "strict"` (house style as
  warnings), `languages = ["ts", "go", "rust"]` (non-Python alongside Python), and
  `safe-numeric = false` (opt out of numeric safety guards).
- Inspect live MCP capabilities. Use matching tools where available and the local CLI for gaps.
