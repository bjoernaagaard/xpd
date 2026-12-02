"""Positive and negative samples for fippy pack rules."""

import fippy
from fippy import Explainer
from fippy.losses import absolute_error, squared_error
from fippy.samplers import GaussianSampler
from sklearn.metrics import mean_absolute_error, mean_squared_error


def bad_config(model, learner, X_train, y_train, X_val, y_val):  # xpd: look-alike-definition
    bad_scalar_kw = fippy.Explainer(model.predict, X_train, loss=mean_absolute_error)  # xpd: scalar-loss-function
    bad_scalar_pos = Explainer(model.predict, X_train, mean_squared_error)  # xpd: scalar-loss-function

    no_sampler = Explainer(model.predict, X_train, loss=absolute_error)
    bad_loco_no_y = no_sampler.loco(X_val, y_val, learner=learner)  # xpd: loco-missing-set-y-train
    bad_cfi = no_sampler.cfi(X_val, y_val)  # xpd: conditional-without-sampler
    bad_sage_cond = no_sampler.sage(X_val, y_val, distribution="conditional", n_samples=50)  # xpd: conditional-without-sampler
    bad_g_marginal = no_sampler.loo(X_val, y_val, "resample", distribution="marginal", G=["wind"])  # xpd: conditional-without-sampler
    bad_n_jobs = no_sampler.shapley(X_val, y_val, "marginalize", distribution="marginal", n_samples=20, n_jobs=-1)  # xpd: shapley-parallel-n-jobs
    bad_refit_dist = no_sampler.loo(X_val, y_val, "refit", distribution="marginal", learner=learner)  # xpd: refit-incompatible-args, loco-missing-set-y-train
    bad_refit_no_learner = no_sampler.loo(X_val, y_val, "refit")  # xpd: refit-incompatible-args, loco-missing-set-y-train
    bad_marg_no_samples = no_sampler.loo(X_val, y_val, "marginalize", distribution="marginal")  # xpd: marginalize-missing-n-samples
    bad_resample_samples = no_sampler.loo(X_val, y_val, "resample", distribution="marginal", n_samples=20)  # xpd: marginalize-missing-n-samples
    bad_train_eval = no_sampler.pfi(X_train, y_train)  # xpd: importance-on-training-rows
    return (
        bad_scalar_kw,
        bad_scalar_pos,
        bad_loco_no_y,
        bad_cfi,
        bad_sage_cond,
        bad_g_marginal,
        bad_n_jobs,
        bad_refit_dist,
        bad_refit_no_learner,
        bad_marg_no_samples,
        bad_resample_samples,
        bad_train_eval,
    )


def good_usage(model, learner, X_train, y_train, X_val, y_val):
    sampler = GaussianSampler(X_train)
    explainer = fippy.Explainer(model.predict, X_train, loss=squared_error, sampler=sampler)
    explainer.set_y_train(y_train)
    loco_res = explainer.loco(X_val, y_val, learner=learner, n_jobs=2)
    cfi_res = explainer.cfi(X_val, y_val)
    rfi_res = explainer.rfi(X_val, y_val, G=["load"])
    sage_res = explainer.sage(X_val, y_val, distribution="conditional", n_samples=50)
    loo_marg = explainer.loo(X_val, y_val, "marginalize", distribution="marginal", n_samples=50)
    loo_resamp = explainer.loo(X_val, y_val, "resample", distribution="marginal")
    shapley_ok = explainer.shapley(X_val, y_val, "marginalize", distribution="marginal", n_samples=20, n_jobs=1)
    return loco_res, cfi_res, rfi_res, sage_res, loo_marg, loo_resamp, shapley_ok
