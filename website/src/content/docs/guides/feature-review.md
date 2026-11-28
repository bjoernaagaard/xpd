---
title: Review model features
description: Document the domain mechanism behind every model feature, verify its publication cutoff, evaluate separate feature and target transforms, grouping, and sample weighting, and measure development-fold lift with xpd feature-review.
sidebar:
  order: 10
---

Run `xpd feature-review <paths>` to verify how each candidate model feature relates to the target, prove it is available at the prediction cutoff, evaluate separate feature and target transforms, grouping strategies, and sample weighting, and measure paired ablation lift across development folds without touching the holdout set.

```mermaid
flowchart LR
    Manifest["feature-review.json + code"] --> Static["Check cutoff, rolling windows, transforms, grouping, and weights"]
    Adapter["Development-only --adapter"] --> Folds["Measure fold lift, target profile, group structure, and variants"]
    Static --> Ledger["Finding ledger, per-feature and pipeline checklists"]
    Folds --> Ledger
    Ledger --> Loop["start -> plan -> gate -> finish"]
```

## What xpd feature-review checks

| Group | Example finding kinds |
| --- | --- |
| Cutoff and folds | `encode-before-split`, `fit-before-split`, `scaler-fit-before-split`, `scaled-target-without-inverse`, `transformed-target-pair`, `target-encoder-before-outer-cv`, `rolling-includes-current`, `rolling-crosses-groups`, `transform-with-test-target` |
| Computation | `duplicate-feature-computation`, `node-mutates-input`, `frame-column-write`, `decay-on-shuffled-rows`, `local-robust-invalid-scale`, `boxcox-guerrero-without-season-length`, `target-robust-invalid-scale` |
| Pipeline | `metadata-routing`, `pipeline-fit-params`, `decay-without-sample-weight`, `grouped-shrinkage-arguments`, `weight-col-on-pipeline`, `cols-left-to-dtype`, `named-cols-after-array-step`, `stateful-function-transformer` |

## Declare features and pipeline scope in a manifest

Commit `feature-review.json` at the repository root to declare the target, prediction cutoff, development snapshot, holdout boundary, baseline columns, optional `pipeline` owner and grouping columns, and every candidate feature or deferred hypothesis.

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

## Run a recorded review

1. Research each feature's domain mechanism from primary sources and verify input publication and revision times against `prediction_cutoff`.
2. Commit the manifest, feature modules, and a development-only adapter defining `review()` (with optional `group_columns` and `variants` for comparing separate feature and target scalers, grouped transforms, grouped or hierarchical estimators, and sample weighting or decay), then run `xpd feature-review start --adapter adapter.py --check "git diff --check"`.
3. Inspect findings, lineage, target profile, group structure, and fold measurements with `xpd feature-review --format json`. Use `xpd graph` to check node dependencies and `xpd equiv` when rewiring code that should preserve results.
4. Review paired fold ablation scores alongside stability, correlation clusters, unseen validation levels, and pipeline variant lift. Keep low-lift features only with a source-backed domain reason tied to measured lift, record unimplemented hypotheses with their deferral reason, and settle `pipeline/transforms`, `pipeline/grouping`, and `pipeline/weighting` against the measured evidence.
5. Record fixes, accepted findings, and checklist verdicts with `xpd feature-review plan plan.json`. Approve interface changes with `xpd feature-review approve <fix>`, commit one fix, and verify it with `xpd feature-review gate <fix>`. A kept gate reopens checklist answers whose measured evidence changed.
6. Restore an abandoned edit before `xpd feature-review drop <fix> --reason "<reason>"`, resume with `xpd feature-review status`, and close the ledger with `xpd feature-review finish`.

Inspect the built-in eight-question catalog (five per-feature questions plus three pipeline-level questions) at any time:

```console
$ xpd feature-review --questions --format json | jq -c '[.questions[].id] | sort'
["availability","grouping","lineage","mechanism","regimes","transforms","value","weighting"]
```

See the [command reference](../../commands/feature-review/) for the full manifest and adapter contracts.
