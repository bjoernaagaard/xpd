Search bundled and project-local (`.xpd/indexes/`) Python APIs, rules, and house-style recipes
by natural-language task (`query`) or workflow role (`role`), find nearest definitions by code
similarity (`code` snippet, `similar_to` symbol name, or `duplicates` (`"all"` / `"cross-module"`)
pairwise sweep over sidecar code vectors), or inspect an exact dotted symbol signature, members,
(`exact: true`) without importing Python.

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
