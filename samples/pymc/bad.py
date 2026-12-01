"""PyMC 6 calls that xpd should report."""

import pymc as pm
from pymc import MutableData  # xpd: removed-data-container


def bad_model_and_sampling(X_train, y_train, idata):
    with pm.Model():
        x = pm.MutableData("x", X_train)  # xpd: removed-data-container
        y = pm.ConstantData("y", y_train)  # xpd: removed-data-container
        beta = pm.Normal("beta", mu=0.0, sd=1.0)  # xpd: removed-sd-parameter
        sigma = pm.HalfNormal("sigma", sd=1.0)  # xpd: removed-sd-parameter
        p = pm.invlogit(beta * x)  # xpd: deprecated-root-namespace
        pm.Normal("obs", mu=p, sigma=sigma, observed=y)

        pm.sample(draws=500, tune=400)  # xpd: unseeded-sampling
        pm.sample(draws=500, random_seed=None)  # xpd: unseeded-sampling
        pm.sample(draws=500, random_seed=-1)  # xpd: unseeded-sampling
        pm.sample(
            draws=500,
            chains=1,  # xpd: single-chain-or-unchecked-convergence
            random_seed=0,
        )
        pm.sample(
            draws=500,
            compute_convergence_checks=False,  # xpd: single-chain-or-unchecked-convergence
            random_seed=0,
        )
        pm.sample(
            draws=500,
            return_inferencedata=False,  # xpd: deprecated-return-inferencedata-false
            random_seed=0,
        )
        pm.sample(
            draws=500,
            nuts_sampler="nutpie",
            nuts_sampler_kwargs={"backend": "jax"},  # xpd: deprecated-nuts-sampler-kwargs
            random_seed=0,
        )
        pm.sample(
            draws=500,
            nuts={"backend": "numba"},
            nuts_sampler_kwargs={"backend": "jax"},  # xpd: deprecated-nuts-sampler-kwargs
            random_seed=0,
        )
        pm.sample_posterior_predictive(idata)  # xpd: unseeded-sampling
        pm.fit(n=10000)  # xpd: unseeded-sampling

    _ = pm.compute_log_prior(idata)  # xpd: deprecated-root-namespace
    _ = pm.SamplingError  # xpd: deprecated-root-namespace
    _ = pm.floatX(X_train)  # xpd: deprecated-root-namespace
    _ = MutableData
