Survey `harden`, `discover`, `untangle`, and `optimize` together, recommend which improvement tracks have signal, and coordinate running any subset or all four without merging their gates.

All four tracks survey Python, Go, Rust, JavaScript, and TypeScript. The ledgers use native source analysis for Go, Rust, JavaScript, and TypeScript. Python also uses xpd rules.

| Track | Examples of Go and Rust evidence |
| --- | --- |
| Harden | Empty error branches, fixed waits and skipped tests |
| Discover | Public names defined in multiple modules |
| Untangle | Local dependency maps, cycles and copies |
| Optimize | Repeated scans in loops and collections built to read one item |

Individual ledgers accept project checks at start. Optimize can also time a workload command.

## Examples

```console
$ xpd enhance --help
...
```

## Exit status

`0` when triage or coordination completes cleanly. `2` when xpd cannot read the repository or a durable workflow fails.
