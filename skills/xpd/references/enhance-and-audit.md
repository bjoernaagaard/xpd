# Audits, built-in quality packs, rules, and doctor

Read this file when running `xpd audit`, `xpd check` (`optimize`, `harden`, `untangle`),
`xpd rules`, `xpd equiv`, or `xpd doctor`.

## `xpd audit`

The audit reads `xpd check` issues, `xpd doctor` status, and any selected domain ledger workflows
without executing project code. Choose the gate for the question at hand.

| Question | Command | Failure condition |
| --- | --- | --- |
| Is the current tree clean? | `xpd audit <paths> --strict-clean --format json` | Any `xpd check` error or warning, doctor drift, blocking workflow finding, open fix or newly accepted debt. `next.command` names the one command to run, and `next.then` says what to do with its output. `next` is `null` only when the tree is clean. Use this gate to finish a full cleanup. |
| Did the change introduce findings? | `xpd audit <paths> --since <commit> --fail-on-regression --format json` | New check issues or workflow findings relative to the commit. |
| Did the ledger gain exceptions? | `xpd audit <paths> --fail-on-debt-increase --format json` | Newly accepted findings or checklist exceptions since the previous run. Add `--since <commit>` to compare against runs finished at or before that commit. |

## Built-in `optimize`, `harden`, and `untangle` rule packs

Codebase cleanup, reliability, and performance checks run directly inside `xpd check` with zero
SQLite ledgers and full inline suppression support (`# ast-grep-ignore: <pack>/<rule>` in Python,
`// ast-grep-ignore: <pack>/<rule>` in JS/TS/Go/Rust):

| Pack | Scope | Rules |
| --- | --- | --- |
| `optimize` | Single-file | `repeated-call` (`warning`), `repeated-mask` (`warning`), `materialized-for-one` (`warning`), `loop-invariant-call` (`info`), `linear-scan-in-loop` (`info`) |
| `harden` | Single-file | `disabled-test` (`warning`, non-Python; Python uses `python/test-skip`), `sleep-or-retry` (`info`), `flaky-test-heuristic` (`hint`) |
| `untangle` | Cached workspace pass (directory targets) | `unreferenced` (`warning`), `import-cycle` (`warning`), `default-argument` (`info`), `orphaned-module` (`hint`), `single-use-module` (`hint`) |

Non-Python files (JS/TS/Go/Rust) are automatically scanned when a directory contains no `.py`
files, when explicit file paths are passed, or when `[tool.xpd] languages = [...]` is configured
in `pyproject.toml`.

## Rule interactions

When two xpd rules pull in different directions, the higher level wins.

| Level | Rules | Example |
| --- | --- | --- |
| 1 | Performance rules in `optimize` and library packs | `optimize/repeated-call` |
| 2 | Clean code rules in a library pack | `pandas/inline-column-list` |
| 3 | Rules of the `python` pack about the standard library | `python/function-too-large` |

`.github/scripts/check_rule_conflicts.py` fails when a rule page recommends code that a higher level reports.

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
