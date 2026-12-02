# Audits, enhance tracks, benchmarks, rules, and doctor

Read this file when running `xpd audit`, `xpd enhance` (`untangle`, `harden`, `discover`),
`xpd optimize`, `xpd rules`, `xpd equiv`, or `xpd doctor`.

## `xpd audit`

Run one read-only rollup across `xpd check`, static ledger workflows (`untangle`, `harden`,
`optimize`, `discover`), `--since <commit>` regression deltas, and open ledger debt without
executing project code:

```sh
xpd audit src/ --since HEAD~1 --workflows all --fail-on-regression --format json
```

## `xpd enhance` coordinator and four tracks

Triage all four tracks in one command (`xpd enhance <paths> --format json`) or run a durable
multi-track coordinator:

```sh
xpd enhance start <paths> --format json
xpd enhance select <run> --workflows harden,untangle
xpd enhance advance <run> --note "<summary>"
xpd enhance status <run> --format json
```

Go, Rust, JavaScript, and TypeScript use source analysis without Python `xpd check` rules.

| Track | Command | Key findings and special gates |
| --- | --- | --- |
| `untangle` | `xpd enhance untangle <paths>` | Coupling (`--map` for Python, Go, Rust, JS, TS), copies, near copies, `look-alike` functions, classes and modules that share most of their code, parameters or name words, pass-through wrappers, `symbol-alias`, `getattr-shim`, `parameter-alias`, `defensive-coercion`, `reexport-hop`, dead or facade modules. Supports `--move <from> <to>`, `--inline-facade <file>` (`--apply`), and goals `shorter` or `design`. |
| `harden` | `xpd enhance harden <paths>` | Silent failures (`swallowed-exception`, `import-fallback`, `dual-key-fallback`, `fallback-on-exception`), fixed waits (`sleep-or-retry`), and skipped or flaky tests. Determinism gate runs `--check` twice and requires identical exit code and stdout SHA-256. See `xpd api xpd/recipe/reliability`. |
| `discover` | `xpd enhance discover <paths>` | Plain-text searchability (`name-collision`, `generic-verb-name`, `vague-module-name`, `import-alias`, `wildcard-import`, `hasattr-probe`, `interpolated-key`, `error-message-prefix`). Renames that introduce a `name-collision` fail the gate. |
| `optimize` | `xpd optimize <paths>` | CPU, memory, and I/O waste (`repeated-call`, `repeated-mask`, `loop-invariant-call`, `linear-scan-in-loop`). Pass `--bench "<workload>"` and/or `--adapter perf.py` (`workloads()`, optional `targets()`, optional `comparators()`), with goals `faster`, `both`, or `design`. Follow honest-performance discipline: separate baseline speedup from target adequacy, track strong comparator gaps, hardware or cgroup ceilings, `p95` tail latency, loaded-code verification, and negative or abandoned results. |

## `xpd rules`, `xpd equiv`, and `xpd doctor`

- `xpd rules outline <paths> --format json`: map classes, functions, and imports before reading
  large files.
- `xpd rules run --pattern '<code>' <paths> --json`: run structural ast-grep queries or rewrites
  (also `xpd rules new` and `xpd rules test` for custom packs).
- `xpd equiv script.py --since HEAD` (or `old.py new.py`): execute both versions and prove the
  resulting pandas `DataFrame` or `Series` named `result` matches.
- `xpd doctor [--kind <kind>] [--tools ruff,ty,pytest] [--check] --format json`: audit
  `pyproject.toml` Ruff, ty, and pytest settings against xpd's profile (`--tools` scopes to a
  subset, `--check` exits 1 on drift, and `--apply` runs only when the user asks to edit config).
