Run `xpd doctor` at a Python project root to verify and converge `pyproject.toml`, managed test guards, and lock files against xpd's strict core (Ruff, `ty 1.1.0`, `pytest 9.2`, and `uv` supply-chain checks) plus composable overlays.

```mermaid
flowchart LR
    Read["Read pyproject.toml and overlays"] --> Plan["Compute strict core and overlay diff"]
    Plan --> Check["--check runs isolated ruff, ty, uv, and pytest probes"]
    Plan --> Apply["--apply or start runs xpd.doctor.workflow in Duroxide"]
    Apply --> Rollback["Automatic rollback on lock or verify failure"]
    Apply --> Audit["Waivers and drift appear in xpd audit and xpd quest"]
```

## Modes

| Mode | Command | Behavior |
| --- | --- | --- |
| Read-only report | `xpd doctor` | Prints planned changes, conflicts, managed test files (`tests/conftest.py` and `tests/ruff.toml`), benchmark hints, and a unified diff without writing files or creating `<git-common-dir>/xpd-ledger.sqlite`. |
| CI and hook gate | `xpd doctor --check` | Runs isolated `ruff`, `uv lock --check`, `UV_LOCKED=1 ty check`, and `pytest --collect-only` probes under an empty `XDG_CONFIG_HOME`. Exits `1` on unwaived drift or `2` on invalid config, waivers, or conflicting overlays. |
| Durable apply | `xpd doctor --apply [--overlay ...]` | Runs the deterministic `xpd.doctor.workflow` Duroxide orchestration (`Snapshot`, `WriteFiles`, `RefreshLocks`, `Verify`) and rolls back every touched file to exact pre-apply bytes on failure. |
| Interactive workflow | `xpd doctor start`, `waive`, `status`, `resume` | Starts a tracked run, records strict-core waivers with a mandatory reason (surfaced as `RecordedDebt` in `xpd audit --fail-on-debt-increase`), checks status, or resumes an interrupted run. |
| Machine-readable spec | `xpd doctor --dump-spec [--overlay ...]` | Emits the composed `EffectiveSpec` JSON without inspecting a project. |

## Composable overlays

Select overlays with `--overlay` or `[tool.xpd.doctor].overlays`.

| Group | Available overlays |
| --- | --- |
| Build backend (at most one) | `uv-build` (default), `hatch-vcs`, `maturin`, `scikit-build-core`, `meson-python` |
| Project target | `pure-lib`, `cli-app`, `pep723-script`, `container` |
| Domain typing and lint | `pure-python`, `scientific`, `legacy-baseline`, `py314` |
| Profiling and benchmarking | `perf`, `bench` (exports benchmark hints to `xpd optimize`) |

## Exit status

- `0`: Project configuration matches the composed strict core and overlays, or `--apply` converged cleanly.
- `1`: Unwaived drift or verification failures remain under `--check` or `--apply`.
- `2`: Invalid configuration, unknown or conflicting overlays, or schema and waiver errors.

## Example

```console
$ xpd doctor --help | sed -n '/^Usage:/p'
Usage: xpd doctor [OPTIONS] [COMMAND]
```
