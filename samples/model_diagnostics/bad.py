"""model_diagnostics calls that xpd should report."""

from model_diagnostics.calibration import (
    compute_bias,
    compute_marginal,
    plot_reliability_diagram,
)
from model_diagnostics.scoring import (
    PinballLoss,
    SquaredError,
    decompose,
    plot_murphy_diagram,
)
from model_diagnostics.xai import compute_permutation_importance
from sklearn.metrics import mean_squared_error


def bad_keywords(y_val, y_pred, w_val, X_val, model):
    decompose(
        y_val,
        y_pred,
        sample_weight=w_val,  # xpd: weights-keyword-argument
        scoring_function=SquaredError(),
    )
    plot_reliability_diagram(
        y_val,
        y_pred,
        sample_weight=w_val,  # xpd: weights-keyword-argument
    )
    compute_permutation_importance(
        model.predict,
        X_val,
        y_val,
        sample_weight=w_val,  # xpd: weights-keyword-argument
        random_state=0,  # xpd: weights-keyword-argument
    )


def bad_custom_decompose(y_val, y_pred):
    decompose(  # xpd: decompose-custom-missing-functional
        y_val,
        y_pred,
        scoring_function=lambda y, p, w: (y - p) ** 2,
    )
    decompose(  # xpd: decompose-custom-missing-functional
        y_val,
        y_pred,
        scoring_function=mean_squared_error,
        functional=None,
    )


def bad_functional_and_level(y_val, y_pred):
    decompose(  # xpd: invalid-functional-or-level
        y_val,
        y_pred,
        scoring_function=SquaredError(),
        functional="mode",
    )
    PinballLoss(level=90)  # xpd: invalid-functional-or-level
    PinballLoss(level=0.)  # xpd: invalid-functional-or-level
    PinballLoss(level=.0)  # xpd: invalid-functional-or-level
    PinballLoss(level=1e2)  # xpd: invalid-functional-or-level
    PinballLoss(level=1_0.0)  # xpd: invalid-functional-or-level
    PinballLoss(level=0.5e1)  # xpd: invalid-functional-or-level
    PinballLoss(level=-0.5)  # xpd: invalid-functional-or-level
    PinballLoss(level=-1)  # xpd: invalid-functional-or-level
    PinballLoss(level=+1.0)  # xpd: invalid-functional-or-level
    compute_bias(y_val, y_pred, functional="quantile", level=0)  # xpd: invalid-functional-or-level
    plot_murphy_diagram(  # xpd: invalid-functional-or-level
        y_val, y_pred, functional="expectile", level=1.0
    )


def bad_training_leakage(X_train, y_train, y_pred_train, model):
    decompose(  # xpd: diagnostics-on-training-rows
        y_train, y_pred_train, scoring_function=SquaredError()
    )
    plot_reliability_diagram(y_train, y_pred_train)  # xpd: diagnostics-on-training-rows
    compute_permutation_importance(  # xpd: diagnostics-on-training-rows
        model.predict, X_train, y_train, rng=0
    )


def bad_unseeded(y_val, y_pred, X_val, model):
    compute_permutation_importance(  # xpd: unseeded-stochastic-diagnostics
        model.predict, X_val, y_val
    )
    compute_marginal(
        y_val,
        y_pred,
        X_val,
        feature_name="x0",
        n_max=500,
        rng=None,  # xpd: unseeded-stochastic-diagnostics
    )
