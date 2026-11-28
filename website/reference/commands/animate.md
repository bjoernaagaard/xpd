Inspect and render editable ManimGX scenes. See the [animation guide](../../guides/animate/)
for setup, layout inspection, previews, and fresh-session revisions over the CLI and MCP.

## Examples

```console
$ xpd animate --help
...
```

## Exit status

The subcommand reports its own status. Layout issues found by `inspect` exit 1.
A failed setup or render exits 2. An interrupted render exits 130.
