---
name: xpd
description: >-
  Python library habits, static audits, and recorded review ledgers with xpd: run xpd check,
  audit, find, api, profile, equiv, and gates; and run recorded
  start/plan/gate/finish ledgers for charts (165 principles across ten visualization and table
  books in Python, JavaScript, or TypeScript), data-prep, time-series, feature-engineering, modeling, math-opt
  (CVXPY/pymoo/skfolio), dspy (DSPy 3.5 modules, adapters, concurrency, optimizers), enhance (untangle, harden, discover, optimize), and quest.
---

# xpd

Use `xpd` whenever you lint Python library habits, profile data files, prove data refactors
equivalent, audit repositories, or run a recorded review ledger. Run `xpd <command> -h` and
`xpd <workflow> --questions --format json` for exact flags and checklists.

## Everyday commands

- `xpd check <paths> --format json`: lint without running Python. Fix every `error`. Fix every
  `warning` unless you state why the pattern fits here with `# ast-grep-ignore: <pack>/<rule>`
  and a reason above. Use `--fix` (and `--unsafe-fixes` when reviewing diffs). Set
  `style = "strict"` in `[tool.xpd]` to promote house style rules to warnings.
- `xpd audit <paths> [--since <commit>] [--workflows all] [--fail-on-regression]`: run one
  read-only rollup across `check`, static ledger workflows, `--since` regression deltas, and
  recorded ledger debt without running project code.
- `xpd find "<task>"` and `xpd api <symbol>`: search bundled and project-local library symbols,
  rules, and playbooks before picking an API (such as `xpd api xpd/recipe/plotly-chart`). Use
  `xpd library add <package>` (plus `list` and `remove`) to index third-party or internal
  packages under `[tool.xpd.libraries]`.
- `xpd rules --format json`, `xpd rules outline <paths> --format json`, and
  `xpd rules run --pattern '<code>' <paths> --json`: read rule docs, map files before reading,
  and run syntax searches or rewrites.
- `xpd quest start ["<goal or notes>"] --format json`: start an RPG-style guided quest when the
  goal is open-ended and you want `xpd` to clarify intent and sequence the right workflows
  (`clarify`, `advance`, `status`, `resume`, `guide`; see the `xpd-quest` skill).
- `xpd enhance <paths> --format json` and `xpd enhance start <paths>`: triage `harden`,
  `discover`, `untangle`, and `optimize` in one view, recommend which tracks have signal, and
  run the chosen tracks. Go, Rust, JS, and TS use source analysis without xpd rules.
- `xpd profile <data file>`: inspect dtypes, nulls, cardinality, and memory before choosing
  frame methods. Needs pandas.
- `xpd equiv script.py --since HEAD` (or `old.py new.py`): prove data refactors preserve
  `result`.
- `xpd gates start --contract <contract.json> --train <train.py> --predict <predict.py> --features <features.py>`:
  run `profile`, `check`, internal step checks, `refit` (also available as `xpd gates refit`),
  and `equiv` in a durable workflow (`retry`, `status`, `resume`).
- `xpd doctor --format json`: compare the project against xpd's Ruff, ty, and pytest profile.
  Run `xpd doctor --apply` only when asked.
- `xpd animate catalog <family>`, `xpd animate inspect`, and `xpd animate guide`: compare ManimGX
  primitives, check 2D layouts, and render editable animations (see the `xpd-animate` skill).

The xpd MCP server holds only tools that a shell command cannot be (`discovery_gate`,
`contract`, `gates`, `show_issues`, `show_columns`, `show_map`, `show_ledger`, and
`animate_*`), so run CLI commands in the shell even when MCP is connected.

## Recorded review ledgers (shared 7-step contract)

Every workflow below uses the same recorded ledger lifecycle stored in Git (inspect visually
with MCP `show_ledger`):

1. **Start** from a clean commit: `xpd <workflow> start <paths> [options]`. Add `--check` to run project checks.
   Before scoring models, forecasts or feature ablations, discuss a built-in metric and a custom
   scorer with the user. Before excluding inputs, discuss what signal may be lost and why the
   exclusion makes sense. Record the decisions with the relevant checklist answers.
2. **List** findings, checklist items, and environment packages:
   `xpd <workflow> <paths> [same options] --format json`. For workflows that recommend optional
   libraries (`charts`, `data-prep`, `time-series`, `feature-engineering`, `modeling`,
   `math-opt`, `dspy`), inspect `packages.installed` vs `packages.missing`; if a missing recommended
   package fits the task, ask the user whether to install it (for example `uv add <package>`)
   before falling back to hand-rolled manual code.
3. **Plan**: check `xpd <workflow> plan --help` if unsure of the JSON schema. Write `plan.json`
   with ordered `fixes` (each with `id`, `title`, `findings` IDs or `"goal": "design"` with
   checklist `questions`, and `changes_interface`), `accepted` findings with concrete reasons,
   and `answered` checklist verdicts using exact values `pass`, `na`, or `accepted` (never
   `not-applicable`). Record with `xpd <workflow> plan plan.json` before editing.
4. **Approve**: run `xpd <workflow> approve <fix-id>` after user approval for any fix with
   `"changes_interface": true`.
5. **Gate**: commit one fix cleanly and run `xpd <workflow> gate <fix-id>`.
6. **Drop**: if abandoning a fix, reset to the last kept commit and run
   `xpd <workflow> drop <fix-id> --reason "<why>"`.
7. **Status and finish**: inspect `xpd <workflow> status --format json` after every gate to
   confirm no open fixes or checklist items remain, run `xpd <workflow> finish`, and confirm
   `status --format json` reports `"finished": true`.

## Workflow router

| Workflow | Scope and key finding kinds | Options / special rules |
| --- | --- | --- |
| `charts` | Charts & tables in Plotly, Dash, AG Grid, Matplotlib, Seaborn, pandas, and JS/TS Plotly (165 principles across ten visualization and table books with `wrong`/`bad`/`ugly` tiers: CVD color, uncertainty, distributions, log scales, geospatial, typography, tables) | `--adapter figures.py` (`figures()`) or command adapter printing JSON; filter questions with `--book` and `--tier` |
| `data-prep` | Ingestion, joins (`merge-without-validate`, `skrub` `fuzzy_join`/`Joiner`/`Cleaner`/`TableReport`), leakage (`fit-before-split`), imputation/capping (`feature_engine` `MeanMedianImputer`/`Winsorizer`), scaling (`SquashingScaler`), nulls, dtypes | `--adapter prep.py` (`columns()`), `--target <col>`; prove rewrites with `xpd equiv` |
| `time-series` | Time series cadence, intermittency, seasonality, breaks, group coherence, lags | `--adapter series.py` (`series()` returning `unique_id, ds, y`); drop periods with <2 cycles |
| `feature-engineering` | Domain mechanism, cutoff, rolling leakage, feature transforms (scalers, `skrub` `TableVectorizer`/`StringEncoder`/`GapEncoder`/`MinHashEncoder`/`DatetimeEncoder`/`SquashingScaler`/`DataOp`, `feature_engine` encoding/discretisation/creation/selection/forecasting/transforms, `MonotonicSplineTransformer`, `IntervalEncoder`, `optbinning` `OptimalBinning`/`ContinuousOptimalBinning`/`BinningProcess` constrained monotonic binning, `interpret` `EBMPreprocessor`/EBM shape curves, `SplineTransformer`, `category_encoders`, panel lags), separate target transforms or native losses (`TransformedTargetRegressor`, `GlobalSklearnTransformer`, `Local*Scaler`, `ZeroInflatedRegressor`), 4-tier grouping (`GroupedTransformer`, `HierarchicalRegressor`, `mlforecast`), sample weights (`DecayEstimator`, `weight_col`, metadata routing, per-fold Kish `ESS` `weight_diagnostics`), and fold ablation / held-out importance (`fippy` `Explainer.loco()`/`FeatureGroup`/`cfi()`/`sage()`, `effector` `ALE`/`find_regions()`) | `feature-review.json` manifest (optional `pipeline.owner` and `pipeline.group_cols`) + development-only `--adapter adapter.py` (`review()` with `group_columns`, optional `sample_weight`, and `variants`), never holdout; see `xpd api xpd/recipe/feature-representation` |
| `modeling` | Model family & scaling/extrapolation (`unscaled-model`, `glum` GLMs with offsets/monotonic constraints, `interpret` `ExplainableBoostingClassifier`/`ExplainableBoostingRegressor` & `APLR*` glassbox GAMs, `optbinning.Scorecard`), grouped/hierarchical predictors (`GroupedRegressor`, `HierarchicalRegressor`), time-series & purged splitters (`TimeGapSplit`, `WalkForward`, `CombinatorialPurgedCV`), nested CV optimizers (`GridSearchCV`, `Optuna`, `optuna_integration` `OptunaSearchCV`/pruning/`LightGBMTuner*`, `AutoMLForecast`), asymmetric/custom scorers & sample-weight diagnostics (Kish `ESS` `weight_diagnostics`, `eval_sample_weight`/`sample_weight_eval_set`, uncalibrated `class_weight="balanced"`), baselines, `skore` reports (`EstimatorReport`/`CrossValidationReport`/`ComparisonReport`), & `model_diagnostics` (`decompose`, `plot_murphy_diagram`, `plot_reliability_diagram`, `compute_bias`), probability calibration (`FrozenEstimator`, MAPIE `VennAbersCalibrator`, standalone `venn_abers` `VennAbersCalibrator`/`VennAbers`/`VennAbersRegressor`), MAPIE 1.6 / `quantile_forest` (`RandomForestQuantileRegressor`, `ExtraTreesQuantileRegressor`) uncertainty, and post-fit explanations (`shap` `TreeExplainer`/waterfall/beeswarm, `fippy` LOCO/CFI/SAGE, `effector` `ALE`/`RHALE`/`find_regions()`, `interpret` glassbox & `LimeTabular`/`PartialDependence`, `optbinning.scorecard.Counterfactual`) | `--adapter adapter.py` (`models()` with `scorer`, `secondary_scorers`, `candidates`, optional `sample_weight`, `conformalize`/`conformalize_fit`); strict `ModelEvidence` enforcement; keep holdout outside adapter; see `xpd api xpd/recipe/model-review` and `xpd api xpd/recipe/model-explanation` |
| `math-opt` | CVXPY DCP & units, solver status checks, pymoo Pareto convergence, skfolio holdout hygiene | `--adapter adapter.py` (`problems()`); `--check` verifies solution values and tolerances |
| `dspy` | DSPy 3.5 module & adapter choice (`Predict`/`ChainOfThought`/`ReAct`/`Refine`/`BestOfN`/`RLM`/`Flex`, `JSONAdapter`/`XMLAdapter`), LM/context hygiene (`lm-bound-in-module`, `configure-in-forward`, `direct-forward-call`, `missing-super-init`, `predictor-in-forward`), concurrency & caching (`threadpool-loses-context`, `sequential-predictor-loop`, `single-threaded-eval`, `cache-disabled-in-module`, `unbounded-react-iters`), and optimizers (`GEPA`, `MIPROv2`, `SIMBA`) | Optional zero-LLM `--adapter adapter.py` (`programs()`); supports `--all-modules`, `--group-by`, `--packet`, and `--bench` latency gates; see `xpd api xpd/recipe/dspy-program` |
| `untangle` (`xpd enhance untangle`) | Coupling (`--map`, Python/Go/Rust/JS/TS), copies, pass-through wrappers, symbol aliases (`symbol-alias`), `__getattr__` shims (`getattr-shim`), parameter aliases (`parameter-alias`), defensive coercion (`defensive-coercion`), re-export hops (`reexport-hop`), dead/orphaned/facade modules | `--move <from> <to>`, `--inline-facade <file>` (`--apply`), goal `shorter` or `design` |
| `optimize` | CPU/memory/I/O waste (`repeated-call`, `repeated-mask`, `loop-invariant-call`, `linear-scan-in-loop`) plus honest-performance discipline (separate baseline speedup from target adequacy, strong comparator gap, hardware ceiling/cgroup caps, `p95` tail latency, loaded-code verification, and negative/abandoned results) | `--bench "<workload>"` and/or `--adapter perf.py` (`workloads()`, optional `targets()`, optional `comparators()`), goals `faster`/`both`/`design` |
| `harden` (`xpd enhance harden`) | Silent failures (`swallowed-exception`, `import-fallback`, `dual-key-fallback`, `fallback-on-exception`), fixed waits (`sleep-or-retry`), disabled/flaky tests | Determinism gate runs `--check` twice and requires identical exit code and stdout SHA-256 |
| `discover` (`xpd enhance discover`) | Plain-text searchability (`name-collision`, `generic-verb-name`, `vague-module-name`, `import-alias`, `wildcard-import`, `hasattr-probe`, `interpolated-key`, `error-message-prefix`) | Renames creating a `name-collision` fail the gate |
