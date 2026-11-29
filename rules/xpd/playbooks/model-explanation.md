# Model explanation, predictive feature importance, and feature-response curves

Separate three explanation jobs on held-out validation rows after `xpd modeling`: use `shap.TreeExplainer` to break one prediction into signed feature contributions, `fippy.Explainer` (`loco`, `cfi`, `sage`) to measure what a feature or feature group adds to held-out accuracy, and `effector.ALE`, `effector.RHALE`, and `find_regions` to trace how the model responds as a feature moves across operating regimes.

Check `packages.installed` and `packages.missing` from `xpd modeling` first; if `shap`, `fippy`, or `effector` is missing, ask the user whether to install it (for example `uv add shap fippy effector`) before falling back to manual perturbation code.

## Asks

- explain a single tree model prediction with shap TreeExplainer waterfall and beeswarm plots
- measure held-out predictive feature or feature-group importance with fippy loco, cfi, and sage
- plot accumulated local effects (ALE or RHALE) and find heterogeneous interaction regions with effector
- check whether a model responds differently to a predictor across operating regimes

## Code

```python
"""Local TreeSHAP attributions, held-out fippy LOCO/CFI/SAGE, and effector ALE/RHALE regions."""

from typing import Any

import effector
import fippy
import matplotlib.pyplot as plt
import numpy as np
import pandas as pd
import shap
from fippy import FeatureGroup
from fippy.losses import absolute_error
from fippy.samplers import GaussianSampler
from sklearn.base import RegressorMixin


def explain_tree_predictions(
    model: RegressorMixin,
    X_train: pd.DataFrame,
    X_val: pd.DataFrame,
    row_index: int,
) -> tuple[shap.Explanation, plt.Axes, plt.Axes]:
    """Compute interventional TreeSHAP from training background rows and render waterfall + beeswarm."""
    background = shap.sample(X_train, min(100, len(X_train)), random_state=0)
    explainer = shap.TreeExplainer(
        model,
        background,
        feature_perturbation="interventional",
        model_output="raw",
    )
    explanation = explainer(X_val)

    _, ax_waterfall = plt.subplots(figsize=(8, 5))
    shap.plots.waterfall(explanation[row_index], show=False)

    _, ax_beeswarm = plt.subplots(figsize=(8, 5))
    shap.plots.beeswarm(explanation, ax=ax_beeswarm, plot_size=None, show=False)
    return explanation, ax_waterfall, ax_beeswarm


def measure_predictive_importance(
    fitted_model: Any,
    unfitted_learner: RegressorMixin,
    X_train: pd.DataFrame,
    y_train: np.ndarray,
    X_val: pd.DataFrame,
    y_val: np.ndarray,
    wind_columns: list[str],
    load_columns: list[str],
) -> tuple[fippy.ExplanationResult, fippy.ExplanationResult, fippy.ExplanationResult]:
    """Measure held-out MAE loss change with fippy LOCO, conditional permutation (CFI), and SAGE."""
    groups = [
        FeatureGroup("wind_feed", wind_columns),
        FeatureGroup("load_feed", load_columns),
    ]
    sampler = GaussianSampler(X_train)
    explainer = fippy.Explainer(
        fitted_model.predict,
        X_train,
        loss=absolute_error,
        sampler=sampler,
        features=groups,
    )
    explainer.set_y_train(y_train)

    loco_result = explainer.loco(X_val, y_val, learner=unfitted_learner)
    cfi_result = explainer.cfi(X_val, y_val, n_repeats=5)
    sage_result = explainer.sage(X_val, y_val, distribution="conditional", n_samples=50)
    return loco_result, cfi_result, sage_result


def inspect_feature_response_curves(
    fitted_model: Any,
    X_val: pd.DataFrame,
    feature_name: str,
) -> tuple[effector.ALE, effector.RHALE, effector.Partition]:
    """Fit fixed-bin ALE and adaptive-bin RHALE, then find regimes where the response differs."""
    data, schema = effector.from_dataframe(X_val)

    ale = effector.ALE(data, fitted_model.predict, schema=schema, random_state=0)
    ale.fit("all", binning_method="fixed")

    rhale = effector.RHALE(data, fitted_model.predict, schema=schema, random_state=0)
    rhale.fit("all", binning_method="dp")

    regions = ale.find_regions(feature=feature_name)
    return ale, rhale, regions
```

## Commands

1. Run `xpd find "<task>"` or `xpd api shap.TreeExplainer`, `xpd api fippy.Explainer`, and `xpd api effector.ALE` to confirm exact signatures before writing explanation code.
2. Run `xpd check <paths> --format json` to catch SHAP background leakage, raw-array plot calls, scalar fippy losses, missing `set_y_train`, missing conditional samplers, and invalid effector binners statically.
3. Record the model-explanation evidence under the `model-explanation` question in `xpd modeling`.

## Rules

- shap/tree-explainer-path-dependent-model-output
- shap/tree-explainer-interventional-without-data
- shap/explainer-background-from-test
- shap/beeswarm-ax-with-plot-size
- shap/plot-raw-shap-values
- fippy/scalar-loss-function
- fippy/conditional-without-sampler
- fippy/loco-missing-set-y-train
- fippy/importance-on-training-rows
- effector/ale-non-fixed-binning
- effector/mask-and-rule-conflict
- effector/find-regions-feature-conflict
- effector/unseeded-random-state
