# Checks, 3-mode fixes, audits, map, index, built-in packs, and equiv

Read this file when running `xpd audit`, `xpd fix`, `xpd plan` / `xpd apply-plan`, `xpd map`,
`xpd index`, `xpd catalog`, built-in `optimize`/`harden`/`untangle` packs, `[tool.xpd]` settings,
or `xpd equiv`.

## Read-only audit gates (`xpd audit` / `uvx xpd@latest check --audit`)

Audit mode aggregates `xpd check` diagnostics and `--since` regression deltas without executing
project code. For recorded data-science review workflows and ledger debt, use `xpo audit`.

| Question | Command | Fails (exit 1) when |
| --- | --- | --- |
| Is the tree clean? | `uvx xpd@latest audit <paths> --strict-clean --format json` | Any check error or warning remains. For authorized cleanup only, validate and follow `next.command` and `next.then` until `next` is `null`. |
| Did changes add regressions? | `uvx xpd@latest audit <paths> --since <commit> --fail-on-regression --format json` | Net new check issues vs `<commit>`, or remaining check errors. |

Audit flags on `xpd check` (`--audit`, `--since`, `--strict-clean`, `--fail-on-regression`)
conflict with `--fix`, `--review`, `--unsafe-fixes`, `--plan`, and `--apply-plan`.

## 3-mode fix contract

1. **Safe automatic fixes**: `uvx xpd@latest fix <paths>` (or `uvx xpd@latest check <paths> --fix`) rewrites verified
   behavior-preserving issues.
2. **Unsafe automatic fixes**: `uvx xpd@latest fix <paths> --unsafe` (or
   `uvx xpd@latest check <paths> --fix --unsafe-fixes`) adds rewrites that can change edge-case behavior;
   inspect `git diff` after applying. It never deletes files or definitions
   (`untangle/orphaned-module` and `untangle/unreferenced` require opt-in deletion plans below).
3. **Typed-hole fix plans and RefactorBriefs**:
   - Inspect: `uvx xpd@latest plan <paths> --format json` (or `uvx xpd@latest check <paths> --plan --format json`, or MCP
     `fix_plan`).
   - Answer: build `{"answers": [{"plan_id": "...", "params": {...}, "file_sha256": "..."}]}` using
     the emitted `holes`, `choices`, `evidence` (including `example` when no auto-default exists),
     and `candidates`. Deletion plans (`untangle/orphaned-module`, `untangle/unreferenced`) require
     explicit `"confirm_delete": true`.
   - Apply: `uvx xpd@latest apply-plan answers.json --format json` (or `uvx xpd@latest check <paths> --apply-plan -`, or
     MCP `fix_apply_plan`). Applies atomically through libcst validation and a rollback journal;
     stale `file_sha256` rolls back the entire batch.
   - `refactor-brief` plans (emitted for `untangle/duplicate-definition`,
     `python/default-only-subclass`, `untangle/single-use-wrapper`, and similar refactors) provide
     a structured `contract`, `snippet`, and `verify` hint for manual refactoring; edit directly
     and re-verify with `xpd check` (and `xpd equiv` when listed).

## Structural map (`xpd map`)

Run `uvx xpd@latest map <paths> [--oversized-lines 500] --format json` to print a deterministic JSON map
(`total_files`, `total_lines`, `total_statements`, `files`, `leads`) of Python modules, resolved
direct importers, entrypoints, oversized modules, and cleanup leads without importing Python.

## Local and `.venv` package indexing (`xpd index`)

Run `uvx xpd@latest index <target> [--package <name>] [--version <ver>] [--out .xpd/indexes] [--write-vectors] --format json`
to index a local Python file/package or installed `.venv` package into a schema-v2 JSON sidecar
under `.xpd/indexes/<package>.json`.

- `xpd find` and `untangle/default-argument` **auto-discover** `.xpd/indexes/*.json` in the project
  root without needing `--index`.
- Pass `--write-vectors` to also emit companion `EmbeddingGemma` vectors for semantic search.

## Rule catalog (`xpd catalog`)

Inspect active rules and metadata with `uvx xpd@latest catalog [--builtin] [--rule <pack-or-rule>] [--severity <level>] [--category <cat>] --format json`.

## Project configuration (`[tool.xpd]`)

Configure in nearest `pyproject.toml` (`[tool.xpd]`) or `$XDG_CONFIG_HOME/xpd/config.toml`:

- `style = "strict"`: promotes house-style `info` rules to `warning` in `xpd check` and `xpd lsp`.
- `languages = ["ts", "go", "rust"]`: scans non-Python languages alongside `.py` files (non-Python
  files also scan automatically when explicitly named or in directories without `.py` files).
- `safe-numeric = false`: opts out of numeric-safety gates when needed (default `true`).

## Built-in `optimize`, `harden`, `untangle`, and bloat rules

These packs run inside `xpd check` with zero ledgers. Only with approval, suppress an intentional hit on the line above
with `# ast-grep-ignore: <pack>/<rule>` (Python) or `// ast-grep-ignore: <pack>/<rule>`
(JS/TS/Go/Rust); unused suppressions report as `xpd/unused-suppression`.

| Pack | Scope | Rules |
| --- | --- | --- |
| `optimize` | Single-file | `repeated-call` (`warning`), `repeated-mask` (`warning`), `materialized-for-one` (`warning`), `loop-invariant-call` (`info`), `linear-scan-in-loop` (`info`) |
| `harden` | Single-file | `disabled-test` (`warning`, non-Python; Python uses `python/test-skip`), `sleep-or-retry` (`info`), `flaky-test-heuristic` (`hint`) |
| `untangle` | Workspace pass (directories) | `unreferenced` (`warning`), `import-cycle` (`warning`), `package-cycle` (`warning`, `replace-node` plan), `bypassed-package-facade` (`warning`, unsafe fix to the facade import), `unused-dependency` (`warning`, `remove-project-dependency` plan edits `pyproject.toml`; run `uv lock` after), `duplicate-definition` (`warning`, `RefactorBrief` for >=80-token clones), `default-argument` (`info`, safe fix), `orphaned-module` (`hint`), `single-use-module` (`hint`), `single-use-wrapper` (`hint`, `RefactorBrief` for 1-caller thin wrappers) |
| `python` bloat | Single-file | `python/default-only-subclass` (`warning`, `RefactorBrief` for undecorated subclasses only setting defaults or forwarding `super().__init__`) |

## Rule conflict priority

When two rules pull in opposite directions, the higher level wins:

1. Performance rules in `optimize` and library packs (e.g. `optimize/repeated-call`).
2. Clean-code rules in a library pack (e.g. `pandas/inline-column-list`).
3. Standard-library `python` pack rules (e.g. `python/function-too-large`).

## Equivalence proof (`xpd equiv`)

- `uvx xpd@latest equiv script.py --since HEAD` (or `uvx xpd@latest equiv old.py new.py`): runs both versions in isolated
  Python processes and proves the resulting pandas `DataFrame` or `Series` named `result` matches.
- Pass `--contract <file>` when proving a pandas-to-Polars migration contract.
