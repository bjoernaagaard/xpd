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
(`xpd equiv`). Inspect exact flags live with `xpd <command> -h` or `xpd commands`.

## Route by task

| Need | Action | Load reference |
| --- | --- | --- |
| Lint or auto-fix Python files | `xpd check <paths> --fail-on warning` or `xpd fix <paths> [--unsafe-fixes]` | None |
| Full cleanup loop, `--strict-clean`, `--since` regression audit, `xpd plan` / `xpd apply-plan`, built-in `optimize`/`harden`/`untangle` packs, or `[tool.xpd]` config | Run **Make a project right** or audit/plan commands | [references/check-and-audit.md](references/check-and-audit.md) |
| Structural module map, direct importers, entrypoints, oversized modules, or cleanup leads | `xpd map <paths> [--oversized-lines N] --format json` | [references/check-and-audit.md](references/check-and-audit.md) |
| Index a local or `.venv` package into `.xpd/indexes/` for `xpd find` and `untangle/default-argument` | `xpd index <target> [--package <name>] [--write-vectors] --format json` | [references/check-and-audit.md](references/check-and-audit.md) |
| Search bundled or local-indexed APIs, rules, or playbooks | `xpd find "<task>" [--package <pkg>]`, `xpd find <symbol> --exact` (recipes: `xpd/recipe/<slug>`), or `xpd catalog --rule <name>` | None |
| Prove a pandas/Polars refactor matches | `xpd equiv script.py --since HEAD` (or `old.py new.py`) | [references/check-and-audit.md](references/check-and-audit.md) |
| Durable data, time-series, feature, ML, math-opt, or DSPy workflows | Switch to `xpo` (`xpo workflow ...`, `xpo audit`) | None |
| 19-book chart, table, or dashboard inspection | Switch to `xpv` (`xpv look`, `xpv book`, `xpv init`) | None |
| Polish how a chart, table, or dashboard looks | Switch to `xpd-look` (render and inspect, no ledger) | None |
| Triage an open-ended cross-tool goal from rough notes | Switch to `xpd-quest` (`xpo quest`) | None |

Read a reference file only when its row matches.

## Make a project right

When the user asks to check, fix, audit, clean up, or enhance a project (alone or chained), run
this exact loop:

1. **Read-only audit**: run `xpd audit <paths> --strict-clean --format json` (equivalent to
   `xpd check <paths> --strict-clean --format json`).
2. **Execute next step**: run `next.command` and carry out `next.then` using the 3-mode fix
   contract below.
3. **Repeat**: return to step 1. Stop only when the audit exits `0` and `next` is `null`.

- The user's request authorizes every `next` command; do not pause between passes or report done
  while the audit exits `1`.
- Diagnose ordinary CLI or syntax failures directly instead of stopping.
- Never add `# ast-grep-ignore: <pack>/<rule>` solely to pass; keep an ignore only when the code
  is intentionally right as written.
- Close with the final audit totals and every `next` command run.

## 3-mode fix contract and MCP boundary

| Mode | Command | Behavior |
| --- | --- | --- |
| Safe rewrites | `xpd fix <paths>` (or `xpd check <paths> --fix`) | Applies verified behavior-preserving fixes |
| Unsafe rewrites | `xpd fix <paths> --unsafe-fixes` (or `xpd check <paths> --fix --unsafe-fixes`) | Applies behavior-changing fixes; review the diff |
| Judgment plans and RefactorBriefs | `xpd plan <paths> --format json` then `xpd apply-plan <file\|->` (or `xpd check --plan` / `--apply-plan`) | Fills typed holes (`plan_id`, `params`, `file_sha256`) atomically via rollback journal; apply `RefactorBrief` items directly and verify |

- Always pass `--fail-on warning` on standalone `xpd check` runs and fix every `error` and
  `warning`. Built-in `optimize`, `harden`, and `untangle` packs (including
  `untangle/duplicate-definition`, `untangle/single-use-wrapper`, and
  `python/default-only-subclass`) run inside `xpd check` with zero ledgers.
- Project settings live in `[tool.xpd]` of `pyproject.toml`: `style = "strict"` (house style as
  warnings), `languages = ["ts", "go", "rust"]` (non-Python alongside Python), and
  `safe-numeric = false` (opt out of numeric safety guards).
- MCP exposes three tools (`discovery_gate`, `fix_plan`, `fix_apply_plan`). Run all other `xpd`
  commands in the shell.
