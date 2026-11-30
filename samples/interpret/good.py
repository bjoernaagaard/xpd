"""Negative samples: valid InterpretML EBM monotonicity, interactions, seeds, and explainer backgrounds."""

from interpret.blackbox import LimeTabular, PartialDependence, ShapKernel
from interpret.glassbox import (
    ExplainableBoostingClassifier,
    ExplainableBoostingRegressor,
)


def valid_monotone_ebms(X_train, y_train):
    ebm_no_inter = ExplainableBoostingRegressor(interactions=0, random_state=0).fit(X_train, y_train)
    ebm_no_inter.monotonize(0, increasing=True, passthrough=0.5)

    ebm_excl = ExplainableBoostingClassifier(
        interactions=3,
        exclude=[(0, 1)],
        random_state=42,
    ).fit(X_train, y_train)
    ebm_excl.monotonize(0, increasing="auto", passthrough=0.0)

    ebm_constrained = ExplainableBoostingRegressor(
        monotone_constraints=[1, 0, -1],
        interactions="3x",
        random_state=0,
    )
    ebm_frac = ExplainableBoostingClassifier(interactions=0.5)
    return ebm_no_inter, ebm_excl, ebm_constrained, ebm_frac


def valid_blackbox_explainers(model, X_train, X_val, y_val):
    lime = LimeTabular(model, X_train)
    shap_k = ShapKernel(model, data=X_train)
    pdp = PartialDependence(model, X_train)
    local = lime.explain_local(X_val, y_val)
    return lime, shap_k, pdp, local
