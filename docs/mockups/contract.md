# Contract: xpd 11.4.0 and the fleet pin/tach guards

## Happy paths

```console
$ uvx xpd@latest check src --fail-on warning          # repo with clean deps
All checks passed.                                     # exit 0

$ uvx xpd@latest check . --rule untangle/unused-dependency
pyproject.toml:14: warning[untangle/unused-dependency] `nnaudio` is declared but never imported, invoked, configured or named.
  fix plan: remove-project-dependency (xpd fix-plan --rule untangle/unused-dependency)   # exit 1 with --fail-on warning

$ uvx xpd@latest find --exact numpy.isfinite
[{"kind":"symbol","package":"numpy","name":"numpy.isfinite","callable":"ufunc","parameters":["x"], ...}]   # exit 0

$ python3 ~/src/mise/tasks/fleet-audit.py --static-only
xpd-unpinned: pass (19 repos)          tach-retired: pass (19 repos)          # exit 0
```

## Flags and API (no new flags or config keys, per D3)

| Surface | Change |
| --- | --- |
| `untangle/unused-dependency` | A dependency counts as used if it appears in any of: an import (editable installs mapped through PEP 610 `direct_url.json`); a console script from `entry_points.txt` named in `mise.toml`, `mise-tasks/`, `hk.pkl`, `.github/workflows/*.yml` or `process-compose.yaml`; a `[tool.<name>]` table; a string literal or YAML/TOML value equal to the import or distribution name; a non-console entry-point group |
| `untangle/import-cycle` (Rust) | Edges from a module to its own ancestors are dropped. `crate::a::b::X` resolves to `a/b.rs` |
| `find` / `discovery_gate` | Every stub-annotated ufunc in NumPy and `scipy.special` is indexed as `callable: "ufunc"` |
| MCP `check` / `audit` | `issues[].file` and `related[].file` are relative to the project root |
| fleet-audit `xpd-unpinned` | New static check |
| fleet-audit `tach-retired` | The existing tach and complexipy lists turn into a "must be absent" check |

## Exit codes

| Command | 0 | 1 | 2 |
| --- | --- | --- | --- |
| `xpd check` | no findings at or above `--fail-on` | findings at or above `--fail-on` | usage error, or unreadable `pyproject.toml` |
| `fleet-audit --static-only` | every check passes | at least one check fails (each failure printed as `repo:path:line`) | bad flags |

## Errors

```console
$ python3 ~/src/mise/tasks/fleet-audit.py --static-only
FAIL xpd-unpinned: dynd-platform/mise.toml:3 pins xpd ("pipx:xpd" = "10.5.0"); run `uvx xpd@latest` instead
FAIL xpd-unpinned: xpo/pyproject.toml:12 constrains xpd (xpd>=10.0.0); depend on bare `xpd`
FAIL tach-retired: dynd-platform/hk.pkl:41 runs tach; use ty plus `uvx xpd@latest check` (untangle rules)
# exit 1

$ uvx xpd@latest check . --rule untangle/unused-dependency   # editable dep, direct_url.json missing
# no finding for that dependency (skipped, never guessed); exit 0
```
