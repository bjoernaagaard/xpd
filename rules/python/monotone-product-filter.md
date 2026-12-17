Filtering `itertools.product` for sorted tuples builds every tuple first. `itertools.combinations_with_replacement` yields only the sorted ones.

```diff lang="python"
-for idx in product(*[range(n)] * k):
-    if all(idx[i] >= idx[i + 1] for i in range(k - 1)):
-        out.append(idx)
+out = list(combinations_with_replacement(range(n - 1, -1, -1), k))
```

## What the rule reports

The rule reports a `for` loop over `product(...)` whose body tests that the tuple is sorted with `all(idx[i] >= idx[i + 1] for i in ...)`, or with `<=`, `>` or `<`. For `n` values and `k` positions, `product` builds `n ** k` tuples, while only `C(n + k - 1, k)` are sorted.

## How to fix it

`xpd check --plan` / `--apply-plan` (or MCP `fix_plan` / `fix_apply_plan`) gives a refactor brief for this rule.

Use `combinations_with_replacement` for a non-strict order (`>=` or `<=`) and `combinations` for a strict one (`>` or `<`). Both yield tuples in rising order of the input, so pass a reversed range for a falling order. When each position has its own upper bound, as in `range(cap)` per position, take the largest range and keep the per-position bounds as a filter.
