# CLI contract: tach-retirement rules

These are mockup transcripts for `SPEC.md` slices S1–S3. The output format matches `xpd 11.2.0`, `xpd check --format text`: `path:line:col: severity [pack/rule] [mark] message`. Exit codes are unchanged: 0 clean, 1 on an issue at or above `--fail-on`, 2 if xpd can't run.

## 1. `untangle/package-cycle`

Happy path (every consumer repo today):

```console
$ xpd check src/skpower --rule untangle/package-cycle --fail-on warning
xpd: no issues
$ echo $?
0
```

Violation: one side imports inside a function, which `import-cycle` does not see:

```console
$ xpd check src/skpower --rule untangle/package-cycle --fail-on warning
src/skpower/curves/steps.py:4:1: warning [untangle/package-cycle] [plan] Subpackages skpower.curves and skpower.distributions import each other: curves/steps.py:4 imports skpower.distributions, distributions/_piecewise.py:9 imports skpower.curves (inside a function).
xpd: 1 issue, 1 with a fix plan from --plan
$ echo $?
1
```

- `--plan` emits a `refactor-brief`: move the shared code into a leaf sibling, or reverse one edge. There is no direct fix.
- The finding is not reported in these cases:
  - every importing file is in the Test, Generated or Vendor zone;
  - the cycle runs only through `P/__init__.py`;
  - the component contains only flat files. That is `import-cycle`'s job.

## 2. `untangle/bypassed-package-facade`

Happy path: `from promptor.lab import registry`, where `registry` is listed in `promptor.lab.__all__`:

```console
$ xpd check src/promptor --rule untangle/bypassed-package-facade --fail-on warning
xpd: no issues
```

Violation in Production code, rewritten with the unsafe fix:

```console
$ xpd check src/skpower --rule untangle/bypassed-package-facade
src/skpower/adequacy/margin.py:3:1: warning [untangle/bypassed-package-facade] [*] skpower.adequacy imports Steps from skpower.curves.steps, past the skpower.curves facade that exports it.
xpd: 1 issue, 1 fixable with --fix --unsafe-fixes
$ xpd check src/skpower --rule untangle/bypassed-package-facade --fix --unsafe-fixes
-from skpower.curves.steps import Steps
+from skpower.curves import Steps
xpd: fixed 1 issue
```

- The fix is unsafe because it can create an eager import cycle. `verify-fixes` re-lints `import-cycle` too.
- When no facade exports the symbol, the finding carries `[plan]` (`refactor-brief`: export it from the facade or stop importing it).
- These imports are not reported:
  - from Test, Script (`experiments/`, `scripts/`) or Config files;
  - of paths with any `_`-prefixed segment below the boundary, which `PLC2701` and `intra-package-private-import` already cover;
  - through a facade whose `__all__` is dynamic or absent.

## 3. `untangle/unused-dependency`

Happy path (scikit-power, dynd-warehouse; promptor's `plotly` is automatically exempt through `pandas/missing-plotly`):

```console
$ xpd check src/skpower --rule untangle/unused-dependency --fail-on warning
xpd: no issues
```

Violation:

```console
$ xpd check src/skpower --rule untangle/unused-dependency --fail-on warning
pyproject.toml:14:3: warning [untangle/unused-dependency] [plan] httpx is declared in [project].dependencies but no Production or Script file imports httpx.
xpd: 1 issue, 1 with a fix plan from --plan
$ xpd check src/skpower --rule untangle/unused-dependency --plan > plan.json
$ xpd check --apply-plan plan.json
-  "httpx>=0.29.0",
xpd: applied 1 plan (remove-project-dependency). Run `uv lock` to refresh uv.lock.
```

- The plan is a local text edit to `pyproject.toml`. It needs no `confirm_delete` (decision D6) and never calls uv.
- The rule stays silent instead of guessing when:
  - there is no venv;
  - the distribution's `.dist-info` is missing;
  - the distribution is used only by tests;
  - the dependency is listed in `runtime-dependencies`.

Exemption config:

```toml
[tool.xpd.untangle]
runtime-dependencies = [
  { names = ["some-plugin"], reason = "Loaded through an entry point, never imported." },
]
```

Config errors (exit 2), worded like `allowed-duplicates`:

```console
$ xpd check src
xpd: invalid [tool.xpd.untangle].runtime-dependencies entry in pyproject.toml: `reason` must be a nonempty string
$ echo $?
2
```
