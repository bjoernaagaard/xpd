---
name: xpd
description: >-
  Lint Python data and Plotly code (pandas, NumPy, scikit-learn, Polars, Plotly, DSPy), audit
  branch static quality and reliability regressions, search bundled APIs, profile data, prove
  refactors equivalent, and run recorded xpd review ledgers for present (charts, tables, views),
  data-prep, time-series, feature-engineering, modeling, math-opt, dspy, enhance (untangle,
  harden, discover), and optimize.
---

# xpd

Use `xpd` to lint Python library habits, audit repositories, look up bundled APIs and playbooks,
profile data files, prove data refactors equivalent, or run recorded Duroxide review ledgers.
Check `xpd <command> -h`, `xpd <workflow> --questions --format json`, `xpd find "<task>"`, and
`xpd api <symbol>` (one symbol per call) for exact flags, checklists, and signatures.

## Make a project right

When the user asks to doctor, check, fix, audit, clean up or enhance a project, alone or chained
in one request, run this loop and nothing else:

1. Run `xpd audit <paths> --strict-clean --format json`.
2. Run the command in `next.command`, and do what `next.then` says with its output.
3. Go back to step 1. Stop only when the audit exits 0 and `next` is `null`.

- The user's request is the go-ahead for every `next` command, `xpd doctor --apply` included.
- A finished doctor, check or track is one turn of the loop, never the end. Do not end the turn,
  report done or summarize while the audit exits 1.
- Never skip a track, accept a finding, waive doctor drift, or add an ignore comment only to make
  the audit pass. Ask the user first when a fix changes an interface or a file outside the paths.
- Report the final audit totals and the list of `next` commands you ran.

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
  `xpd doctor start` when the user asks to edit project config or the audit loop names it).
- `xpd quest start ["<goal>"] --format json`: open-ended workflow triage (`xpd-quest`).
- `xpd charts|tables|views create start <spec.json>`: make a new chart, table, or view from a
  declared spec as a durable run that scaffolds, renders, measures, and gates it.
- For a full enhance of a codebase, use `xpd-enhance`: every track in order, each fix gated,
  with dead, copied and look-alike code removed first.
- To improve how a dashboard, chart, or table looks, use `xpd-look`: render it, look at the
  picture, and fix what you see, with no ledger.

MCP exposes three tools (`discovery_gate`, `fix_plan`, `fix_apply_plan`). Run all other `xpd`
commands in the shell.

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
| `present` | Triage and coordinate `charts`, `tables`, and `views` | [references/charts-and-dspy.md](references/charts-and-dspy.md) |
| `charts` | Single-panel statistical charts in Plotly, Matplotlib, Seaborn, pandas, JS/TS | [references/charts-and-dspy.md](references/charts-and-dspy.md) |
| `tables` | Presentation tables in great-tables, pandas Styler, `go.Table` and AG Grid in Python and JS/TS | [references/charts-and-dspy.md](references/charts-and-dspy.md) |
| `views` | Multi-panel layouts, Dash dashboards, maps, networks, hierarchies, and report narrative | [references/charts-and-dspy.md](references/charts-and-dspy.md) |
| `dspy` | DSPy 3.5 modules, typed signatures, adapters, concurrency, optimizers | [references/charts-and-dspy.md](references/charts-and-dspy.md) |
| `untangle` | Coupling (`--map`), wrappers, aliases, shims, dead or facade modules | [references/enhance-and-audit.md](references/enhance-and-audit.md) |
| `harden` | Swallowed exceptions, fallbacks, sleep retries, flaky or skipped tests | [references/enhance-and-audit.md](references/enhance-and-audit.md) |
| `discover` | Plain-text searchability, name collisions, wildcard imports, keys | [references/enhance-and-audit.md](references/enhance-and-audit.md) |
| `optimize` | Repeated masks or scans, CPU/memory waste, honest benchmarks | [references/enhance-and-audit.md](references/enhance-and-audit.md) |
