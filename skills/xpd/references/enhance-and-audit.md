# Audits, built-in quality packs, rules, and doctor

Read this file when running `xpd check --audit`, `xpd check` (`optimize`, `harden`, `untangle`),
or `xpd equiv`.

## `xpd check --audit`

The audit reads `xpd check` issues and any selected domain ledger workflows
without executing project code. Choose the gate for the question at hand.

| Question | Command | Failure condition |
| --- | --- | --- |
| Is the current tree clean? | `xpd check <paths> --strict-clean --format json` | Any `xpd check` error or warning, blocking workflow finding, open fix or newly accepted debt. `next.command` names the one command to run, and `next.then` says what to do with its output. `next` is `null` only when the tree is clean. Use this gate to finish a full cleanup. |
| Did the change introduce findings? | `xpd check <paths> --since <commit> --fail-on-regression --format json` | New check issues or workflow findings relative to the commit. |
| Did the ledger gain exceptions? | `xpd check <paths> --fail-on-debt-increase --format json` | Newly accepted findings or checklist exceptions since the previous run. Add `--since <commit>` to compare against runs finished at or before that commit. |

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

## `xpd equiv`

- `xpd equiv script.py --since HEAD` (or `old.py new.py`): execute both versions and prove the
  resulting pandas `DataFrame` or `Series` named `result` matches.
