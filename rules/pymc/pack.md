# PyMC

The `pymc` pack checks [PyMC 6.4.0](https://www.pymc.io/) probabilistic programming models, MCMC/NUTS (`nutpie`, Numba, and JAX backends), variational inference, SMC, Gaussian processes, named dimensions (`pymc.dims`), and posterior predictive sampling on files that import `pymc`.

## Rules

- unseeded-sampling
- single-chain-or-unchecked-convergence
- removed-data-container
- removed-sd-parameter
- deprecated-return-inferencedata-false
- deprecated-nuts-sampler-kwargs
- deprecated-root-namespace
