An agent can read every rule of xpd as a resource. A client can ask the server to complete the
`package` and `rule` parts of a template, so the user picks a value from a list while typing. The
server offers only the rules of the package that is already chosen, so `rule` with the text
`chained` in the pandas pack completes to `chained-assignment`.

## xpd://rules

Every rule as a JSON list, with the same fields as `uvx xpd@latest catalog --format json` and without `doc`.
It lists the project's own rules as well, and reads them again after the project's
`sgconfig.yml`, `xpd.yml` or a rule file has changed.

A client can [subscribe](../../guides/mcp/#get-told-when-rules-change) to the list, to one pack or to one rule.

## xpd://version

The resource holds the installed xpd version and nothing else.

## xpd://rules/{package}

The rules of one pack, such as `xpd://rules/pandas`, as a JSON list.

## xpd://rules/{package}/{rule}

One rule's documentation as Markdown, the same text as its [rule page](../../rules/) and the
`doc` that `xpd catalog` prints. `xpd://rules/pandas/no-inplace` starts like this.

````markdown
`inplace=True` gives no speedup and keeps the call out of a method chain. Assign the result instead.

```diff lang="python"
-df.dropna(inplace=True)
+df = df.dropna()
```
````
