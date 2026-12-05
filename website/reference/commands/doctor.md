Run `xpd doctor` at a Python project root to verify and converge `pyproject.toml`, managed test guards, and lock files against xpd's strict core (Ruff, `ty 1.1.0`, `pytest 9.2`, and `uv` supply-chain checks) plus composable overlays.

```mermaid
flowchart LR
    Read["Read pyproject.toml and overlays"] --> Plan["Compute strict core and overlay diff"]
    Plan --> Report["Plain run: offline report, online probes listed as unverified"]
    Plan --> Check["--check runs isolated ruff, ty, uv, and pytest probes"]
    Plan --> Apply["--apply or start runs xpd.doctor.workflow in Duroxide"]
    Apply --> Rollback["Lock or verify failure restores every touched file"]
    Apply --> Audit["Waivers and drift appear in xpd audit and xpd quest"]
```

## Modes

| Mode | Command | Behavior |
| --- | --- | --- |
| Read-only report | `xpd doctor` | Prints planned changes, conflicts, managed files, `advice_notes`, benchmark hints, and a unified diff. It writes no file and creates no `<git-common-dir>/xpd-ledger.sqlite`, and it exits `0` even when drift remains. |
| CI and hook gate | `xpd doctor --check` | Runs isolated `ruff`, `uv lock --check`, `UV_LOCKED=1 ty check`, and `pytest --collect-only` probes under an empty `XDG_CONFIG_HOME`. Exits `1` on unwaived drift or `2` on invalid config, waivers, or conflicting overlays. |
| Durable apply | `xpd doctor --apply [--overlay ...]` | Runs the deterministic `xpd.doctor.workflow` Duroxide orchestration (`Snapshot`, `WriteFiles`, `RefreshLocks`, `Verify`) and reports the final `stage` described under Apply outcomes. |
| Interactive workflow | `xpd doctor start`, `waive`, `status`, `resume` | Starts a tracked run, records strict-core waivers with a mandatory reason (surfaced as `RecordedDebt` in `xpd audit --fail-on-debt-increase`), checks status, or resumes an interrupted run. |
| Machine-readable spec | `xpd doctor --dump-spec [--overlay ...]` | Emits the composed `EffectiveSpec` JSON without inspecting a project. |

## Offline report and unverified probes

A plain `xpd doctor` runs only the local Ruff settings probe. It skips the online probes and names each one in `probes.unverified`, so a clean report never claims that the lock, ty, pytest, or audit checks passed.

| Field | Meaning |
| --- | --- |
| `probes.unverified` | Probes that were skipped or could not run, such as `uv lock check skipped in offline mode`, `ty check skipped in offline mode`, `pytest collect skipped in offline mode`, and `uv audit skipped in offline mode`. A probe whose executable is missing from the project venv and `PATH` is listed here too. |
| `advice_notes` | Overlay guidance that doctor prints but never enforces, such as the profiling playbook of the `perf` overlay. |

Run `xpd doctor --check` to execute the online probes and fail on what they find.

## The `[tool.xpd.doctor]` table

The table holds only two keys.

| Key | Meaning |
| --- | --- |
| `overlays` | Overlay names to compose on top of the strict core, in addition to auto-detected ones. |
| `waivers` | Array of `{ id, reason }` tables that `xpd doctor waive` records for strict-core settings. |

Older doctors also wrote `schema` and `revision`. Doctor no longer reads them, and `--apply` strips both while it keeps the other keys and comments. Doctor never rewrites legacy tables for you. Each case below is a blocking conflict, so `--check` exits `1` and `--apply` stops with stage `failed` before it writes any file.

| Conflict ID | Trigger | Fix by hand |
| --- | --- | --- |
| `xpd:unknown-doctor-key` | Any `[tool.xpd.doctor]` key other than `overlays`, `waivers`, `schema`, or `revision` | Remove the key. |
| `xpd:legacy-profile` | A `[tool.xpd.profile]` table | Move its settings to `[tool.xpd.doctor]` and delete the table. |
| `pytest:legacy-ini-options` | A `[tool.pytest.ini_options]` table | Move its settings to native `[tool.pytest]` and delete the old table. |
| `ruff:standalone-config` | Any standalone `ruff.toml` or `.ruff.toml` anywhere in the repository | Consolidate Ruff settings into `pyproject.toml` and delete the file. |
| `ty:standalone-config` | Any standalone `ty.toml` anywhere in the repository | Consolidate ty settings into `pyproject.toml` and delete the file. |

## Single TOML manifest and managed test guards

All Ruff, ty, pytest, and uv settings live in one `pyproject.toml`. Doctor never creates `<testpath>/ruff.toml`, and any standalone `ruff.toml`, `.ruff.toml`, or `ty.toml` anywhere in the repository blocks convergence until consolidated and deleted.

In every directory listed in `[tool.pytest].testpaths` that exists in the project (defaulting to `tests` when the list is empty), doctor manages `<testpath>/conftest.py` to ban the `monkeypatch` fixture at collection and setup, and scans test files directly with xpd's Python AST parser for `time.sleep`, `asyncio.sleep`, `anyio.sleep`, and `trio.sleep` (`pytest:forbid-test-sleep:<api>`). Entries in `testpaths` that are absolute, empty, or escape the root with `..` raise a conflict instead.

## Apply outcomes

`--apply`, `start`, `resume`, and `status` report a `stage` with an `error` field when the run did not complete.

| Stage | What happened | Project files | `--apply` exit code |
| --- | --- | --- | --- |
| `completed` | Writes, lock refresh, and verification all succeeded. | Converged | `0` |
| `rolled-back` | Writing files, `uv lock`, or the verify probes failed. The `error` field holds the failing step's output. | Restored to their exact pre-apply bytes, and files that apply created are removed | `1` |
| `failed` | Blocking conflicts stopped the run before any write, or a rollback restore/removal failed after a post-write error. The `error` field lists every conflict or both the trigger and restore errors with affected paths. | Unchanged on pre-write refusal, or partially restored when rollback fails | `1` |

## Composable overlays

Select overlays with `--overlay` or `[tool.xpd.doctor].overlays`.

| Group | Available overlays |
| --- | --- |
| Build backend (at most one) | `uv-build` (default), `hatch-vcs`, `maturin`, `scikit-build-core`, `meson-python` |
| Project target | `pure-lib`, `cli-app`, `pep723-script`, `container` |
| Domain typing and lint | `pure-python`, `scientific`, `legacy-baseline`, `py314` |
| Profiling and benchmarking | `perf`, `bench` (exports benchmark hints to `xpd optimize`) |

## Exit status

- `0`: The plain report finished, the project matches the composed strict core and overlays under `--check`, or `--apply` reached `completed`.
- `1`: Unwaived drift or blocking conflicts remain under `--check`, or `--apply` ended in `rolled-back` or `failed`.
- `2`: Invalid configuration, an unknown or conflicting overlay, or an invalid waiver.

## Example

```console
$ xpd doctor --help | sed -n '/^Usage:/p'
Usage: xpd doctor [OPTIONS] [COMMAND]
```
