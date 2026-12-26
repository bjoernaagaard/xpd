# SPEC: Replace tach with general-purpose xpd untangle rules

Status: **Signed off 2026-12-14 (Round 2 confirmed D1–D6, Round 3 dropped the only config key).** Mockups: `docs/specs/2026-12-tach-retirement.html` (visual) and `docs/specs/2026-12-tach-retirement-contract.md` (CLI contract). Slices are tracked in the untracked `WORKLOG.toml` (rdi).
Date: 2026-12-14. Owner repo for new code: `xpd`. Consumers: `skills` (`python-env`), `scikit-power`, `promptor`, `dynd-warehouse`.

## 1. Goal

Remove `tach` (`pypi:tach = 0.35.3`) from all four repositories, the same way `complexipy` was removed. Its checks move to:

- `ty` and Ruff, which already cover most of them;
- three new **zero-config** `xpd` `untangle` rules that help any Python project `xpd` lints.

We do **not** port tach's `[[tool.tach.modules]]` allow-list format into xpd.

## 2. Non-goals

- No per-module `depends_on` allow-lists, layer DSL or interface declarations in `[tool.xpd]`.
- No one-way layer bans, whether through scoped Ruff `TID251` or a new xpd rule. The user approved dropping tach `exact = true` on 2026-12-14 (decision D2).
- No unused-dependency checks for `[dependency-groups]` (dev, test, docs). Pytest plugins and CLI tools in those groups are runtime-only, so the check would mostly produce false positives.
- No change to `untangle/import-cycle`: it stays file-level and eager-only.
- No rewriting of skpower `tests/` or promptor `experiments/` imports to go through facades.

## 3. Decisions (Round 1)

| # | Decision | Choice |
|---|---|---|
| D1 | Rules to ship | All three: `untangle/package-cycle`, `untangle/bypassed-package-facade` and `untangle/unused-dependency`, each at `severity: warning` |
| D2 | Layer bans after dropping `exact = true` | Approved weakening, no bans. The tach tables are `tach sync` snapshots, not designed layers, and cycles stay caught |
| D3 | Config surface | **No new keys** (Round 3). Dependencies that satisfy an active xpd package check are exempt automatically. Zones and cycle import scope are fixed defaults. A false alarm is fixed inside xpd, never with repo config |
| D4 | Rollout | xpd release → bump consumer pins (v11 findings cleared in their own commit) → remove tach per repo → `python-env` skill and promptor graders together |
| D5 | skills after tach | Add a pinned xpd step to skills CI so `import-cycle` keeps covering `scripts/` |
| D6 | Removing a dependency line | No `confirm_delete`. Approving the `fix_apply_plan` answer is the confirmation |

## 4. Coverage after tach

| tach feature (as configured) | Replacement | Status |
|---|---|---|
| `check-external` for undeclared deps | `ty` `missing-direct-dependency = "error"` + `project-manager.project = "uv"` | Exists (skpower, promptor, dynd-warehouse). skills has no `[project]` |
| `check-external` / `unused_external_dependencies` | **`untangle/unused-dependency`** | New |
| `forbid_circular_dependencies` (file level, eager) | `untangle/import-cycle` | Exists |
| `forbid_circular_dependencies` (package level, deferred and `TYPE_CHECKING` edges included) | **`untangle/package-cycle`** | New |
| `exact = true` (every non-edge forbidden) | Nothing; dropped (D2) | At least 547 skpower / 1,626 promptor / 2 dynd-warehouse pairs become silently allowed (lower bounds: "caught" assumed any cycle is reported, but files-only and non-eager file cycles are not) |
| Public interfaces | **`untangle/bypassed-package-facade`**, Ruff `PLC2701`, `untangle/intra-package-private-import`, `untangle/private-import-reexport` | New + exists |
| `require_ignore_directive_reasons`, `unused_ignore_directives` | Ruff `RUF100`, `PGH`; ty `unused-ignore-comment` | Exists. No `tach-ignore` comments exist in the repos |
| `rename = ["sklearn:scikit_learn", "PIL:pillow", "yaml:pyyaml"]` | `.dist-info` `top_level.txt` / `RECORD` lookup | New (automatic, no config) |
| `external.exclude = ["plotly"]` (promptor) | Automatic package-check exemption (`pandas/missing-plotly`) | New (automatic, no config) |
| `external.exclude = ["pandas"]` (dynd-warehouse) | Not needed: optional extras count as declared, and `pandas` is imported | No config |

## 5. Native Stack

| Need | Choice | Why / alternatives |
|---|---|---|
| Import graph | Existing `ModuleImportGraph` (`src/untangle/module_graph.rs`) + `imports::Import` | Already resolves `from pkg import submod` to `submod.py` and records scope (TopLevel/Deferred/TypeChecking) |
| Cycle detection | Existing `dependency_cycles.rs` (Tarjan) | Reused unchanged on a collapsed graph |
| `__all__` | Existing `ModuleFacts.static_all` (`python_facts.rs`) | Static list/tuple only. Dynamic `__all__` means no facade |
| Installed distributions | Existing `venv.rs` `Venv::find_from` / `Distributions` | `find_from(pyproject dir)`, not cwd. dynd-warehouse's venv is `clients/python/.venv` |
| Dependency declarations | Existing pyproject reading in `package_check.rs` (`nearest_pyproject`) + PEP 508 name normalisation | Anchors findings on `pyproject.toml` like package checks do |
| Unused-dependency alternative | deptry (DEP002) | Rejected: it adds a tool while we are removing one, and it cannot see xpd's own package-check requirements (plotly) |
| Layer-contract alternative | import-linter, scoped Ruff `TID251` via nested `ruff.toml` `extend` | Not needed (D2). Document as the escape hatch in `python-env` |

### Adoption grades (rdi `adoption-grade.md`)

| Axis | deptry (unused deps) | import-linter (layer contracts) |
|---|---|---|
| API surface | Small: DEP001–DEP004 codes plus `per_rule_ignores` | Contract DSL (layers, forbidden, independence) that must be authored per repo |
| Type safety | Config is TOML and unchecked beyond schema | Config is unchecked. Module names are strings |
| Verifiability | Real CLI on the real venv, no mocks | Real CLI. Contracts can drift silently |
| Complexity | Adds one tool while we remove one. Duplicates ty `missing-direct-dependency` (DEP001) | Brings back a hand-maintained allow-list, the thing D2 drops |
| Documentation | Good, current | Good, current |
| Deployment impact | One more `mise.toml` pin and hk step in each repo | Same |

- **deptry: reject.** It needs a new tool and a per-repo exclusion for plotly, while xpd already knows plotly is required (`pandas/missing-plotly`). Only xpd can exempt it with zero config.
- **import-linter: defer.** It stays the documented escape hatch if a real layering need appears. Its contracts bring back the per-repo allow-list maintenance that D2 removes.

## 6. Rule specifications

All three rules belong to the `untangle` pack. Each has `rules/untangle/<id>.yml` + `.md`, an `UntangleKind` variant in `src/untangle.rs`, and either a fix or a `fixPlan` (AGENTS.md invariant 8). Every executable plan must clear its diagnostic on re-lint (invariant 9).

### 6.1 `untangle/package-cycle`

**Semantics (sibling model).** For every package `P` (a directory with `__init__.py`) in the surveyed workspace:

1. The nodes are the direct children of `P`: child subpackages (directories) and flat child modules (`P/x.py`). `P/__init__.py` is **not** a node.
2. There is an edge `A → B` when any file under `A` imports any file under `B`. All import scopes count, including `Deferred` and `TypeChecking`, because this is an architectural check. Runtime cycles are `import-cycle`'s job.
3. Run `dependency_cycles` on that graph. Report each strongly connected component that contains **at least one directory node**. Components made only of files belong to `import-cycle`.

**Why not "collapse to the deepest directory":** the simulation produced one giant false component in both skpower (root + 19 subpackages) and promptor (root + `apps`/`lab`/`programs`). Root-level helper modules merged into the same node as the root `__init__`, which imports every child.

**Zones.** Production and Script. Test, Generated and Vendor are skipped.

**Finding.** Anchored at the first import line of one edge in the component, in the lexicographically smallest member. The message lists the member packages and one witness import per edge. **fixPlan:** a typed `replaceNode` plan on the anchored import statement (`target: statement`, `example:` only), so an agent points the import at a new leaf sibling or removes it. There is no direct fix. xpd's rule-admission ratchet (`.github/rule-admission-ratchet.json`, `admitted_refactor_briefs`) rejects new `refactorBrief` plans, so the frozen test expects `replace-node`.

**Known gap.** An import routed through the parent facade, such as `from skpower import Steps` inside `skpower/adequacy/`, resolves to `skpower/__init__.py`, which is not a node, so the edge is dropped. The simulation found 0 such edges in all three packaged repos. Resolving through `reexport.rs`/`symbol_reach` is deferred until a real case appears.

**Simulated baseline:** 0 findings in all four repos for every scope variant. The simulation covered `src/` (skills: `scripts/`). That is the complete scope, because promptor `experiments/`/`converters/` and skpower `papers/` contain no `__init__.py` packages.

### 6.2 `untangle/bypassed-package-facade`

**Semantics.** For an import in file `F` that resolves to module `T`, where `T` is not an `__init__.py`:

1. Find the **boundary package** `B`: the outermost ancestor package of `T` that does not contain `F`. If `F` and `T` share every ancestor package, there is no finding.
2. If `B/__init__.py` has a **non-empty static `__all__`**, the import bypasses the facade unless one of these applies:
   - `T`'s stem is in the `__all__` of `T`'s parent package, so the submodule itself is exported (as in promptor's `from promptor.lab import registry`);
   - any segment of `T` below `B` starts with `_`. Private module paths are left to Ruff `PLC2701` and `untangle/intra-package-private-import`, so the rule never reports the same import twice; `check_rule_conflicts.py` must stay green.
3. **Zones.** `F` must be in the Production zone. Test, Script (`experiments/`, `scripts/`), Config and others are exempt.

**Fix.** An **unsafe** fix rewrites `from T import X` to `from <P> import X`, where `<P>` is the **deepest** package between `B` and `T` whose static `__all__` contains `X`. It is unsafe because routing through a facade can create an eager import cycle. Re-lint for invariant 9 must show both this rule and `import-cycle` clear. When no facade exports `X`, the finding carries a typed `replaceNode` plan on the import statement: export `X` from `B` or stop importing it.

**Simulated baseline:** Production 0 in all repos. Not reported (exempt zones): skpower `tests/` 1,103 (1,058 rewritable to a subpackage facade), promptor `experiments/` 362.

### 6.3 `untangle/unused-dependency`

**Declared set.** `[project].dependencies` plus every `[project.optional-dependencies]` extra in the pyproject nearest the surveyed root. Names are PEP 503-normalised, and the `[extras]` and markers are dropped.

**Import names per distribution.** `<venv>/lib/*/site-packages/<name>-<ver>.dist-info`:
- `top_level.txt` if present;
- else the first path segments in `RECORD`, keeping only Python identifiers. Drop `*.dist-info`, `*.data`, `__pycache__`, `*.libs`, `*.pth` and non-`.py` files at the top level (for example `THIRD_PARTY_NOTICES.html`). Keep `.so`/`.pyd` extension modules by stem.

**Used set.** Top-level import names from **every Production and Script file under the pyproject's project root**, in all scopes. This is project-wide, not limited to the paths passed to `check`, so `xpd check src/skpower/curves` does not flag numpy. Test-only use does not count.

**Report** a declared distribution only when all of these hold:
- the venv exists and its `.dist-info` is found. A missing venv or distribution means **unknown**, and the rule stays silent. This avoids the "everything unused" failure seen in the prototype.
- none of its import names is in the used set.
- it is not exempt. The automatic exemption covers a distribution that an **active xpd package check** recommends for a library installed in the project (`catalog.active_package_checks`), for example plotly for `pandas/missing-plotly`. A dependency whose import name appears as a dotted module string in a surveyed file (`ModuleFacts.quoted_modules`, e.g. a plugin path) also counts as used.

**Finding.** Anchored on the dependency's line in `pyproject.toml`, the same way `package_check` anchors its issues. **fixPlan:** a new `FixPlanKind::RemoveProjectDependency` (`remove-project-dependency`), the mirror of `AddProjectDependency`. It is applied the same way, as a local text edit to the manifest through `manifest_updates` in `src/fix_plan/plan_apply.rs`. It never shells out to uv, so it adds no network access and keeps the `openWorldHint=false` annotation (invariant 11). The plan message tells the user to run `uv lock` afterwards. Re-lint clears because the declaration disappears. The edit removes a declaration, not a file or definition, so it does not need `confirm_delete` under invariant 7 (D6).

**Simulated baseline:** skpower 0, dynd-warehouse 0, promptor 1 (`plotly`, auto-exempt, so 0). skills: not applicable (no `[project]`).

## 7. Configuration

None. The three rules add no `[tool.xpd]` keys, and no consumer repo gains config lines. Silence a rule for a whole project with the existing `--rule`/pack selection, never with a new table.

## 8. Rollout (vertical slices)

Each slice is runnable and verified before the next one starts. Repository rules (each repo's `AGENTS.md`) apply within its slice.

| Slice | Repo | Work | Done when |
|---|---|---|---|
| S1 | xpd | `package-cycle`: kind, rule yml/md, sibling-graph collapse, typed replaceNode plan, fixture tests (sibling cycle, deferred-only cycle, parent `__init__` excluded, files-only component ignored) | `hk check --all --profile ci` green, `xtask verify-fixes` green, the four repos show 0 findings |
| S2 | xpd | `bypassed-package-facade`: boundary logic, exported-submodule and private-path exemptions, unsafe facade rewrite with cycle-safe re-lint, Production-zone gate | Same, plus `check_rule_conflicts.py` green. 0 Production findings in the four repos |
| S3 | xpd | `unused-dependency`: dist-info name map, project-wide used set, package-check and dotted-string exemptions, `RemoveProjectDependency` plan | Same, plus fixture coverage for missing venv, missing dist-info, an extras-only dep and plotly auto-exemption. Rule docs updated and `indexes/vectors.bin` regenerated (invariant 10) |
| S4 | xpd | Release 11.3.0 with `workflow_dispatch` (AGENTS.md invariant 4) | Published on PyPI, docs promoted |
| S5 | dynd-warehouse, promptor | Bump `pipx:xpd` 10.5.0 → 11.3.0 and clear new v11 findings in a separate commit | Each repo's gate green. Also run promptor's DSPy audit, which reads `xpd skill --json`, directly against 11.3.0 |
| S6 | skills, dynd-warehouse, scikit-power, promptor (in that order) | Per repo: remove `pypi:tach` from `mise.toml`, the `tach_check`/`tach_external` hk steps, `[tool.tach*]` / `tach.toml`, and README mentions. Add `pyproject.toml` to the `xpd_check` hk glob in skpower and promptor (dynd-warehouse already has it), so a commit that only adds a dependency still runs `unused-dependency`. **skills** has no xpd step today: add a pinned `pipx:xpd = 11.3.0` to `[tools]` and `xpd check scripts --fail-on warning` to the `ci` task. **scikit-power** also gains the checked-in `t3.json` (Quick lint, Test suite, Full CI) requested through the fleet thread | Each repo's gate green. Seed a violation once, confirm the xpd step fails, then revert it. skpower, promptor and dynd-warehouse use a subpackage cycle. skills uses a top-level `import skill_workbench` in `skill_checks`, an eager file cycle for `import-cycle`, because flat `scripts/` cannot form a package cycle |
| S7 | skills + promptor (together) | `python-env`: replace the `[tool.tach]` section of `guardrails.md` with the xpd rules + ty and drop tach from `policy.md`, the `SKILL.md` description and the oracle table (line 296 becomes "seeded package cycle → `xpd check` exits non-zero"). promptor: update `codebase_grader.py` (`TOOL_PACKAGES`, gate), `python_env_grader.py` (`tach_boundary` probe → xpd package-cycle probe), `programs/python_env_skills.py`, `programs/python_to_codebase.py`, `converters/python_env_skills.py`, `experiments/python_to_codebase.py`, `experiments/python_env_skill_trigger.py` | `mise run sync:skills` done. promptor gate green. Skill change checked with `verify-agent-instructions` |

skpower already runs `uvx xpd@latest`, so it gets the new rules at S4. All three rules show 0 Production findings there, and `tests/` is exempt, so the release does not break its hook.

## 9. Risks and open items

- **Prototype numbers.** Every baseline here comes from a Python `ast` simulation (`~/scratch/tach-retire-spec/`, deleted when this work finishes) that follows xpd's resolver. Each xpd slice re-measures with the real binary on the four repos before release.
- **Lost `exact` edges.** These are accepted (D2). If a real layering need appears later, the documented escape hatch is a scoped Ruff `TID251` via a nested `ruff.toml` (`extend`) or import-linter, not a new xpd allow-list.
- **Fix-induced cycles.** The facade rewrite stays unsafe. The verify-fixes harness must run `import-cycle` as well as the target rule on the rewritten fixture.
- **skills coverage.** `scripts/` is flat Script-zone files, so `package-cycle` can never fire there. skills' only boundary after tach is `untangle/import-cycle` (eager imports only), which runs once S6 adds the xpd step. The tach analysis found 0 silently allowed pairs for skills.
