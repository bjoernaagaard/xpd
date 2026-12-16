# Working in xpd

Use `uvx xpd@latest`, `uvx xpo@latest` and `uvx xpv@latest` for published tools, including companion calls and MCP. To verify unreleased changes, use the checkout binary or staged wheel explicitly. Run `mise run docs` against the checkout.

Production docs follow PyPI publication. If promotion fails, dispatch Documentation at the exact published revision that contains the promotion guard, verify the public pages, then complete tagging. Do not retry publication or dispatch legacy workflows from older tags.

## Release and build invariants

Prior Art: `cargo deny`, `cargo nextest`, `clippy`, `maturin`, `hk` builtins and `jactionlint`. Mark any Bespoke script per ADR 0008 in `dynd/mise`.

1. **No unvendored system-header C crates in default builds.** Linux and musllinux wheels cross-compile with `maturin build --release --zig`, where system headers such as `/usr/include/openssl` are unavailable. Any C dependency (including transitive proc-macro build dependencies) must build from source it ships or stay behind an opt-in feature. A `-sys` crate that links a system library by default needs its vendored feature enabled in both `[target.'cfg(target_os = "linux")'.dependencies]` and `[target.'cfg(target_os = "linux")'.build-dependencies]`.
2. **Keep `CI` and `Documentation` within budget on `vps` (2 runners) and `Release` cache-free on self-hosted runners with hard budget gates.** `CI` and `Documentation` run on `vps` (`vps-1` and `vps-2`, `[self-hosted, Linux, X64]`, dedicated `runner` user); `ci.yml` calls `docs.yml` only after `check` passes, because both compile and run the same xpd commit on the same CPUs. `Release` runs only via `workflow_dispatch` with ephemeral `CARGO_TARGET_DIR` and no build cache (never `Swatinem/rust-cache` or `sccache` in `release.yml`), `lto = "thin"`, and `codegen-units = 16`. `.github/scripts/check_ci_budget.py` enforces both static `hk` invariants and hard workflow runtime caps (`CI <= 240s` self-hosted / `<= 240s` hosted, `Docs <= 270s` self-hosted / `<= 300s` hosted, `Release` clean wheel `<= 840s` / `960s` Linux x86_64).
3. **Never push over a red `CI` run on `main`.** `hk` `pre-commit` (`check_ci_budget.py`, `check_dependency_ceiling.py`, `bespoke-script-header`, `vale`, `comments`, `cargo fmt`, `tombi`, `ruff`, `jactionlint`, `clippy`), `pre-push` (`cargo deny check`, `cargo nextest run`, `check_rule_conflicts.py`, `check_ty_conflicts.py`), and `hk check --all --profile ci` mirror `CI`. Fix any failure locally before pushing.
4. **Ship a release only via `workflow_dispatch` on `main`, tag created last.** Follow [docs/releasing.md](docs/releasing.md), including the manual macOS path when the `mini` runner is offline.

## Agent work on code

5. **Make code right with the audit loop.** For check, fix, audit or cleanup requests follow the xpd MCP server's audit loop (`audit(strict_clean=true)` until `next` is null); report findings and stop for inspection-only requests, and get approval before deletions or new suppressions. Never add `# ast-grep-ignore:` just to pass.

## Rule, fixability, and MCP invariants

6. **Never delete files or definitions under `--fix --unsafe-fixes`.** `untangle/orphaned-module` and `untangle/unreferenced` emit opt-in plans (`DeleteOrphanedModule` / `DeleteUnreferencedDef`) requiring explicit `confirm_delete: true` via `--apply-plan` or MCP `fix_apply_plan`. Keep config, orchestration, and string reference tracking intact in `src/zones.rs` and `src/untangle/python_facts.rs` (`pyproject.toml` `[tool.*]`, `.yaml`/`.yml`/`.toml`/`.json`/`.ini`/`.cfg`/`.sh`/`Makefile`/`Dockerfile`, dotted module names, and `module:attr` specs), enforced by `.github/scripts/check_cli_check_modes.py`.
7. **Maintain zero dead zones and ban destructive or toy `replaceNode` defaults.** Every Python finding must carry either a direct fix or a `fixPlan` (`src/scan.rs::ensure_fallback_plans`), never both. Never write `defaultValue: "pass"` on `replaceNode`, and use `example:` (not `defaultValue:`) on choice-less `replaceNode` rules targeting `call`, `statement`, or `node`. Enforced across all packs (including `optimize`) by `xtask verify-fixes`.
8. **Every executable fix plan candidate must clear its diagnostic on re-lint.** `src/verify_fixes.rs` re-lints each applied plan candidate and fails with `plan-not-cleared` if the target rule still fires. Fix the plan spec, rewriter, or rule guard rather than weakening the gate.
9. **Keep rule `.md` docs accurate and `indexes/vectors.bin` in sync.** Never claim "no automatic fix", "not automatically fixable", or "cannot be fixed automatically" for a rule that has a fix or `fixPlan` (enforced by `xtask verify-fixes`). After editing any `rules/**/*.md` file, run `xpd find --write-vectors indexes/vectors.bin`, rebuild, and verify `xpd find --check indexes/questions.json`.
10. **Keep MCP `fix_apply_plan` annotated as local and non-destructive.** `fix_apply_plan` uses `edits_files_annotations()` (`readOnlyHint=false, destructiveHint=false, idempotentHint=false, openWorldHint=false`) in `src/mcp/tools.rs`, enforced by `.github/scripts/check_protocol_surfaces.py`.
