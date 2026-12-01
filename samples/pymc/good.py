"""Valid PyMC 6 calls that should produce zero findings."""

import numpy as np
import pymc as pm


def valid_hierarchical_model(X_train, y_train, group_idx, X_val, group_val, coords):
    rng = np.random.default_rng(0)
    with pm.Model(coords=coords) as model:
        x = pm.Data("x", X_train, dims="obs")
        g = pm.Data("group_idx", group_idx, dims="obs")
        mu_a = pm.Normal("mu_a", mu=0.0, sigma=1.0)
        sigma_a = pm.HalfNormal("sigma_a", sigma=1.0)
        z_a = pm.Normal("z_a", mu=0.0, sigma=1.0, dims="group")
        a = pm.Deterministic("a", mu_a + z_a * sigma_a, dims="group")
        beta = pm.Normal("beta", mu=0.0, sigma=1.0)
        sigma = pm.HalfNormal("sigma", sigma=1.0)
        eta = pm.math.invlogit(a[g] + beta * x)
        pm.Normal("y", mu=eta, sigma=sigma, observed=y_train, dims="obs")

        prior = pm.sample_prior_predictive(draws=200, random_seed=0)
        idata = pm.sample(
            draws=1000,
            tune=400,
            chains=4,
            nuts_sampler="nutpie",
            nuts={"backend": "numba"},
            random_seed=0,
        )
        approx = pm.fit(n=20000, random_seed=0)
        prior_ll = pm.stats.compute_log_prior(idata)
        _ = pm.exceptions.SamplingError
        _ = pm.pytensorf.floatX(X_train)

    with model:
        pm.set_data({"x": X_val, "group_idx": group_val}, coords={"obs": np.arange(len(X_val))})
        preds = pm.sample_posterior_predictive(
            idata,
            predictions=True,
            random_seed=rng,
        )
    return prior, idata, approx, prior_ll, preds
