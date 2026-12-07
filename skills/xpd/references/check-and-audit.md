# Checks, 3-mode fixes, audits, built-in packs, and equiv

Read this file when running `xpd check --audit`, `xpd check --plan` / `--apply-plan`, built-in
`optimize`/`harden`/`untangle` packs, `[tool.xpd]` settings, or `xpd equiv`.

## Read-only audit gates (`xpd check --audit`)

Audit mode aggregates `xpd check` diagnostics, optional static workflow scans (`--workflows all`
or comma-separated names), `--since` regression deltas, and recorded Duroxide ledger debt without
executing project code.

| Question | Command | Fails (exit 1) when |
| --- | --- | --- |
| Is the tree clean? | `xpd check <paths> --strict-clean --format json` | Any check error/warning, blocking workflow finding, open fix, or newly accepted debt. Follow `next.command` and `next.then` until `next` is `null`. |
| Did changes add regressions? | `xpd check <paths> --since <commit> --fail-on-regression --format json` | Net new check issues or workflow findings vs `<commit>`, or remaining check errors. |
| Did ledger debt grow? | `xpd check <paths> --fail-on-debt-increase --format json` | Newly accepted findings or checklist exceptions since the prior run (add `--since <commit>` to anchor). |
| Full domain rollup? | `xpd check <paths> --audit --workflows all --format json` | Read-only summary (`schema_version: 2`); combine with `--since` or `--strict-clean` to gate. |

Audit flags conflict with `--fix`, `--review`, `--unsafe-fixes`, `--plan`, and `--apply-plan`.

## 3-mode fix contract

1. **Safe automatic fixes**: `xpd check <paths> --fix` rewrites verified behavior-preserving issues.
2. **Unsafe automatic fixes**: `xpd check <paths> --fix --unsafe-fixes` adds rewrites that can
   change edge-case behavior; inspect `git diff` after applying. It never deletes files or
   definitions (`untangle/orphaned-module` and `untangle/unreferenced` require opt-in deletion
   plans below).
3. **Typed-hole fix plans**:
   - Inspect: `xpd check <paths> --plan --format json` (or MCP `fix_plan`).
   - Answer: build `{"answers": [{"plan_id": "...", "params": {...}, "file_sha256": "..."}]}` using
     the emitted `holes`, `choices`, `evidence` (including `example` when no auto-default exists),
     and `candidates`. Deletion plans (`untangle/orphaned-module`, `untangle/unreferenced`) require
     explicit `"confirm_delete": true`.
   - Apply: `xpd check <paths> --apply-plan answers.json --format json` (or `-` on stdin, or MCP
     `fix_apply_plan`). Applies atomically through libcst validation and a rollback journal; stale
     `file_sha256` rolls back the entire batch.
   - `refactor-brief` plans provide a structured `contract`, `snippet`, and `verify` hint for manual
     refactoring; edit directly and re-verify with `xpd check` (and `xpd equiv` when listed).

## Project configuration (`[tool.xpd]`)

Configure in nearest `pyproject.toml` (`[tool.xpd]`) or `$XDG_CONFIG_HOME/xpd/config.toml`:

- `style = "strict"`: promotes house-style `info` rules to `warning` in `xpd check` and `xpd lsp`.
- `languages = ["ts", "go", "rust"]`: scans non-Python languages alongside `.py` files (non-Python
  files also scan automatically when explicitly named or in directories without `.py` files).
- `safe-numeric = false`: opts out of numeric-safety gates when needed (default `true`).

## Built-in `optimize`, `harden`, and `untangle` packs

These packs run inside `xpd check` with zero ledgers. Suppress an intentional hit on the line above
with `# ast-grep-ignore: <pack>/<rule>` (Python) or `// ast-grep-ignore: <pack>/<rule>`
(JS/TS/Go/Rust); unused suppressions report as `xpd/unused-suppression`.

| Pack | Scope | Rules |
| --- | --- | --- |
| `optimize` | Single-file | `repeated-call` (`warning`), `repeated-mask` (`warning`), `materialized-for-one` (`warning`), `loop-invariant-call` (`info`), `linear-scan-in-loop` (`info`) |
| `harden` | Single-file | `disabled-test` (`warning`, non-Python; Python uses `python/test-skip`), `sleep-or-retry` (`info`), `flaky-test-heuristic` (`hint`) |
| `untangle` | Workspace pass (directories) | `unreferenced` (`warning`), `import-cycle` (`warning`), `default-argument` (`info`), `orphaned-module` (`hint`), `single-use-module` (`hint`) |

## Rule conflict priority

When two rules pull in opposite directions, the higher level wins:

1. Performance rules in `optimize` and library packs (e.g. `optimize/repeated-call`).
2. Clean-code rules in a library pack (e.g. `pandas/inline-column-list`).
3. Standard-library `python` pack rules (e.g. `python/function-too-large`).

## Equivalence proof (`xpd equiv`)

- `xpd equiv script.py --since HEAD` (or `xpd equiv old.py new.py`): runs both versions in isolated
  Python processes and proves the resulting pandas `DataFrame` or `Series` named `result` matches.
- Pass `--contract <file>` when proving a pandas-to-Polars migration contract.
