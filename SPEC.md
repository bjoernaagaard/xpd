# SPEC: xpd 11.4.0, one release that closes the post-11.3 sweep

## Goal

Ship **one** xpd release (11.4.0) that fixes every defect found after 11.3.0. Leave the fleet with no xpd pins and no tach. A sweep of the release candidate across the fleet must have every finding classified before the tag exists.

## Users and flows

1. **Repo maintainer runs xpd.** Every repo calls `uvx xpd@latest` from mise tasks, hk steps and CI. No repo pins xpd: no `pipx:xpd` entry, no `xpd==`, `xpd@<version>`, `xpd>=` or `xpd~=`. xpo and xpv depend on bare `xpd`.
2. **Maintainer reads an `untangle/unused-dependency` finding.** It appears only when a dependency has no trace anywhere in the project. Any one of these counts as use:
   - imports, including editable installs mapped to their source tree;
   - console scripts invoked from task files;
   - a `[tool.<name>]` table;
   - a string literal or config value naming the import or distribution;
   - entry-point plugin groups.
3. **Maintainer reads an `untangle/import-cycle` finding in Rust.** A child module that uses its ancestor's items (`super::X`, `crate::<ancestor>::X`) does not count as a cycle.
4. **Agent uses `find` / `discovery_gate`.** Every NumPy and `scipy.special` ufunc exported from the stubs is indexed as `callable: "ufunc"`, so `discovery_gate` passes on `np.isfinite`, `np.maximum` and similar calls.
5. **Agent reads MCP `check`/`audit` output.** Every `file` field is relative to the project root, matching the messages and the server instructions.
6. **Agent follows the xpd skill.** It documents `package-cycle`, `bypassed-package-facade`, `unused-dependency` and the `remove-project-dependency` plan kind. The python-env skill tells repos to run `uvx xpd@latest` and never pin it.
7. **Fleet audit.** `fleet-audit --static-only` fails on any xpd pin and on any tach or complexipy leftover.

## Decisions (signed in interview, 2026-12-14)

| # | Decision |
| --- | --- |
| E1 | Unpinned form is `uvx xpd@latest`. D5 (pinned xpd in skills CI) is overridden. |
| E2 | A version floor is a pin too. xpo and xpv depend on bare `xpd`. |
| E3 | unused-dependency counts every non-import use listed in flow 2. Only a dependency with no trace anywhere is flagged. |
| E4 | Retire tach fleet-wide (mise, dynd-platform, mashupio, semo, global `pypi:tach`) plus complexipy leftovers in the fleet audit. |
| E5 | Add a fleet-audit static check that fails on xpd pins. |
| E6 | Pre-release gate: run the candidate binary over every Python and Rust repo in `repos.toml`. Classify every finding as a true positive (fixed in the repo) or a false positive (fixed in xpd) before tagging. |
| E7 | Merge the 3 scikit-power near-duplicate helpers. |
| E8 | dynd-platform owns its service commands (`serve:webserver`, `serve:daemon` mise tasks called by mise's units) and spells Postgres storage as `module: dagster_postgres`, so unused-dependency sees both uses (signed 2026-12-14). |

## Defect inventory (all fixed in this spec)

| ID | Owner | Defect | Fix at the invariant |
| --- | --- | --- | --- |
| X1 | xpd `dependency_use.rs` | An editable install's RECORD lists only `_editable_*.pth/.py`, so its real modules look unused | Read `direct_url.json` (`dir_info.editable`) and take the top-level import packages from the source tree's `src/` or root |
| X2 | xpd `dependency_use.rs` | CLI, config and plugin dependencies get flagged (dagster-dg-cli, dagster-webserver, nutpie) | Count `entry_points.txt` console scripts found in task files, `[tool.<name>]` tables, string literals and YAML/TOML values that name the module, and non-console entry-point groups |
| X3 | xpd Rust module graph | A child module's `use super::X` creates a cycle with its parent's `mod child;` | Drop edges from a module to its own ancestors |
| X4 | xpd `py/griffe_index.py` | Only `numpy.add` and `scipy.special.expit` are indexed as ufuncs (hand-curated list) | Derive ufuncs from stub annotations (`_UFunc_Nin{n}_Nout{m}`, `np.ufunc`). Ufunc docstrings are compiled into C, so the reviewed `native-callables.json` entries stay as a summary and input-name overlay (also used by the drift report); they no longer gate what is indexed. Checks: the `discovery_ranking` hk step plus invariant 10 (`--write-vectors`, `find --check indexes/questions.json`) |
| X5 | xpd MCP `check`/`audit` | `file` fields are absolute | Make them relative to the project root, as the messages already are |
| X6 | xpd `samples/untangle/` | verify-fixes never exercises the 3 new rules | Add samples so verify-fixes runs each fix and plan |
| X7 | xpd tests | No frozen rows for the plotly exemption, a missing dist-info, a foreign VIRTUAL_ENV, editable installs, or CLI, config, string and plugin dependencies | Freeze the rows first |
| X8 | xpd local checks | ty_conflicts breaks under a foreign `VIRTUAL_ENV` | The task unsets the foreign env; the check stops depending on the caller's shell |
| X9 | xpd skill docs | The 3 rules and the `remove-project-dependency` plan are undocumented | Update `skills/xpd/SKILL.md` and `references/check-and-audit.md`; regenerate vectors (invariant 10) |
| X10 | xpd `rewrite/native_fixes.rs` | The repeated-call, repeated-mask and loop-invariant-call fixes name the hoisted value `cached_val`, `mask_val` or `invariant_val` (found in semo: `cached_val_1 = sum(results)`) | Name it after the expression: a call takes its callee (`get_x()` → `x`, else `<callee>_result`), a mask takes its compared column or name (`<name>_mask`). Frozen boundary rows first |
| F1 | skills, promptor, dynd-warehouse, dynd-platform | `pipx:xpd` pins (11.3.0 ×3, 10.5.0). The full `rg` sweep over every homelab repo in repos.toml found no others | Remove the pins **and** replace each bare `xpd` invocation: skills `ci` task, promptor/dynd-warehouse/dynd-platform hk `argv = List("xpd", ...)`, and promptor `pycheck.xpd_check_issues` (`shutil.which("xpd")`). All become `uvx xpd@latest` |
| F2 | xpo | `xpd>=10.0.0` floor (xpv has no xpd dependency) | Depend on bare `xpd`. The change lands on xpo main and rides xpo's next release; this spec cuts no extra xpo release. xpo and xpv hk `xpd audit ...` steps also become `uvx xpd@latest audit ...` |
| F3 | skills python-env | Advises pinning `pipx:xpd` | Make xpd the one exception to the pin-checkers line (edit that line in place) |
| F4 | mise | No guard against xpd pins; tach and complexipy leftovers | New fleet-audit check; remove tach from tools, CI, `tach.toml`, the maintenance task and the audit lists |
| F5 | dynd-platform, mashupio, semo | Still use tach | Remove tach; ty plus the xpd untangle rules replace it |
| F6 | scikit-power | 3 near-duplicate helpers. `cluster_score_covariance` is public (`nonparametric.__all__`) | First prove each pair equivalent with a Hypothesis property. Keep the public or module-level name, delete the private twin and update its callers (no aliases). A pair that is not equivalent is renamed so the names state the difference, not merged |
| F8 | promptor | The python-env snapshot thread captured skill text that still advises pinning xpd | Superseded: the user had every python-env program removed from promptor (5c59194), so no snapshot remains to regenerate |
| F7 | mise `ops/gitcafe-ops` Worker | Each release gets a second `workflow_dispatch` Release run on `refs/tags/vX` (xpd #306/#307, xpo #76/#77, xpv #82/#83). Cause: the org webhook (`git.ref_created` → ops.dynd.ai) reaches a Worker deployed 2026-12-11, before the 2026-12-12 commit 807e35a that limits tag dispatch to aakb and manigo | Deploy gitcafe-ops at mise HEAD (approved); verify the `TAG_RELEASE_REPOS` binding, both secrets and a signed ping. No GitCafe issue: the forge behaves as configured |

## Non-goals

- No new xpd config keys (D3 stands). False positives are fixed inside xpd.
- No changes to rule severities (D1 stands).
- No workaround for F7 in the release workflows. The forge owns that bug.
- No more than one release: a defect found after 11.4.0 is tagged waits for a later spec.

## Empty, error and edge states

- **Empty:** a project without `[project.dependencies]`, or without `.venv`, produces no unused-dependency findings and no error.
- **Missing dist-info:** a declared dependency that isn't installed is skipped and never reported as unused (frozen row).
- **Editable install with no `direct_url.json`**, or a source dir that no longer exists: skip that dependency rather than guess.
- **Foreign `VIRTUAL_ENV`:** xpd resolves the project's own `.venv`. The result matches a run without the variable (frozen row).
- **Package-check exemption** (e.g. plotly): never flagged as unused (frozen row).
- **Rust `super::` child to parent:** no cycle. A real sibling cycle (`a` uses `b`, `b` uses `a`) is still reported (frozen row).
- **Stub ufunc without upstream docstring:** still indexed, with an empty summary. The index build fails only if the stub annotation can't be parsed.
- **Fleet audit:** `uvx xpd@latest` is allowed. A `pipx:xpd` entry with any version, `xpd==`, `xpd>=`, `xpd~=` or `xpd@<semver>` fails, and the error names the repo and line.
- **CI runner without `uvx`:** found during the pin-revert slice and fixed in that runner's mise tools. No pin as a workaround.
- **Network-less jail (promptor bubblewrap):** a read-only uv cache makes `uvx xpd@latest` fail (seen on 2026-12-14). promptor's graders already bind the uv cache writable. Any new `uvx xpd@latest` call inside the jail must use the same `writable=[uv_cache]` binding.
- **Fleet-audit scope:** `uv.lock` and other lockfiles are ignored (a lock is not a pin). So are xpd's own release and smoke workflows (`xpd==${release_version}` checks the artifact being shipped) and the archived `docs/specs/`. The global `~/src/mise/conf.d/tools.toml` entry `"pipx:xpd" = "latest"` is allowed because `latest` is not a version; it supplies the xpd MCP server binary.
- **Rust `crate::<ancestor>::<sibling>::X`:** this resolves to the sibling file, not the ancestor's `mod.rs`, so a real sibling edge survives the ancestor-edge drop (frozen row, from xpo `surfaces.rs` → `root.rs`).

## Native Stack

native-only. No third-party packages are evaluated. Everything uses what each repo already has: Rust std plus existing xpd crates (TOML parsing, ast-grep), griffe stub parsing in `py/griffe_index.py`, Python stdlib `importlib.metadata` formats (`entry_points.txt`, `direct_url.json` per PEP 610), `uvx`, mise, and the fleet-audit stdlib Python.

| Need | Native choice |
| --- | --- |
| Editable install mapping | PEP 610 `direct_url.json` plus a source-tree scan |
| Console and plugin use | `entry_points.txt` in the dist-info |
| Ufunc discovery | `.pyi` stub annotations read by griffe (already a build dependency) |
| Running xpd unpinned | `uvx xpd@latest` (sanctioned by `_UVX_LATEST_ALLOWED`) |
| Pin guard | A static check in fleet_audit_static.py |

## Release gate (E6)

1. `cargo build --release` produces the candidate.
2. Run `xpd check . --fail-on warning` over every repo in `repos.toml` on this host. Python repos get all rules; Rust repos get untangle.
3. Record every finding in WORKLOG as TP (fixed in the repo) or FP (fixed in xpd, with a frozen row).
4. Tag only after the sweep reports zero unclassified findings and CI on main is green.
