Search bundled and project-local (`.xpd/indexes/`) Python APIs, rules, and house-style recipes
by natural-language task (`query`) or workflow role (`role`), find nearest definitions by code
similarity (`code` snippet, `similar_to` symbol name, or `duplicates` (`"all"` / `"cross-module"`)
pairwise sweep over sidecar code vectors), or inspect an exact dotted symbol signature, members,
(`exact: true`) without importing Python.

## Duplicate scores

A `duplicates` pair ranks by the cosine of its two code vectors. `index` also records three facts about each function body, and the strongest one that applies raises the score:

- **Shared calls.** `index` records the NumPy and SciPy calls in each function body. When two bodies share at least three of those calls, one of them rare in the package, and the cosine is at least 0.75, the score rises by up to 60% of the gap to 1.0. The pair reports `shared_calls`.
- **Equal return values.** `index` records the normalized return expression of a function as `return_expression`, when it uses only parameters, numbers, arithmetic, powers and elementwise functions such as `exp`, `log`, `sqrt` and `maximum`. Two expressions are equal when they agree at 16 seeded random points, so `a * (p - c) - (p - k) * q` and `(a - q) * (p - c) + (k - c) * q` match. A match needs the same number of parameters, at least two products, divisions, powers or calls, at most 64 nodes, one public side and a cosine of at least 0.75. It then closes 60% of the gap to 1.0, and the pair reports `equal_return: true`.
- **Shared recursion.** `index` records the dataflow shape of each loop recursion in a function or a class's methods as `recursions`. For example, `backward:t+1:seed[-1]<-[-1]:reduce(last)` is a backward loop that writes `A[t]` from `A[t + 1]` through a reduction over the last axis, after seeding `A[-1]` from the end of another array: the Kim smoother. Only recursions whose carried value passes through a reduction get a tag. A tag held by at most 1% of the symbols, or by three, lifts the pair like shared calls. A two-pass tag (with `<-`) has a cosine floor of 0.5 and closes 70% of the gap, because copies of a smoother seldom embed close to each other. The pair reports `shared_recursions`.

A lifted pair also reports `code_similarity`, the plain cosine. Sidecars written before these facts existed rank by cosine alone.

## Example

The call below looks up the exact signature and guarding rules of `pandas.DataFrame.merge`.

```json
{"query":"pandas.DataFrame.merge","exact":true}
```

```json
{"mode":"exact","entry":{"kind":"symbol","package":"pandas","name":"pandas.DataFrame.merge"}}
```

## Errors

Missing all of `query`, `code`, `similar_to`, and `role`, conflicting filter combinations, unknown
workflow roles, missing sidecar code vectors, or `exact: true` on an unknown name return MCP
errors.
