---
title: Audit a repository
description: Run a single read-only audit across xpd check, static ledger workflows, --since regression deltas, and recorded ledger debt.
---

Run `xpd check --audit` (or pass `--strict-clean`, `--since`, or `--workflows`) to combine `xpd check`, static ledger workflows, `--since` regression counts, and recorded ledger debt into one read-only report without executing project code.

```mermaid
flowchart LR
    Paths["Target paths"] --> Check["xpd check (read-only)"]
    Paths --> Workflows["Optional domain workflows (--workflows)"]
    Git["Optional --since commit"] --> Diff["New and resolved deltas"]
    Store["Existing Duroxide store (read-only)"] --> Debt["Accepted debt and open fixes"]
    Check --> Report["Text summary or JSON schema v2"]
    Workflows --> Report
    Diff --> Report
    Debt --> Report
```

## Run a default audit

Without `--workflows`, `xpd check --audit` runs the linter (including the `optimize`, `harden`, and `untangle` rule packs). Terminal runs print a summary table, and piped runs print versioned JSON (`schema_version: 2`).

```sh
xpd check src/ --audit
xpd check src/ --audit --format json
```

Pass `--workflows all` to audit all nine registered domain workflows, or pass a comma-separated subset.

```sh
xpd check src/ --workflows all --format json
xpd check src/ --workflows data-prep,modeling
```

| Flag | Purpose |
| --- | --- |
| `--audit` | Run the read-only repository audit summary |
| `--since <commit>` | Compare current issues and workflow findings against an earlier Git commit |
| `--workflows <list>` | Select specific domain workflows or `all` (none by default) |
| `--strict-clean` | Exit `1` on any check error or warning, blocking workflow finding, open fix, or newly accepted debt |
| `--fail-on-regression` | Exit `1` when `--since` finds net new issues or findings, or when `check` reports errors |
| `--format text` or `--format json` | Select human summary text or machine-readable JSON |

## Gate pull requests against regressions

Use `--since` with `--fail-on-regression` in CI or local pre-push checks to block newly introduced issues while leaving pre-existing technical debt visible without breaking builds.

```sh
xpd check src/ --since origin/main --fail-on-regression
```

`xpd check --since` checks out the baseline commit once into a temporary index, compares linter issue multisets and stable workflow finding IDs, and reports both `new` and `resolved` counts.

## Roll up recorded ledger debt

When a worktree already holds recorded ledger runs in its Duroxide store, `xpd check --audit` reads each workflow's latest snapshot without creating or modifying the database. Each audited workflow entry includes its ledger status (`running`, `completed`, or `failed`), accepted findings count, accepted checklist exceptions, and open fixes.

See [`xpd check`](../../commands/check/) for the full flag list and exit status.
