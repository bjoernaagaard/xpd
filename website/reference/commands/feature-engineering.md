Use `xpd feature-engineering` to review the domain mechanism, publication cutoff, development-fold lift, separate feature and target transforms, grouping strategy, and sample weighting of a model pipeline.

The bare command lists findings, per-feature or per-hypothesis questions, and four pipeline-level representation questions (`pipeline/feature-transforms`, `pipeline/target-transforms`, `pipeline/grouping`, `pipeline/weighting`). Paths default to `.` or to those recorded by `start`. Use `--kind`, `--limit` and `--since` to compare or filter the display. `--questions` prints the catalog without a project. JSON lists `read`, `findings`, `summary` and `checklist`. Findings include their source rule and locations. `read` holds the manifest, graph and runtime facts. A static-only list has `read.facts: null`.

```console
$ xpd feature-engineering --questions --format json | jq -c '[.questions[].id] | sort'
["availability","feature-transforms","grouping","lineage","mechanism","regimes","target-transforms","value","weighting"]
```

## Manifest

Commit `feature-review.json` at the Git root. Without it the survey runs only the pack and encoder rules, and the text output says so. The rolling and duplicate checks, the checklist and `--adapter` need it. Select every owning file. A feature needs an output `column` and can name a graph `node` that resolves once in its owner. A hypothesis can live in an existing project note. Use its original ID when implementing it. The ID `pipeline` is reserved for the pipeline-level checklist items.

```json title="feature-review.json"
{
  "target": "price",
  "prediction_cutoff": "11:00 UTC on the day before delivery",
  "development": {"snapshot": "training-2025", "holdout": "delivery year 2026"},
  "baseline": ["hour"],
  "pipeline": {"owner": "pipeline.py", "group_cols": ["hour"]},
  "inputs": {"hour": "Delivery hour", "load": "Load forecast", "wind": "Wind forecast"},
  "features": [
    {"id": "residual", "name": "Residual load", "kind": "feature",
     "owner": "features.py", "node": "residual_load", "column": "residual_load"}
  ]
}
```

An optional `pipeline` block sets `owner` (the file checked when gating a design fix for `pipeline/feature-transforms`, `pipeline/target-transforms`, `pipeline/grouping` or `pipeline/weighting`, defaulting to `feature-review.json`) and `group_cols` (candidate grouping characteristics such as delivery hour or entity ID measured per fold).

A `rolling` declaration has `source` (a parameter or literal column), optional `group_keys` and optional `prior_only`. The survey checks direct trailing windows, all-row supervised target encoding before outer cross-validation (across scikit-learn and `feature_engine`, including `GridSearchCV`, `RandomizedSearchCV`, `HalvingGridSearchCV`, `HalvingRandomSearchCV`, and `OptunaSearchCV`), exact arithmetic duplicates across declared nodes in one Driver, `skrub` joiner/encoder/DataOp contracts, `feature_engine` capping/lagging/correlation-selection contracts, `fippy` held-out predictive feature importance contracts (observation-wise losses, `set_y_train`, conditional samplers, and training-row evaluation), monotone spline and interval encoder contracts, nested CV seeding, sample-weight routing in scikit-learn, scikit-lego and MLForecast, shrinkage arguments on grouped estimators, reversible target transforms, and local scaler and exogenous lag contracts in CoreForecast, UtilsForecast and MLForecast. Prior-only declarations should reflect what was available at publication time.

## Runtime adapter

A Python adapter defines `review()` and returns a mapping with these fields.

| Field | Contract |
| --- | --- |
| `development` | pandas DataFrame with a unique nonmissing index of row IDs, raw predictors and the manifest target. Include timing and group metadata when needed. Load only the development partition. |
| `splits` | Ordered pairs of training and validation row IDs. Supply at least two distinct splits with nonempty, disjoint sides. |
| `mode` | `time`, `group`, `both` or `iid`. |
| `prediction_time`, `label_available_time` | Column names for time mode. Use prediction timestamps sorted by row and split. The runner checks chronology and label publication. |
| `group`, `justification` | Group column name for group mode or a reason for IID. |
| `group_columns` | Optional list of candidate grouping columns (such as `["hour", "zone"]`) to profile per fold alongside `pipeline.group_cols` and `group`. |
| `build_features` | Callable receiving `train_X, train_y, validation_X`. Return aligned training and validation DataFrames and a dict mapping categorical feature IDs to pairs of raw training and validation Series. |
| `make_estimator` | Callable receiving ordered column names. Return a fresh estimator with fixed settings and seeds. Put baseline preprocessing in this estimator. |
| `variants` | Optional dict mapping representation variant names to callables `make_estimator(columns)` or dicts with `make_estimator`, optional `columns`, optional `sample_weight(train_df)`, optional `fit_params(train_df)`, optional `metadata_routing: true` (isolated inside `sklearn.config_context`), and optional `category` (`feature-transforms`, `target-transforms`, `grouping`, or `weighting`). |
| `variant_columns` | Optional default column list passed to callable entries in `variants` (defaults to `baseline`). |
| `score`, `metric`, `direction` | Callable receiving the fitted estimator, validation features and validation target. Declare the metric name and direction (`loss` or `gain`). |

For supervised features, make training encodings out of fold under the inner time or group policy. Map validation using fitted training state. Any tuning or early stopping uses only the training partition.

A command adapter executes at the Git root of the measured tree and prints the same aggregate JSON (`schema_version: 1`, without raw rows or labels) as the bundled Python runner.

| JSON section | Contents |
| --- | --- |
| `protocol` | `development_fingerprint`, `split_fingerprint`, `development_rows`, `mode`, `baseline`, `metric`, `direction`, and optional `justification` |
| `folds[].boundary` | Row `overlap`, `group_overlap` when grouped, and UTC `train_latest`, `validation_cutoff`, and `train_label_latest` in time mode |
| `folds[].baseline_stability` | Distribution and target-relationship stats (`median`, `iqr`, `min`, `skew`, `zero_share`, `outlier_share`, `pearson_r`, `spearman_rho`, `nonlinearity_gap`, or `levels`) for every baseline predictor |
| `folds[].target_profile` | Inner training target min, max, median, IQR, skewness, zero share, outlier share, sign flags, intra-fold `early_vs_late_median_shift` and `early_vs_late_iqr_ratio`, and `val_vs_train_median_shift` |
| `target_drift` | Across-fold target median range, median shift, IQR ratio, max intra-fold shift and IQR ratio, max validation shift, and sign flags |
| `folds[].group_structure` | Per-group-column `group_count`, min and median group size, `small_groups` under 30 rows, `target_eta_squared`, `target_spread_ratio`, `feature_scale_ratio`, `within_group_corr_range`, and `unseen_groups` |
| `folds[].variants`, `variants` | Per-fold `score`, `reference_score`, signed `improvement`, optional `category`, and across-fold mean plus range for each declared representation variant |
| `folds[].stability` | Usable count, missing share, numeric median, IQR, min, skewness, zero share, outlier share, `pearson_r`, `spearman_rho`, `nonlinearity_gap`, or raw categorical level count |
| `folds[].unseen` | Validation unseen numerator, denominator, rate, and missing count |
| `folds[].clusters` | Training Spearman edges with pair counts and connected components |
| `folds[].ablation` | Baseline-plus-one score, paired improvement, and mean plus range across folds (undefined values carry a reason) |

## Recorded stages

| Stage | Purpose |
| --- | --- |
| [start](start/) | Record the committed baseline, checks and adapter. |
| `xpd feature-engineering` | List current findings, measurements and checklist answers. |
| [plan](plan/) | Record fixes, accepted findings and checklist verdicts. |
| [gate](gate/) | Measure one committed fix against the last kept commit. |
| [finish](finish/) | Close a run when all fixes and current questions are settled. |
| [status](status/) | Print the current run and next stage. |
| [approve](approve/) | Approve a fix that changes an interface. |
| [drop](drop/) | Record a reason for abandoning a fix. |

See the [feature review guide](../../guides/feature-engineering/) for the review sequence and `xpd api xpd/recipe/feature-representation` for runnable examples across all bundled feature libraries.

## Exit status

| Status | Meaning |
| --- | --- |
| `0` | The list or catalog printed, or the recorded stage succeeded. |
| `1` | The gate rejected a fix, or finish found open fixes, unexplained findings or unanswered items. |
| `2` | A manifest, adapter, protocol, plan or other command input was invalid. |
