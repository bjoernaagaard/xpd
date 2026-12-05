# Audits, enhance tracks, benchmarks, rules, and doctor

Read this file when running `xpd audit`, `xpd enhance` (`untangle`, `harden`, `discover`),
`xpd optimize`, `xpd rules`, `xpd equiv`, or `xpd doctor`.

## `xpd audit`

The audit reads check issues, static workflow findings and open ledger fixes without
executing project code. Choose the gate for the question at hand.

| Question | Command | Failure condition |
| --- | --- | --- |
| Is the current tree clean? | `xpd audit <paths> --strict-clean --format json` | Any `xpd check` error or warning, doctor drift, blocking workflow finding, open fix or newly accepted debt. In `untangle`, `unreferenced` blocks (oracle-proven in `blocking_kinds.txt`); every unproven kind across the non-presentation workflows is in `advice`. `next.command` names the one command to run, and `next.then` says what to do with its output. `next` is `null` only when the tree is clean. Use this gate to finish a full cleanup. |
| Did the change introduce findings? | `xpd audit <paths> --since <commit> --fail-on-regression --format json` | New check issues or workflow findings relative to the commit. |
| Did the ledger gain exceptions? | `xpd audit <paths> --fail-on-debt-increase --format json` | Newly accepted findings or checklist exceptions since the previous run. Add `--since <commit>` to compare against runs finished at or before that commit. |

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
| `untangle` | `xpd enhance untangle <paths> --limit 0 --format json` | Coupling (`--map` for Python, Go, Rust, JS, TS), copies, near copies, `look-alike` functions, classes and modules that share most of their code, parameters or name words, `parameter-alias`, dead modules. Supports `--move <from> <to>`, `--inline-facade <file>` (`--apply`), and goals `shorter` or `design`. |
| `harden` | `xpd enhance harden <paths> --limit 0 --format json` | Silent failures (`dual-key-fallback`, `fallback-on-exception`), fixed waits (`sleep-or-retry`), and skipped or flaky tests. Determinism gate runs `--check` twice and requires identical exit code and stdout SHA-256. See `xpd api xpd/recipe/reliability`. |
| `discover` | `xpd enhance discover <paths> --limit 0 --format json` | Plain-text searchability (`name-collision`, `generic-verb-name`, `vague-module-name`, `import-alias`, `wildcard-import`, `hasattr-probe`, `interpolated-key`, `error-message-prefix`). Renames that introduce a `name-collision` fail the gate. |
| `optimize` | `xpd optimize <paths> --limit 0 --format json` | CPU, memory, and I/O waste (`repeated-call`, `repeated-mask`, `redundant-key-check`, `loop-invariant-call`, `linear-scan-in-loop`). Pass `--bench "<workload>"` and/or `--adapter perf.py` (`workloads()`, optional `targets()`, optional `comparators()`), with goals `faster`, `both`, or `design`. For recorded pytest captures without running pytest, pass `--pytest-capture MANIFEST` on standalone `xpd optimize` (with `--group-by module --packet N` to rank measured modules first), `xpd optimize start --pytest-capture BASE`, and `xpd optimize finish --pytest-capture AFTER [--ack-workload DIGEST --reason TEXT]`. Hard blockers (missing cases, new skips, failures, errors, ambiguous matches) cannot be acknowledged; changed constructors or test/config blobs require explicit diff review (`reviewed_workload_change`). Fresh benchmarks retain ordered `samples_ms` and structured `timing_verdicts` (`inconclusive_overlap` vs `insufficient_speedup`), while legacy ledgers stay readable and report raw samples unavailable. |

Use `--limit 0` for complete track listings. When a limit hides findings, the command warns
on stderr and reports `"truncated": true`, `shown` and `total` in JSON.

With pre-existing tracked edits, start the ledger from the working tree, for example
`xpd enhance untangle start <paths> --working-tree --check "<command>"`. Gate each fix with
`xpd enhance untangle gate <fix-id> --working-tree`. Use `--staged` on the gate when the
index isolates the fix. Preserve existing edits in both the index and the working tree.

In a checkout where other writers commit, gate each fix with
`xpd enhance untangle gate <fix-id> --commit <rev>`. The gate compares that one commit with
its parent, so commits and uncommitted edits of other writers stay out of the verdict. The
checks run in a copy of the commit when the checkout differs from it, and a check that the
parent commit already fails is reported without rejecting the fix. Findings that outside
commits added do not block `finish`, and `xpd audit --strict-clean` still reports them.

## Rule interactions

When two xpd rules pull in different directions, the higher level wins.

| Level | Rules | Example |
| --- | --- | --- |
| 1 | An optimized operation of a library such as pandas or NumPy, which `xpd optimize` reports | `redundant-key-check` wins over `merge-without-validate` |
| 2 | A clean code rule of a library pack | `pandas/inline-column-list` |
| 3 | A rule of the `python` pack, about the standard library | `python/function-too-large` |

`.github/scripts/check_rule_conflicts.py` fails when a rule page recommends code that a higher level reports.

| Finding or edit | Findings it can introduce | Plan the fix |
| --- | --- | --- |
| `copy`, `near-copy`, `look-alike` | `volatile-import`, `constant-parameter`, `one-caller-parameter` | Put shared behavior with its owner, redirect callers and parameterize only values that vary across callers. |
| Inlining helpers | `python/function-too-large`, `python/module-too-large`, `python/multi-line-call-argument` | Check caller size and call layout before inlining the body. |
| `loop-invariant-call`, `matrix-reduced` | `default-argument`, structural findings in `untangle` | Compute reusable values where their inputs are stable. Keep the existing interface where possible and rescan the surrounding code. |

## `xpd rules`, `xpd equiv`, and `xpd doctor`

- `xpd rules outline <paths> --format json`: map classes, functions, and imports before reading
  large files.
- `xpd rules run --pattern '<code>' <paths> --json`: run structural ast-grep queries or rewrites
  (also `xpd rules new` and `xpd rules test` for custom packs).
- `xpd equiv script.py --since HEAD` (or `old.py new.py`): execute both versions and prove the
  resulting pandas `DataFrame` or `Series` named `result` matches.
- `xpd doctor`: verify and converge a single `pyproject.toml` (any standalone `ruff.toml`, `.ruff.toml`, or `ty.toml` anywhere in the repo blocks with `ruff:standalone-config` or `ty:standalone-config`), managed `<testpath>/conftest.py` monkeypatch guards and AST test-sleep checks (`pytest:forbid-test-sleep:<api>`) for every existing `[tool.pytest].testpaths` directory (`tests` by default), and lock files against xpd's strict core (Ruff, `ty 1.1.0`, `pytest 9.2`, and `uv`) plus composable overlays (`--overlay <name>`). `[tool.xpd.doctor]` holds only `overlays` and `waivers`. Unknown keys (`xpd:unknown-doctor-key`), `[tool.xpd.profile]` (`xpd:legacy-profile`), and `[tool.pytest.ini_options]` (`pytest:legacy-ini-options`) block until fixed by hand. A plain run is offline and lists skipped probes in `probes.unverified`. `--apply` ends `completed`, `rolled-back` (files restored byte for byte), or `failed` (blocked before any write). Run `--apply` or `start` when the user asks to edit config or the audit loop names it.

| Command | What it does |
| --- | --- |
| `xpd doctor [--overlay ...]` | Print planned changes, conflicts, and a unified diff without writing files or creating the SQLite ledger. |
| `xpd doctor --check` | Run isolated `ruff`, `uv lock --check`, `ty check`, and `pytest --collect-only` probes. Exit `1` on unwaived drift or `2` on invalid config. |
| `xpd doctor --apply [--overlay ...]` | Apply edits through the durable `xpd.doctor.workflow` Duroxide orchestration with automatic rollback on failure. |
| `xpd doctor start \| status \| resume` | Start, inspect, or resume a tracked `xpd.doctor.workflow` run in `<git-common-dir>/xpd-ledger.sqlite`. |
| `xpd doctor waive <id> --reason "<why>"` | Record an explicit strict-core waiver in `[tool.xpd.doctor]` (surfaced as `RecordedDebt` in `xpd audit`). |
| `xpd doctor --dump-spec [--overlay ...]` | Print the composed `EffectiveSpec` JSON without inspecting a project. |
