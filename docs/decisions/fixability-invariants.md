# Fixability, opt-in deletion, and verifier invariants

Status. Accepted.

Every Python finding emitted by `xpd check` carries either a direct autofix or a `fixPlan`, never neither (dead zone) and never both (dual mode). When a rule's direct rewriter declines a complex AST shape, `src/scan.rs::ensure_fallback_plans` attaches a `RefactorBrief` plan so callers always receive an actionable path.

Destructive workspace deletions (`untangle/orphaned-module` and `untangle/unreferenced`) never run under `--fix --unsafe-fixes` or single-click LSP actions. They emit opt-in plans (`DeleteOrphanedModule` and `DeleteUnreferencedDef`) that require `confirm_delete: true` via `--apply-plan` or MCP `fix_apply_plan`. Workspace reachability tracks external references in `pyproject.toml` `[tool.*]` entries, YAML/TOML/JSON/INI/shell/build manifests, dotted module strings, and `module:attr` strings (`src/zones.rs`, `src/untangle/python_facts.rs`).

`replaceNode` plans forbid `defaultValue: "pass"` and forbid `defaultValue` on choice-less `call`, `statement`, or `node` targets. Illustrative replacements for those targets use `example:`, which appears in plan `evidence` without populating `HoleSpec.default` or auto-applicable `candidates`.

`xtask verify-fixes samples --unsafe-fixes --verify-plans` enforces five catalog and runtime checks across all packs including `optimize`:
1. Syntax validity and idempotence of direct fixes.
2. Zero dead-zone or dual-mode findings (`DeadZone`, `DualMode`).
3. Post-plan re-linting proving each applied top candidate clears its diagnostic (`PlanNotCleared`).
4. Catalog rejection of `defaultValue: "pass"` and choice-less `call`/`statement`/`node` defaults on `replaceNode`.
5. Rejection of stale `"no automatic fix"`, `"not automatically fixable"`, or `"cannot be fixed automatically"` text in rule `.md` docs when the rule has a fix or `fixPlan`.

Evidence. See `src/scan.rs`, `src/verify_fixes.rs`, `src/zones.rs`, `src/untangle/python_facts.rs`, `src/fix_plan/plan.rs`, `src/fix_plan/plan_apply.rs`, `.github/scripts/check_cli_check_modes.py`, and `.github/scripts/check_protocol_surfaces.py`.
