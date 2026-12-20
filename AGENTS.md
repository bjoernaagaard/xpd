# Working in xpd

Use `uvx xpd@latest`, `uvx xpo@latest` and `uvx xpv@latest` for published tools, including companion calls and MCP. To verify unreleased changes, use the checkout binary or staged wheel explicitly. Build the docs against the checkout with `npm ci --prefix website && npm run build --prefix website`.

Production docs follow PyPI publication. `.github/workflows/docs.yml` deploys docs on `push` to `main` and `workflow_dispatch` only when `Cargo.toml` and the commit match the published PyPI `xpd@latest` build, using repository secrets `CLOUDFLARE_API_TOKEN` and `CLOUDFLARE_ACCOUNT_ID`. If promotion fails or `main` has moved past the published revision, rebuild and deploy the docs locally at the exact published revision per [docs/releasing.md](docs/releasing.md), verify the public pages, then complete tagging. Do not retry publication.

## Release and build invariants

Prior Art: `cargo deny`, `cargo nextest`, `clippy`, `maturin`, `actionlint`, `zizmor`, `aqua` and `cf`. Mark any Bespoke script with a `Gap:` header line, then `Upstream: <url>`.

Rust lints follow the Astral uv/ruff baseline in Cargo.toml `[lints]`; toolchain is pinned by rust-toolchain.toml (stock rustup).

1. **No unvendored system-header C crates in default builds.** Linux and musllinux wheels cross-compile with `maturin build --release --zig`, where system headers such as `/usr/include/openssl` are unavailable. Any C dependency (including transitive proc-macro build dependencies) must build from source it ships or stay behind an opt-in feature. A `-sys` crate that links a system library by default needs its vendored feature enabled in both `[target.'cfg(target_os = "linux")'.dependencies]` and `[target.'cfg(target_os = "linux")'.build-dependencies]`.
2. **Use hosted runners only.** `github.com/bjoernaagaard/xpd` runs CI in `.github/workflows/ci.yml` and docs builds and deploys in `.github/workflows/docs.yml` on GitHub-hosted `ubuntu-latest` runners only. Never register self-hosted runners. Use the Cargo and sccache caches for releases with `lto = "thin"` and `codegen-units = 16`. Clear native linker flags only for Zig builds.
3. **Ship through the release runbook and tag last.** Follow [docs/releasing.md](docs/releasing.md) for Linux wheels, sdist and PyPI publication on `vps`, the macOS arm64 wheel on `mini`, docs promotion through `.github/workflows/docs.yml` or the local `cf deploy` fallback, and the slow pre-release checks for monolith stress, preprocessing drift and pin freshness.

## Agent work on code

4. **Make code right with the audit loop.** For check, fix, audit or cleanup requests follow the xpd MCP server's audit loop (`audit(strict_clean=true)` until `next` is null); report findings and stop for inspection-only requests, and get approval before deletions or new suppressions. Never add `# ast-grep-ignore:` just to pass.

## Rule, fixability, and MCP invariants

5. **Never delete files or definitions under `--fix --unsafe-fixes`.** `untangle/orphaned-module` and `untangle/unreferenced` emit opt-in plans (`DeleteOrphanedModule` / `DeleteUnreferencedDef`) requiring explicit `confirm_delete: true` via `--apply-plan` or MCP `fix_apply_plan`. Keep config, orchestration, and string reference tracking intact in `src/zones.rs` and `src/untangle/python_facts.rs` (`pyproject.toml` `[tool.*]`, `.yaml`/`.yml`/`.toml`/`.json`/`.ini`/`.cfg`/`.sh`/`Makefile`/`Dockerfile`, dotted module names, and `module:attr` specs), enforced by `tests/check_modes.rs`.
6. **Maintain zero dead zones and ban destructive or toy `replaceNode` defaults.** Every Python finding must carry either a direct fix or a `fixPlan` (`src/scan.rs::ensure_fallback_plans`), never both. Never write `defaultValue: "pass"` on `replaceNode`, and use `example:` (not `defaultValue:`) on choice-less `replaceNode` rules targeting `call`, `statement`, or `node`. Enforced across all packs (including `optimize`) by `xtask verify-fixes`.
7. **Every executable fix plan candidate must clear its diagnostic on re-lint.** `src/verify_fixes.rs` re-lints each applied plan candidate and fails with `plan-not-cleared` if the target rule still fires. Fix the plan spec, rewriter, or rule guard rather than weakening the gate.
8. **Keep rule `.md` docs accurate and `indexes/vectors.bin` in sync.** Never claim "no automatic fix", "not automatically fixable", or "cannot be fixed automatically" for a rule that has a fix or `fixPlan` (enforced by `xtask verify-fixes`). After editing any `rules/**/*.md` file, run `xpd find --write-vectors indexes/vectors.bin`, rebuild, and verify `xpd find --check indexes/questions.json`.
9. **Keep MCP `fix_apply_plan` annotated as local and non-destructive.** `fix_apply_plan` uses `edits_files_annotations()` (`readOnlyHint=false, destructiveHint=false, idempotentHint=false, openWorldHint=false`) in `src/mcp/tools.rs`, enforced by `tests/protocol_surfaces.rs`.
