"""Valid model_diagnostics calls that should produce zero findings."""

import numpy as np
from model_diagnostics.calibration import (
    compute_bias,
    compute_marginal,
    plot_bias,
    plot_marginal,
    plot_reliability_diagram,
)
from model_diagnostics.scoring import (
    HomogeneousQuantileScore,
    PinballLoss,
    SquaredError,
    decompose,
    plot_murphy_diagram,
)
from model_diagnostics.xai import (
    compute_partial_dependence,
    compute_permutation_importance,
    plot_permutation_importance,
)


def valid_diagnostics(X_val, y_val, y_pred_val, w_val, model, dynamic_level):
    rng = np.random.default_rng(0)
    decompose(
        y_val,
        y_pred_val,
        weights=w_val,
        scoring_function=SquaredError(),
    )
    decompose(
        y_val,
        y_pred_val,
        weights=w_val,
        scoring_function=lambda y, p, w: np.average((y - p) ** 2, weights=w),
        functional="mean",
    )
    decompose(
        y_val,
        y_pred_val,
        weights=w_val,
        scoring_function=PinballLoss(level=0.9),
        functional="quantile",
        level=0.9,
    )
    HomogeneousQuantileScore(degree=2, level=0.1)
    PinballLoss(level=.5)
    PinballLoss(level=5e-1)
    PinballLoss(level=0.0_5)
    PinballLoss(level=0.05e1)
    PinballLoss(level=+0.5)
    PinballLoss(level=-dynamic_level)
    plot_murphy_diagram(y_val, y_pred_val, weights=w_val, functional="mean")
    compute_bias(y_val, y_pred_val, feature=X_val["x0"], weights=w_val, functional="mean")
    plot_bias(
        y_val, y_pred_val, feature=X_val["x0"], weights=w_val, functional="quantile", level=0.5
    )
    plot_reliability_diagram(y_val, y_pred_val, weights=w_val, functional="mean")
    compute_marginal(y_val, y_pred_val, X_val, feature_name="x0", weights=w_val, n_max=500, rng=0)
    plot_marginal(y_val, y_pred_val, X_val, feature_name="x0", weights=w_val, n_max=500, rng=rng)
    compute_partial_dependence(model.predict, X_val, features="x0", weights=w_val, rng=0)
    compute_permutation_importance(model.predict, X_val, y_val, weights=w_val, rng=0)
    plot_permutation_importance(model.predict, X_val, y_val, weights=w_val, rng=rng)
