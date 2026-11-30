"""Positive samples covering every rule in the interpret pack."""

import interpret.glassbox
from interpret.blackbox import LimeTabular, PartialDependence, ShapKernel
from interpret.glassbox import (
    ExplainableBoostingClassifier,
    ExplainableBoostingRegressor,
)


def monotonize_with_interactions_cases(X_train, y_train):
    ebm_default = ExplainableBoostingRegressor(random_state=0).fit(X_train, y_train)
    ebm_default.monotonize(0, increasing=True)  # xpd: ebm-monotonize-with-interactions

    ebm_pairs = ExplainableBoostingClassifier(interactions=3, random_state=0)
    ebm_pairs.fit(X_train, y_train)
    ebm_pairs.monotonize(0, increasing=False)  # xpd: ebm-monotonize-with-interactions
    return ebm_default, ebm_pairs


def invalid_monotonize_args_cases(ebm):
    ebm.monotonize(0, increasing="ascending")  # xpd: ebm-invalid-monotonize-args
    ebm.monotonize(0, increasing=-1)  # xpd: ebm-invalid-monotonize-args
    ebm.monotonize(0, passthrough=1.5)  # xpd: ebm-invalid-monotonize-args
    ebm.monotonize(0, passthrough=-0.1)  # xpd: ebm-invalid-monotonize-args
    return ebm


def invalid_interactions_cases():
    e1 = ExplainableBoostingClassifier(interactions=2.0, random_state=0)  # xpd: ebm-invalid-interactions
    e2 = ExplainableBoostingRegressor(interactions="auto", random_state=0)  # xpd: ebm-invalid-interactions
    e3 = interpret.glassbox.ExplainableBoostingClassifier(interactions=-1, random_state=0)  # xpd: ebm-invalid-interactions
    return e1, e2, e3


def unseeded_random_state_cases():
    e1 = ExplainableBoostingClassifier(random_state=None)  # xpd: ebm-unseeded-random-state
    e2 = ExplainableBoostingRegressor(interactions=0, random_state=None)  # xpd: ebm-unseeded-random-state
    return e1, e2


def explainer_background_from_test_cases(model, X_test, X_holdout):
    ex1 = LimeTabular(model, X_test)  # xpd: blackbox-background-from-test
    ex2 = ShapKernel(model, data=X_holdout)  # xpd: blackbox-background-from-test
    ex3 = PartialDependence(model, X_test)  # xpd: blackbox-background-from-test
    return ex1, ex2, ex3
