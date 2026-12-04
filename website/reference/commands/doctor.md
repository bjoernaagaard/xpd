Run `xpd doctor` at a Python project root to verify and converge `pyproject.toml`, managed test guards, and lock files against xpd's strict core (Ruff, `ty 1.1.0`, `pytest 9.2`, and `uv` supply-chain invariants) plus composable overlays (build backends, project targets, domain typing/linting, and `perf`/`bench` profiling toolchains).

```mermaid
flowchart LR
    Read["Read pyproject.toml & overlays (Tokio-free)"] --> Plan["Compute StrictCore + Overlay diff"]
    Plan --> Check["--check: isolated ruff / ty / uv / pytest probes"]
    Plan --> Apply["--apply / start / waive / resume: xpd.doctor.workflow (Duroxide)"]
    Apply --> Rollback["Auto-rollback on lock or verify failure"]
    Apply --> Audit["Surface waivers & drift in xpd audit / xpd quest"]
```

## Modes

- **Read-only report (`xpd doctor`):** Prints planned changes, conflicts, managed test files (`tests/conftest.py` and `tests/ruff.toml`), benchmark hints, and a unified diff without touching disk or creating `<git-common-dir>/xpd-ledger.sqlite`.
- **CI / hook check (`xpd doctor --check`):** Runs isolated `ruff`, `uv lock --check`, `UV_LOCKED=1 ty check`, and `pytest --collect-only` probes under an empty `XDG_CONFIG_HOME`, exiting `1` on unwaived drift or `2` on invalid schema/waivers/conflicting overlays.
- **Durable apply (`xpd doctor --apply [--overlay ...]`):** Runs the deterministic `xpd.doctor.workflow` Duroxide orchestration in `<git-common-dir>/xpd-ledger.sqlite` (`Snapshot -> WriteFiles -> RefreshLocks -> Verify`), rolling back every touched file to exact pre-apply bytes on failure.
- **Interactive workflow (`start`, `waive`, `status`, `resume`):** Start a tracked workflow, record strict-core waivers with a mandatory reason (surfaced as `RecordedDebt` in `xpd audit --fail-on-debt-increase`), inspect status, or resume an interrupted run.
- **Machine-readable spec (`xpd doctor --dump-spec [--overlay ...]`):** Emits the composed `EffectiveSpec` JSON.

## Composable overlays

Select overlays via `--overlay` or `[tool.xpd.doctor].overlays`:

- **Build backends (at most one):** `uv-build` (default), `hatch-vcs`, `maturin`, `scikit-build-core`, `meson-python`.
- **Targets:** `pure-lib`, `cli-app`, `pep723-script`, `container`.
- **Domain typing & lint:** `pure-python`, `scientific`, `legacy-baseline`, `py314`.
- **Profiling & benchmarking:** `perf`, `bench` (exports benchmark hints to `xpd optimize`).

## Exit status

- `0`: Project configuration matches the composed strict core and overlays, or `--apply` converged cleanly.
- `1`: Unwaived drift or verification failures remain under `--check` or `--apply`.
- `2`: Invalid configuration, unknown or conflicting overlays, or schema/waiver errors.

## Example

```console
$ xpd doctor --help | sed -n '/^Usage:/p'
Usage: xpd doctor [OPTIONS] [COMMAND]
```
