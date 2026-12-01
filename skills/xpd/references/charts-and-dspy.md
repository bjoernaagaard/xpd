# Charts and DSPy 3.5 workflows

Read this file when running `xpd charts` or `xpd dspy`. Pull full checklists with
`xpd <workflow> --questions --format json` and verify APIs with `xpd find` and `xpd api`.

## `xpd charts`

Review charts and presentation tables across Plotly, Dash, AG Grid, Matplotlib, Seaborn, pandas,
and JavaScript or TypeScript Plotly against 165 principles from ten visualization and table books.

- **Playbook**: run `xpd api xpd/recipe/plotly-chart` before building or revising Plotly figures.
- **Theme guidance**: default to **Warm Editorial** (`pio.templates["warm_editorial"]` in `xpd api xpd/recipe/plotly-chart`) instead of bare `"simple_white"` or Plotly's tinted stock theme. Users expect proactive help choosing a look: if the user has not picked a theme or dislikes Warm Editorial or the other passing presets (Slate Dark `"plotly_dark+xgridoff"`, Soft Grid `"plotly_white+xgridoff"`, Transparent host-matched `rgba(0,0,0,0)`), suggest fitting options and tailor a custom non-tinted theme with them.
- **Filter scope**: narrow large checklists with `--book <book>` and `--tier wrong|bad|ugly`.
- **Adapters**: pass `--adapter figures.py` exposing `figures()` for Python figures, or a command
  adapter printing JSON metadata for JS/TS charts and tables.
- **High-signal issues**: pie charts vs sorted bar charts, dual y-axes, non-zero bar baselines,
  rainbow or non-CVD-safe palettes, all-caps titles, unaligned or noisy tables, missing
  uncertainty intervals, log-scale traps, and unreadable geospatial or dense labels.
- **Ledger lifecycle**: follow the 7-step contract (`start` -> `plan` -> `approve` if needed ->
  `gate` -> `finish`) and verify `xpd charts status --format json` reports `"finished": true`.

## `xpd dspy`

Review and harden DSPy 3.5 modules, typed signatures, adapters, concurrency, caching, and
optimizers against the bundled 669-symbol DSPy 3.5.0 index.

- **Playbook and index**: check `xpd api xpd/recipe/dspy-program`,
  `xpd find "<task>" --package dspy`, and `xpd api dspy.<Symbol>` before writing custom wrappers.
- **Survey options**:
  - `xpd dspy <paths> --group-by module --all-modules --format json`
  - Add `--packet 1` (with optional `--budget-lines N`) for deterministic context-budgeted review
    packets.
  - Add `--adapter adapter.py` exposing `programs()` for zero-LLM predictor-tree inspection
    (`named_predictors()`, unbound LM checks, signature field types, instruction sizes).
  - Add `--bench "<offline workload>"` on `xpd dspy start` to gate latency regressions.
- **Six checklist checks**:
  1. **Right module**: match complexity to `Predict`, `ChainOfThought`, `ReAct`, `Refine`,
     `BestOfN`, `RLM`, or `Flex`; skip `ChainOfThought` on simple extraction and avoid hand-rolled
     retry loops when `Refine` or `BestOfN` fits.
  2. **Typed signatures and adapters**: use Pydantic `BaseModel`, `Literal`, `dspy.History`,
     `dspy.Code`, and `dspy.Image` on `dspy.Signature`; pair with `dspy.JSONAdapter()` for
     structured outputs or `dspy.XMLAdapter()` for long Markdown or prose; never call
     `json.loads()` on raw prediction strings.
  3. **LM and context hygiene**: keep `predictor.lm is None` inside `dspy.Module` (no `dspy.LM`,
     `set_lm`, or `dspy.configure` in modules or `forward()`), always call `super().__init__()`,
     register predictors only in `__init__`, and invoke sub-modules via `__call__` (never
     `.forward()`).
  4. **Concurrency and caching**: use `dspy.Parallel` or `Module.batch` (not `ThreadPoolExecutor`
     or serial loops) so `dspy.context` propagates, set explicit `num_threads` on `dspy.Evaluate`,
     bound `dspy.ReAct(..., max_iters=...)`, and leave cache control to the runner.
  5. **Optimizers and metrics**: use `dspy.GEPA` with `ScoreWithFeedback`, `track_stats=True`, and
     a generalizing `InstructionProposer`; `MIPROv2` with `auto` in `("light", "medium", "heavy",
     None)`; `SIMBA` or `BootstrapFewShotWithRandomSearch` when demos matter; keep test splits
     untouched during optimization.
  6. **Packages**: verify `dspy`, `pydantic`, `mlflow`, `dspy-monty-interpreter`, and `optuna` via
     `packages.installed` vs `packages.missing`.
