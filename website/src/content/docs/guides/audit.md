---
title: Audit a repository
description: Run a read-only static audit across xpd check diagnostics and --since git regression deltas.
---

Run `uvx xpd@latest audit` (or `uvx xpd@latest check --audit`, `--strict-clean`, or `--since`) to roll up `xpd check` diagnostics and `--since` git regression deltas into one read-only report without executing project code. For recorded data-science review workflows and ledger debt, use `xpo audit`.

```mermaid
flowchart LR
    Paths["Target paths"] --> Check["xpd check (read-only)"]
    Git["Optional --since commit"] --> Diff["New and resolved deltas"]
    Check --> Report["Text summary or JSON schema v1"]
    Diff --> Report
```

## Run a default audit

`xpd audit` runs the static linter (including the `optimize`, `harden`, and `untangle` rule packs). Terminal runs print a summary, and piped runs print versioned JSON (`schema_version: 1`).

```sh
uvx xpd@latest audit src/
uvx xpd@latest audit src/ --format json
```

| Flag | Purpose |
| --- | --- |
| `--since <commit>` | Compare current issues against an earlier Git commit |
| `--strict-clean` | Exit `1` on any check error or warning |
| `--fail-on-regression` | Exit `1` when `--since` finds net new issues, or when `check` reports errors |
| `--format text` or `--format json` | Select human summary text or machine-readable JSON |

## Gate pull requests against regressions

Use `--since` with `--fail-on-regression` in CI or local pre-push checks to block newly introduced issues while leaving pre-existing technical debt visible without breaking builds.

```sh
uvx xpd@latest audit src/ --since origin/main --fail-on-regression
```

`uvx xpd@latest audit --since` checks out the baseline commit once into a temporary index, compares linter issue multisets, and reports both `new` and `resolved` counts.

See [`xpd audit`](../../commands/audit/) and [`xpd check`](../../commands/check/) for the full flag list and exit status.
