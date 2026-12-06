# Data, forecasting, ML, and math-opt workflows

Read this file when running `data-prep`, `time-series`, `feature-engineering`, `modeling`, or
`math-opt`. Pull full checklists with `xpd <workflow> --questions --format json` and check
`packages.installed` vs `packages.missing` before writing manual replacements.

## Recipes to check with `xpd find`

- `xpd find xpd/recipe/pandas-pipeline` and `xpd find xpd/recipe/feature-module`
- `xpd find xpd/recipe/feature-representation`
- `xpd find xpd/recipe/nixtla-forecasting`
- `xpd find xpd/recipe/modeling` and `xpd find xpd/recipe/model-explanation`
- `xpd find xpd/recipe/math-opt`

## Workflow specifics

| Workflow | Adapter and manifest contract | Key habits and checks |
| --- | --- | --- |
| `data-prep` | `--adapter prep.py` exposing `columns()`, plus `--target <col>` | Validate join cardinality (`merge-without-validate`), prevent `fit-before-split` leakage, prefer `skrub` (`fuzzy_join`, `Joiner`, `Cleaner`, `TableReport`), `feature_engine` (`MeanMedianImputer`, `Winsorizer`), and `SquashingScaler`; prove data refactors with `xpd equiv`. |
| `time-series` | `--adapter series.py` exposing `series()` returning `unique_id, ds, y` | Check cadence gaps, intermittency, seasonality, breaks, group coherence, and lag leakage; drop periods with fewer than 2 full cycles; check `pymc` state-space and hierarchical pooling (`GaussianRandomWalk`, `AR`, `GARCH11`, `HSGPPeriodic`) and `tslearn` when appropriate. |
| `feature-engineering` | `feature-engineering.json` manifest (optional `pipeline.owner` and `pipeline.group_cols`) plus development-only `--adapter adapter.py` exposing `review()` (`group_columns`, optional `sample_weight`, `variants`) | Never expose holdout data in the adapter. Check domain mechanism, publication cutoffs, rolling leakage, separate target transforms or native losses (`TransformedTargetRegressor`, `GlobalSklearnTransformer`, `Local*Scaler`, `ZeroInflatedRegressor`), 4-tier grouping (`GroupedTransformer`, `HierarchicalRegressor`, `mlforecast`), sample weights (`DecayEstimator`, `weight_col`, metadata routing, per-fold Kish `ESS` `weight_diagnostics`), and held-out fold ablation (`fippy` `Explainer.loco()`/`FeatureGroup`/`cfi()`/`sage()`, `effector` `ALE`/`find_regions()`). Prefer `skrub`, `feature_engine`, `optbinning` monotonic binning, `interpret` `EBMPreprocessor`, `MonotonicSplineTransformer`, `IntervalEncoder`, `SplineTransformer`, and `category_encoders` over ad-hoc transforms. |
| `modeling` | `--adapter adapter.py` exposing `models()` (`scorer`, `secondary_scorers`, `candidates`, optional `sample_weight`, `conformalize`/`conformalize_fit`) | Strict `ModelEvidence` enforcement; keep holdout outside the adapter. Check scaling and extrapolation (`unscaled-model`), baselines, time-series and purged CV (`TimeGapSplit`, `WalkForward`, `CombinatorialPurgedCV`), nested CV (`GridSearchCV`, `Optuna`, `optuna_integration`), sample-weight diagnostics (Kish `ESS`, `eval_sample_weight`, uncalibrated `class_weight="balanced"`), `skore` reports and `model_diagnostics` (`decompose`, `plot_murphy_diagram`, `plot_reliability_diagram`, `compute_bias`), probability calibration (`FrozenEstimator`, MAPIE or standalone `venn_abers`), uncertainty (MAPIE 1.6, `quantile_forest`, `pymc` 6 + `nutpie`), glassbox and GLM options (`glum`, `interpret` EBM/APLR, `optbinning.Scorecard`, `pymc` 6 `HSGP`), and post-fit explanations (`shap`, `fippy`, `effector`, `interpret`, `optbinning.scorecard.Counterfactual`). |
| `math-opt` | `--adapter adapter.py` exposing `problems()`; pass `--check` to verify solution values and tolerances | Verify CVXPY DCP compliance and physical units, always check solver status before reading `.value`, verify `pymoo` Pareto convergence and seeds, enforce `skfolio` holdout and purge hygiene, and use `pymc` 6 posterior predictive scenarios for CVaR or stochastic programs. |
