Start a create run from a declared figure spec. xpd validates the spec, routes the reader task to a form, scaffolds the figure file, then renders and measures it. When more than one form fits the declared columns, the run stops at routing and lists the candidates. The output file must not exist yet.

The [`xpd charts create`](../) page lists every stage.

## Example

```console
$ xpd charts create start --help
...
```
