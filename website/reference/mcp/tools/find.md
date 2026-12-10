Search bundled and project-local (`.xpd/indexes/`) Python APIs, rules, and house-style recipes
by natural-language task or workflow role, or inspect an exact dotted symbol signature, members,
and guarding rules without importing Python.

## Example

The call below looks up the exact signature and guarding rules of `pandas.DataFrame.merge`.

```json
{"query":"pandas.DataFrame.merge","exact":true}
```

```json
{"mode":"exact","entry":{"kind":"symbol","package":"pandas","name":"pandas.DataFrame.merge"}}
```

## Errors

Missing both `query` and `role`, unknown workflow roles, or `exact: true` on an unknown name
return MCP errors.
