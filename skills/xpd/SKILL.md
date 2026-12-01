---
name: xpd
description: >-
  Lint Python library habits, audit repositories, search bundled APIs, profile data, prove data
  refactors equivalent, and run recorded xpd review ledgers for charts, data-prep, time-series,
  feature-engineering, modeling, math-opt, dspy, enhance (untangle, harden, discover), and
  optimize.
---

# xpd

Use `xpd` to lint Python library habits, audit repositories, look up bundled APIs and playbooks,
profile data files, prove data refactors equivalent, or run recorded Duroxide review ledgers.
Check `xpd <command> -h`, `xpd <workflow> --questions --format json`, `xpd find "<task>"`, and
`xpd api <symbol>` for exact flags, checklists, and library signatures instead of guessing.

## Everyday commands

- `xpd check <paths> --format json`: static lint without running Python. Fix every `error`; fix
  every `warning` or justify it above with `# ast-grep-ignore: <pack>/<rule>`. Use `--fix` (and
  `--unsafe-fixes` when reviewing diffs). Set `style = "strict"` in `[tool.xpd]` for house style.
- `xpd audit <paths> [--since <commit>] [--workflows all] [--fail-on-regression]`: read-only
  rollup of `check`, static workflows, `--since` regression deltas, and ledger debt.
- `xpd find "<task>" [--package <pkg>]` and `xpd api <symbol>`: search bundled symbols, rules,
  and recipes (such as `xpd api xpd/recipe/dspy-program`) before picking an API.
- `xpd rules --format json`, `xpd rules outline <paths> --format json`, and
  `xpd rules run --pattern '<code>' <paths> --json`: read rules, map files, and search ASTs.
- `xpd enhance <paths> --format json` and `xpd enhance start <paths>`: triage and run `harden`,
  `discover`, `untangle`, and `optimize` (Python, Go, Rust, JS, TS).
- `xpd profile <data-file>`: inspect dtypes, nulls, cardinality, and memory (needs pandas).
- `xpd equiv script.py --since HEAD` (or `old.py new.py`): prove refactors preserve `result`.
- `xpd doctor --format json`: audit Ruff, ty, and pytest config (`--apply` only when asked).
- `xpd quest start ["<goal>"] --format json`: open-ended workflow triage (`xpd-quest`).
- `xpd animate catalog|inspect|guide|start`: ManimGX motion videos (`xpd-animate`).

MCP exposes only four tools (`discovery_gate`, `animate_status`, `animate_render`,
`animate_artifact`); run all other `xpd` commands in the shell.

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
   `"changes_interface": true`.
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
| `charts` | Charts and tables in Plotly, Dash, AG Grid, Matplotlib, Seaborn, JS/TS | [references/charts-and-dspy.md](references/charts-and-dspy.md) |
| `dspy` | DSPy 3.5 modules, typed signatures, adapters, concurrency, optimizers | [references/charts-and-dspy.md](references/charts-and-dspy.md) |
| `untangle` | Coupling (`--map`), wrappers, aliases, shims, dead or facade modules | [references/enhance-and-audit.md](references/enhance-and-audit.md) |
| `harden` | Swallowed exceptions, fallbacks, sleep retries, flaky or skipped tests | [references/enhance-and-audit.md](references/enhance-and-audit.md) |
| `discover` | Plain-text searchability, name collisions, wildcard imports, keys | [references/enhance-and-audit.md](references/enhance-and-audit.md) |
| `optimize` | Repeated masks or scans, CPU/memory waste, honest benchmarks | [references/enhance-and-audit.md](references/enhance-and-audit.md) |
