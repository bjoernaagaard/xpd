Permuting rows of `np.tile(x, (n, 1))` and counting the reference statistics above the observed one is a permutation test. `scipy.stats.permutation_test` runs it.

```diff lang="python"
-shuffled = rng.permuted(np.tile(values, (n, 1)), axis=1)
-reference = np.array([statistic(row) for row in shuffled])
-pvalue = (1 + np.count_nonzero(reference >= observed)) / (1 + n)
+result = permutation_test((values,), statistic, permutation_type="pairings",
+                          vectorized=False, n_resamples=n, alternative="greater", rng=seed)
+pvalue = result.pvalue
```

## What the rule reports

The rule reports `rng.permuted(np.tile(x, (n, 1)), axis=1)`, which draws `n` permutations of `x` as the rows of one matrix.

## How to fix it

`xpd check --plan` / `--apply-plan` (or MCP `fix_plan` / `fix_apply_plan`) gives a refactor brief for this rule.

Pass `permutation_type="independent"` to permute observations between samples, and `"pairings"` to permute the order of one sample. With `n_resamples=np.inf`, `permutation_test` enumerates every permutation, which replaces an `itertools.combinations` loop. Its Monte Carlo p-value uses the same `(1 + count) / (1 + n)` estimate. It draws other permutations than the hand-written loop for the same seed, so a seeded test result changes.
