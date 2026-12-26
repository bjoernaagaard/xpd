`nuts_sampler_kwargs=` is deprecated in PyMC 6.4.0 (`FutureWarning`) and raises `ValueError` when combined with `nuts=`. Pass NUTS sampler and backend options directly in `nuts={...}`.

```diff lang="python"
-idata = pm.sample(nuts_sampler="nutpie", nuts_sampler_kwargs={"backend": "jax"}, random_seed=0)
+idata = pm.sample(nuts_sampler="nutpie", nuts={"backend": "jax"}, random_seed=0)
```

## What the rule reports

Calls to `pm.sample` passing `nuts_sampler_kwargs=` (warning when alone, error when passed alongside `nuts=`).

## How to fix it

Run `xpd check --fix` to apply the safe fix that renames `nuts_sampler_kwargs=` to `nuts=` when `nuts=` is not already passed. When both `nuts_sampler_kwargs=` and `nuts=` are passed, merge their entries into `nuts=` by hand or apply the parameterized fix plan via `xpd check --plan` and `xpd check --apply-plan`.
