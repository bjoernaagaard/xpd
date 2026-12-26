Running `pm.sample` or `pm.sample_smc` with `chains=1` (or `chains=0`) prevents computing split-$\hat{R}$ across independent chains, and `compute_convergence_checks=False` silently suppresses divergence, treedepth, and low-ESS warnings.

```diff lang="python"
-idata = pm.sample(draws=1000, chains=1, random_seed=0)
+idata = pm.sample(draws=1000, chains=4, random_seed=0)
-idata = pm.sample(draws=1000, compute_convergence_checks=False, random_seed=0)
+idata = pm.sample(draws=1000, compute_convergence_checks=True, random_seed=0)
```

## What the rule reports

Calls to `pm.sample` or `pm.sample_smc` passing `chains=1`, `chains=0`, or `compute_convergence_checks=False`.

## How to fix it

Run `xpd check --fix --unsafe-fixes` to set `chains=4` or `compute_convergence_checks=True`. Review the diff, because changing `chains` affects sampling cost and runtime behavior. Run at least 2 independent chains (4 is standard) and keep `compute_convergence_checks=True`.
