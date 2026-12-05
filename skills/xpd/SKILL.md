---
name: xpd
description: >-
  Lint Python data and Plotly code (pandas, NumPy, scikit-learn, Polars, Plotly, DSPy), audit
  branch static quality and reliability regressions, search bundled APIs, profile data, prove
  refactors equivalent, and run recorded xpd review ledgers for present (charts, tables, views,
  animate), data-prep, time-series, feature-engineering, modeling, math-opt, dspy, enhance
  (untangle, harden, discover), and optimize.
---

# xpd

Use `xpd` to lint Python library habits, audit repositories, look up bundled APIs and playbooks,
profile data files, prove data refactors equivalent, or run recorded Duroxide review ledgers.
Check `xpd <command> -h`, `xpd <workflow> --questions --format json`, `xpd find "<task>"`, and
`xpd api <symbol>` (one symbol per call) for exact flags, checklists, and signatures.

## Everyday commands

- `xpd check <paths> --fail-on warning --format json`: static lint without running Python. Always
  pass `--fail-on warning` and fix every `error` and `warning` (or justify an intentional warning
  above with `# ast-grep-ignore: <pack>/<rule>`). Use `--fix` (`--unsafe-fixes` with diff review).
  Set `style = "strict"` in `[tool.xpd]` for house style.
- `xpd find "<task>" [--package <pkg>]` and `xpd api <symbol>`: search bundled symbols, rules,
  and recipes (`xpd api xpd/recipe/dspy-program`); pass one symbol per `xpd api` call.
- `xpd profile <data-file>`: inspect dtypes, nulls, cardinality, and memory (needs pandas).
- `xpd audit`, `xpd enhance`, `xpd rules`, `xpd equiv`, `xpd doctor [--check | --apply] [--overlay ...]`:
  read [references/enhance-and-audit.md](references/enhance-and-audit.md) first (run `--apply` or
  `xpd doctor start` only when the user asks to edit project config).
- `xpd quest start ["<goal>"] --format json`: open-ended workflow triage (`xpd-quest`).
- `xpd animate catalog|inspect|guide|start`: ManimGX motion videos (`xpd-animate`).
- `xpd charts|tables|views create start <spec.json>`: make a new chart, table, or view from a
  declared spec as a durable run that scaffolds, renders, measures, and gates it.
- For a full enhance of a codebase, use `xpd-enhance`: every track in order, each fix gated,
  with dead, copied and look-alike code removed first.
- To improve how a dashboard, chart, or table looks, use `xpd-look`: render it, look at the
  picture, and fix what you see, with no ledger.

MCP exposes six tools (`discovery_gate`, `fix_plan`, `fix_apply_plan`, `animate_status`,
`animate_render`, `animate_artifact`). Run all other `xpd` commands in the shell.

## Recorded review ledgers (7-step contract)

1. **Start** from a clean commit: `xpd <workflow> start <paths> [options]` (add `--check` for
   project checks). Before scoring models, forecasts, or ablations, discuss a built-in metric and
   a custom scorer with the user. Before excluding inputs, discuss signal loss and record it.
2. **List** findings, checklist items, and packages:
   `xpd <workflow> <paths> [same options] --format json`. Check `packages.installed` vs
   `packages.missing`; ask whether to install a fitting missing package (`uv add <pkg>`) before
   writing hand-rolled code.
3. **Plan**: write `plan.json` (see `xpd <workflow> plan --help`) with ordered `fixes` (`id`,
   `title`, `findings` IDs or `"goal": "design"` with `questions`, and `changes_interface`),
   `accepted` findings (`finding`, `reason`), and `answered` verdicts (`item`, `verdict` in
   `pass`/`na`/`accepted`, `reason`; never `not-applicable`). Record via `xpd <workflow> plan
   plan.json` before editing.
4. **Approve**: run `xpd <workflow> approve <fix-id>` after user approval when
   `"changes_interface": true`, or when the fix names files outside the run's paths in
   `"outside": ["<file>"]`. The gate fails a commit that changes an outside file the plan did
   not name.
5. **Gate**: commit one fix cleanly and run `xpd <workflow> gate <fix-id>`.
6. **Drop**: reset to the last kept commit and run `xpd <workflow> drop <fix-id> --reason "<why>"`.
7. **Status and finish**: run `xpd <workflow> status --format json` after every gate, finish with
   `xpd <workflow> finish`, and confirm `"finished": true`.

## Workflow router

Read the linked reference file before running a workflow track:

| Workflow | Use when | Reference |
| --- | --- | --- |
| `data-prep` | Ingestion, joins, leakage, imputation, capping, scaling, dtypes | [references/data-ml.md](references/data-ml.md) |
| `time-series` | Cadence, intermittency, seasonality, breaks, lags, state-space | [references/data-ml.md](references/data-ml.md) |
| `feature-engineering` | Cutoffs, transforms, target transforms, grouping, weights, lift | [references/data-ml.md](references/data-ml.md) |
| `modeling` | Model family, CV splits, calibration, uncertainty, explanations | [references/data-ml.md](references/data-ml.md) |
| `math-opt` | CVXPY DCP and units, solver status, pymoo Pareto, skfolio, CVaR | [references/data-ml.md](references/data-ml.md) |
| `present` | Triage and coordinate `charts`, `tables`, `views`, and `animate` | [references/charts-and-dspy.md](references/charts-and-dspy.md) |
| `charts` | Single-panel statistical charts in Plotly, Matplotlib, Seaborn, pandas, JS/TS | [references/charts-and-dspy.md](references/charts-and-dspy.md) |
| `tables` | Presentation tables in great-tables, pandas Styler, `go.Table` and AG Grid in Python and JS/TS | [references/charts-and-dspy.md](references/charts-and-dspy.md) |
| `views` | Multi-panel layouts, Dash dashboards, maps, networks, hierarchies, and report narrative | [references/charts-and-dspy.md](references/charts-and-dspy.md) |
| `dspy` | DSPy 3.5 modules, typed signatures, adapters, concurrency, optimizers | [references/charts-and-dspy.md](references/charts-and-dspy.md) |
| `untangle` | Coupling (`--map`), wrappers, aliases, shims, dead or facade modules | [references/enhance-and-audit.md](references/enhance-and-audit.md) |
| `harden` | Swallowed exceptions, fallbacks, sleep retries, flaky or skipped tests | [references/enhance-and-audit.md](references/enhance-and-audit.md) |
| `discover` | Plain-text searchability, name collisions, wildcard imports, keys | [references/enhance-and-audit.md](references/enhance-and-audit.md) |
| `optimize` | Repeated masks or scans, CPU/memory waste, honest benchmarks | [references/enhance-and-audit.md](references/enhance-and-audit.md) |
