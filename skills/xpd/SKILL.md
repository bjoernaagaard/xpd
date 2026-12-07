---
name: xpd
description: >-
  Reviews, audits, lints, fixes, optimizes, hardens, and untangles Python code (general or
  data/ML/Plotly/DSPy) with xpd check (--plan, --strict-clean), xpd find, xpd equiv, and xpd
  review ledgers. Use for Python review, best practices, API lookup, or refactor proofs; don't use
  for visual polish (xpd-look), open-ended quests (xpd-quest), or uv/Ruff/ty setup (python-env).
---

# xpd

Use `xpd` to lint Python library habits, apply safe/unsafe/planned fixes, audit repositories, look
up bundled APIs and playbooks, prove refactors equivalent, or run recorded Duroxide review ledgers.
Inspect exact flags, checklists, and signatures live with `xpd <command> -h`,
`xpd <workflow> --questions --format json`, `xpd find "<task>"`, and `xpd find <symbol> --exact`
(one symbol per call).

## Route by task

| Need | Action | Load reference |
| --- | --- | --- |
| Lint or auto-fix Python files | `xpd check <paths> --fail-on warning` (`--fix`, `--unsafe-fixes`) | None |
| Full cleanup loop, `--audit`, `--since`, `--plan`/`--apply-plan`, built-in `optimize`/`harden`/`untangle` packs, or `[tool.xpd]` config | Run the **Make a project right** loop or audit/plan flags | [references/check-and-audit.md](references/check-and-audit.md) |
| Search bundled APIs, rules, or playbooks | `xpd find "<task>" [--package <pkg>]` or `xpd find <symbol> --exact` (recipes use `xpd/recipe/<slug>`) | None |
| Prove a pandas/Polars refactor matches | `xpd equiv script.py --since HEAD` (or `old.py new.py`) | [references/check-and-audit.md](references/check-and-audit.md) |
| Run a data, time-series, feature, ML, or math-opt ledger | Follow the **7-step ledger contract** | [references/data-ml.md](references/data-ml.md) |
| Create or review charts, tables, views, or DSPy 3.5 | Use `create start` or the **7-step ledger contract** | [references/charts-and-dspy.md](references/charts-and-dspy.md) |
| Polish how a chart, table, or dashboard looks | Switch to `xpd-look` (render and inspect, no ledger) | None |
| Triage an open-ended goal from rough notes | Switch to `xpd-quest` (`xpd quest start`) | None |

Read a reference file only when its row matches.

## Make a project right

When the user asks to check, fix, audit, clean up, or enhance a project (alone or chained), run
this exact loop:

1. **Read-only audit**: run `xpd check <paths> --strict-clean --format json`.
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
| Safe rewrites | `xpd check <paths> --fix` | Applies verified behavior-preserving fixes |
| Unsafe rewrites | `xpd check <paths> --fix --unsafe-fixes` | Applies behavior-changing fixes; review the diff |
| Judgment plans | `xpd check <paths> --plan --format json` then `--apply-plan <file\|->` | Fills typed holes (`plan_id`, `params`, `file_sha256`) atomically via rollback journal; apply `RefactorBrief` items directly and verify |

- Always pass `--fail-on warning` on standalone `xpd check` runs and fix every `error` and
  `warning`. Built-in `optimize`, `harden`, and `untangle` packs run inside `xpd check` with zero
  ledgers.
- Project settings live in `[tool.xpd]` of `pyproject.toml`: `style = "strict"` (house style as
  warnings), `languages = ["ts", "go", "rust"]` (non-Python alongside Python), and
  `safe-numeric = false` (opt out of numeric safety guards).
- MCP exposes three tools (`discovery_gate`, `fix_plan`, `fix_apply_plan`). Run all other `xpd`
  commands in the shell.

## Recorded review ledgers (7-step contract)

1. **Start** from a clean commit: `xpd <workflow> start <paths> [options]` (add `--check` for
   project checks). Ask before scoring models/forecasts/ablations (built-in vs custom scorer) and
   before excluding inputs (signal loss).
2. **Survey** findings, checklists, and packages:
   `xpd <workflow> <paths> [same options] --format json`. Pass the exact same scope flags (such as
   `--all-modules`) to `start` and survey, and check `packages.installed` vs `packages.missing`;
   ask whether to install a fitting missing package (`uv add <pkg>`) before hand-rolling code.
3. **Plan**: write `plan.json` (`xpd <workflow> plan --help`) with ordered `fixes` (`id`, `title`,
   `findings` IDs or `"goal": "design"` with `questions`, `changes_interface`), `accepted` findings
   (`finding`, `reason`), and `answered` verdicts (`item` copied verbatim from `status` or the
   matching survey, `verdict` in `pass`/`na`/`accepted`, `reason`; never `not-applicable`; use
   `accepted` when a required checklist item forbids `na`). Record with `xpd <workflow> plan
   plan.json` before editing.
4. **Approve**: run `xpd <workflow> approve <fix-id>` after user approval when
   `"changes_interface": true` or when the fix touches files outside the run's paths listed in
   `"outside": ["<file>"]`.
5. **Gate**: commit one fix cleanly and run `xpd <workflow> gate <fix-id>`.
6. **Drop**: reset to the last kept commit and run `xpd <workflow> drop <fix-id> --reason "<why>"`.
7. **Finish**: run `xpd <workflow> status --format json` after every gate, close with
   `xpd <workflow> finish`, and confirm `"finished": true`.

## Workflow router

Read the linked reference file before running a workflow track:

| Workflow | Scope | Reference |
| --- | --- | --- |
| `data-prep` | Ingestion, joins, leakage, imputation, capping, scaling, dtypes | [references/data-ml.md](references/data-ml.md) |
| `time-series` | Cadence, intermittency, seasonality, breaks, lags, state-space | [references/data-ml.md](references/data-ml.md) |
| `feature-engineering` | Cutoffs, transforms, target transforms, grouping, weights, lift | [references/data-ml.md](references/data-ml.md) |
| `modeling` | Model family, CV splits, calibration, uncertainty, explanations | [references/data-ml.md](references/data-ml.md) |
| `math-opt` | CVXPY DCP and units, solver status, pymoo Pareto, skfolio, CVaR | [references/data-ml.md](references/data-ml.md) |
| `present` | Triage and coordinate `charts`, `tables`, and `views` | [references/charts-and-dspy.md](references/charts-and-dspy.md) |
| `charts` | Single-panel statistical charts in Plotly, Matplotlib, Seaborn, pandas, JS/TS | [references/charts-and-dspy.md](references/charts-and-dspy.md) |
| `tables` | Presentation tables in great-tables, pandas Styler, `go.Table`, AG Grid | [references/charts-and-dspy.md](references/charts-and-dspy.md) |
| `views` | Multi-panel layouts, Dash dashboards, maps, networks, hierarchies, narrative | [references/charts-and-dspy.md](references/charts-and-dspy.md) |
| `dspy` | DSPy 3.5 modules, typed signatures, adapters, concurrency, optimizers | [references/charts-and-dspy.md](references/charts-and-dspy.md) |
