"""Positive and negative samples for glum pack rules."""

import glum
from glum import GeneralizedLinearRegressor, GeneralizedLinearRegressorCV, TweedieDistribution, TweedieLink


def models(A_ineq, b_ineq):
    bad_alphas = GeneralizedLinearRegressor(alphas=[0.1, 1.0], alpha_search=True)  # xpd: deprecated-alphas-param
    bad_solver = GeneralizedLinearRegressor(family="poisson", solver="newton-cg")  # xpd: removed-newton-cg-solver
    bad_cv_solver = GeneralizedLinearRegressorCV(solver="newton-cg")  # xpd: removed-newton-cg-solver
    bad_scale = GeneralizedLinearRegressor(scale_predictors=True, fit_intercept=False)  # xpd: scale-predictors-without-intercept
    bad_mono_no_f = GeneralizedLinearRegressor(monotonic_constraints={"x1": "increasing"})  # xpd: monotonic-constraints-without-formula
    bad_mono_ineq = GeneralizedLinearRegressor(formula="x1 + x2", monotonic_constraints={"x1": "increasing"}, A_ineq=A_ineq, b_ineq=b_ineq)  # xpd: monotonic-constraints-conflict
    bad_mono_l1 = GeneralizedLinearRegressorCV(formula="x1 + x2", monotonic_constraints={"x1": "increasing"}, l1_ratio=0.5)  # xpd: monotonic-constraints-conflict
    bad_tw_dist = TweedieDistribution(0.5)  # xpd: tweedie-invalid-power
    bad_tw_link = glum.TweedieLink(power=0.25)  # xpd: tweedie-invalid-power

    good_alpha = GeneralizedLinearRegressor(alpha=[0.1, 1.0], alpha_search=True)
    good_cv_alphas = GeneralizedLinearRegressorCV(alphas=[0.1, 1.0], cv=5)
    good_solver = GeneralizedLinearRegressor(family="poisson", solver="auto")
    good_scale = GeneralizedLinearRegressor(scale_predictors=True, fit_intercept=True)
    good_mono = GeneralizedLinearRegressor(formula="x1 + x2", monotonic_constraints={"x1": "increasing"}, l1_ratio=0)
    good_tw_dist = TweedieDistribution(power=1.5)
    good_tw_zero = TweedieDistribution(0.0)
    good_tw_link = TweedieLink(power=1.0)
    return (
        bad_alphas,
        bad_solver,
        bad_cv_solver,
        bad_scale,
        bad_mono_no_f,
        bad_mono_ineq,
        bad_mono_l1,
        bad_tw_dist,
        bad_tw_link,
        good_alpha,
        good_cv_alphas,
        good_solver,
        good_scale,
        good_mono,
        good_tw_dist,
        good_tw_zero,
        good_tw_link,
    )
