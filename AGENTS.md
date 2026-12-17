# Working in xpd

Use `uvx xpd@latest`, `uvx xpo@latest` and `uvx xpv@latest` for published tools, including companion calls and MCP. To verify unreleased changes, use the checkout binary or staged wheel explicitly. Build the docs against the checkout with `npm ci --prefix website && npm run build --prefix website`.

Production docs follow PyPI publication. If promotion fails, rebuild and deploy the docs at the exact published revision, verify the public pages, then complete tagging. Do not retry publication.

## Release and build invariants

Prior Art: `cargo deny`, `cargo nextest`, `clippy`, `maturin`, `hk` builtins and `jactionlint`. Mark any Bespoke script per ADR 0008 in `dynd/fleet`.

Rust lints follow the Astral uv/ruff baseline in Cargo.toml `[lints]`; toolchain is pinned by rust-toolchain.toml (stock rustup).

1. **No unvendored system-header C crates in default builds.** Linux and musllinux wheels cross-compile with `maturin build --release --zig`, where system headers such as `/usr/include/openssl` are unavailable. Any C dependency (including transitive proc-macro build dependencies) must build from source it ships or stay behind an opt-in feature. A `-sys` crate that links a system library by default needs its vendored feature enabled in both `[target.'cfg(target_os = "linux")'.dependencies]` and `[target.'cfg(target_os = "linux")'.build-dependencies]`.
2. **No forge CI and no runners: the `pre-push` hook is the gate.** There are no workflows and no self-hosted runners; `ci-contract.pkl` (hk step `ci_contract`) fails any workflow job whose `runs-on` includes `self-hosted`. Do not register, request or ask the user about runners, and do not wait on forge CI. Release builds use an ephemeral `CARGO_TARGET_DIR` and no build cache (never `Swatinem/rust-cache` or `sccache`), `lto = "thin"`, and `codegen-units = 16`.
3. **Push only after a green `pre-push` hook.** `hk.pkl` enables the `ci` profile by default, so `pre-push` and `hk check --all` run the full gate (`hk check --all --profile ci`), including `cargo deny check`, `npm audit` and the docs build; `--profile '!ci'` is the fast check. `pre-commit` runs only the fast checks (`check_dependency_ceiling.py`, `bespoke-script-header`, `vale`, `comments`, `cargo fmt`, `tombi`, `ruff`, `jactionlint`, `clippy`, `ci_contract`). Never bypass it with `HK=0` or `--no-verify`. Fix any failure locally before pushing.
4. **Ship a release only through the local runbook, tag created last.** Follow [docs/releasing.md](docs/releasing.md): Linux wheels, sdist, PyPI and docs promotion on `vps`, the macOS arm64 wheel on `mini`, and the slow pre-release checks (monolith stress, preprocessing drift, pin freshness).

## Agent work on code

5. **Make code right with the audit loop.** For check, fix, audit or cleanup requests follow the xpd MCP server's audit loop (`audit(strict_clean=true)` until `next` is null); report findings and stop for inspection-only requests, and get approval before deletions or new suppressions. Never add `# ast-grep-ignore:` just to pass.

## Rule, fixability, and MCP invariants

6. **Never delete files or definitions under `--fix --unsafe-fixes`.** `untangle/orphaned-module` and `untangle/unreferenced` emit opt-in plans (`DeleteOrphanedModule` / `DeleteUnreferencedDef`) requiring explicit `confirm_delete: true` via `--apply-plan` or MCP `fix_apply_plan`. Keep config, orchestration, and string reference tracking intact in `src/zones.rs` and `src/untangle/python_facts.rs` (`pyproject.toml` `[tool.*]`, `.yaml`/`.yml`/`.toml`/`.json`/`.ini`/`.cfg`/`.sh`/`Makefile`/`Dockerfile`, dotted module names, and `module:attr` specs), enforced by `.github/scripts/check_cli_check_modes.py`.
7. **Maintain zero dead zones and ban destructive or toy `replaceNode` defaults.** Every Python finding must carry either a direct fix or a `fixPlan` (`src/scan.rs::ensure_fallback_plans`), never both. Never write `defaultValue: "pass"` on `replaceNode`, and use `example:` (not `defaultValue:`) on choice-less `replaceNode` rules targeting `call`, `statement`, or `node`. Enforced across all packs (including `optimize`) by `xtask verify-fixes`.
8. **Every executable fix plan candidate must clear its diagnostic on re-lint.** `src/verify_fixes.rs` re-lints each applied plan candidate and fails with `plan-not-cleared` if the target rule still fires. Fix the plan spec, rewriter, or rule guard rather than weakening the gate.
9. **Keep rule `.md` docs accurate and `indexes/vectors.bin` in sync.** Never claim "no automatic fix", "not automatically fixable", or "cannot be fixed automatically" for a rule that has a fix or `fixPlan` (enforced by `xtask verify-fixes`). After editing any `rules/**/*.md` file, run `xpd find --write-vectors indexes/vectors.bin`, rebuild, and verify `xpd find --check indexes/questions.json`.
10. **Keep MCP `fix_apply_plan` annotated as local and non-destructive.** `fix_apply_plan` uses `edits_files_annotations()` (`readOnlyHint=false, destructiveHint=false, idempotentHint=false, openWorldHint=false`) in `src/mcp/tools.rs`, enforced by `.github/scripts/check_protocol_surfaces.py`.
