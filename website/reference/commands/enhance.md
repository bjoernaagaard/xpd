Survey `harden`, `discover`, `untangle`, and `optimize` together, recommend which improvement tracks have signal, and coordinate running any subset or all four without merging their gates.

JavaScript and TypeScript files feed all four tracks. Discover counts local exports, harden reports silent failures and disabled tests, untangle maps relative module dependencies and detects copies and cycles, and optimize reports unnecessary array work. These ledgers bypass the xpd rule engine for JavaScript and TypeScript. Recorded runs can use an optional project check supplied with `--check`.

## Examples

```console
$ xpd enhance --help
...
```

## Exit status

`0` when triage or coordination completes cleanly. `2` when xpd cannot read the repository or a durable workflow fails.
