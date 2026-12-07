# Data, forecasting, ML, and math-opt workflows

Read this file before running `data-prep`, `time-series`, `feature-engineering`, `modeling`, or
`math-opt`. Pull exact checklists with `xpd <workflow> --questions --format json` and check
`packages.installed` vs `packages.missing` before hand-rolling library functionality.

## Bundled recipes (`xpd find`)

- `xpd find xpd/recipe/pandas-pipeline` and `xpd find xpd/recipe/feature-module`
- `xpd find xpd/recipe/feature-representation`
- `xpd find xpd/recipe/nixtla-forecasting`
- `xpd find xpd/recipe/modeling` and `xpd find xpd/recipe/model-explanation`
- `xpd find xpd/recipe/math-opt`

## Adapter and manifest contracts

| Workflow | Adapter / manifest | Key options |
| --- | --- | --- |
| `data-prep` | `--adapter prep.py` exposing `columns()` | `--target <col>` |
| `time-series` | `--adapter series.py` exposing `series()` (`unique_id, ds, y`) | `--since <commit>` |
| `feature-engineering` | `feature-engineering.json` + dev-only `--adapter adapter.py` exposing `review()` | Never expose holdout data |
| `modeling` | `--adapter adapter.py` exposing `models()` (committed at `HEAD`) | Strict `ModelEvidence`; keep holdout out |
| `math-opt` | `--adapter adapter.py` exposing `problems()` (committed at `HEAD`) | `--check` verifies values and tolerances |

## Track habits and checks

- **`data-prep`**: Validate join cardinality (`merge-without-validate`) and prevent
  `fit-before-split` leakage. Prefer `skrub` (`fuzzy_join`, `Joiner`, `Cleaner`, `TableReport`),
  `feature_engine` (`MeanMedianImputer`, `Winsorizer`), and `SquashingScaler`. Prove refactors with
  `xpd equiv`.
- **`time-series`**: Audit cadence gaps, intermittency, seasonality, breaks, group coherence, and
  lag leakage; drop periods with fewer than 2 full cycles. Consider `pymc` state-space and
  hierarchical pooling (`GaussianRandomWalk`, `AR`, `GARCH11`, `HSGPPeriodic`) and `tslearn`.
- **`feature-engineering`**: Optional manifest keys `pipeline.owner` and `pipeline.group_cols`;
  `review()` returns `group_columns`, optional `sample_weight`, and `variants`. Check domain
  mechanism, publication cutoffs, and rolling leakage. Use separate target transforms or native
  losses (`TransformedTargetRegressor`, `GlobalSklearnTransformer`, `Local*Scaler`,
  `ZeroInflatedRegressor`), 4-tier grouping (`GroupedTransformer`, `HierarchicalRegressor`,
  `mlforecast`), sample weights (`DecayEstimator`, `weight_col`, metadata routing, per-fold Kish
  `ESS` `weight_diagnostics`), and held-out fold ablation (`fippy`
  `Explainer.loco()`/`FeatureGroup`/`cfi()`/`sage()`, `effector` `ALE`/`find_regions()`). Prefer
  `skrub`, `feature_engine`, `optbinning` monotonic binning, `interpret` `EBMPreprocessor`,
  `MonotonicSplineTransformer`, `IntervalEncoder`, `SplineTransformer`, and `category_encoders`.
- **`modeling`**: `models()` exposes `scorer`, `secondary_scorers`, `candidates`, optional
  `sample_weight`, and `conformalize`/`conformalize_fit`. Check scaling and extrapolation
  (`unscaled-model`), baselines, time-series and purged CV (`TimeGapSplit`, `WalkForward`,
  `CombinatorialPurgedCV`), nested CV (`GridSearchCV`, `Optuna`, `optuna_integration`), and
  sample-weight diagnostics (Kish `ESS`, `eval_sample_weight`, uncalibrated
  `class_weight="balanced"`). Use `skore` and `model_diagnostics` (`decompose`,
  `plot_murphy_diagram`, `plot_reliability_diagram`, `compute_bias`), probability calibration
  (`FrozenEstimator`, MAPIE, `venn_abers`), uncertainty (MAPIE 1.6, `quantile_forest`, `pymc` 6 +
  `nutpie`), glassbox/GLMs (`glum`, `interpret` EBM/APLR, `optbinning.Scorecard`, `pymc` 6 `HSGP`),
  and explanations (`shap`, `fippy`, `effector`, `interpret`,
  `optbinning.scorecard.Counterfactual`).
- **`math-opt`**: Verify CVXPY DCP compliance and physical units, always check solver status before
  reading `.value`, verify `pymoo` Pareto convergence and seeds, enforce `skfolio` holdout and
  purge hygiene, and use `pymc` 6 posterior predictive scenarios for CVaR or stochastic programs.
