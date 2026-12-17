Search bundled and project-local (`.xpd/indexes/`) Python APIs, rules, and house-style recipes
by natural-language task (`query`) or workflow role (`role`), find nearest definitions by code
similarity (`code` snippet, `similar_to` symbol name, or `duplicates` (`"all"` / `"cross-module"`)
pairwise sweep over sidecar code vectors), or inspect an exact dotted symbol signature, members,
(`exact: true`) without importing Python.

## Duplicate scores

A `duplicates` pair ranks by the cosine of its two code vectors. `index` also records the NumPy and SciPy calls in each function body. When two bodies share at least three of those calls, one of them rare in the package, and the cosine is at least 0.75, the score rises by up to 60% of the gap to 1.0. The pair then also reports `code_similarity` (the plain cosine) and `shared_calls`. Sidecars written before this change have no calls, so their pairs rank by cosine alone.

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
