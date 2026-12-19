# Working in xpd

Use `uvx xpd@latest`, `uvx xpo@latest` and `uvx xpv@latest` for published tools, including companion calls and MCP. To verify unreleased changes, use the checkout binary or staged wheel explicitly. Build the docs against the checkout with `npm ci --prefix website && npm run build --prefix website`.

Production docs follow PyPI publication. If promotion fails, rebuild and deploy the docs at the exact published revision, verify the public pages, then complete tagging. Do not retry publication.

## Release and build invariants

Prior Art: `cargo deny`, `cargo nextest`, `clippy`, `maturin`, prek hooks, `actionlint`, `zizmor`, release-plz, Renovate and CodSpeed. Mark any Bespoke script per ADR 0008 in `dynd/fleet`.

Rust lints follow the Astral uv/ruff baseline in Cargo.toml `[lints]`; toolchain is pinned by rust-toolchain.toml (stock rustup).

1. **No unvendored system-header C crates in default builds.** Linux and musllinux wheels cross-compile with `maturin build --release --zig`, where system headers such as `/usr/include/openssl` are unavailable. Any C dependency (including transitive proc-macro build dependencies) must build from source it ships or stay behind an opt-in feature. A `-sys` crate that links a system library by default needs its vendored feature enabled in both `[target.'cfg(target_os = "linux")'.dependencies]` and `[target.'cfg(target_os = "linux")'.build-dependencies]`.
2. **GitHub is the forge; CI is the gate.** `github.com/bjoernaagaard/xpd` holds PRs, issues and Actions. `.github/workflows/ci.yml` runs prek, clippy, rustdoc, nextest, doctests, the self-checks, `cargo deny` and the docs build, and its `required` job guards `main`. Merge only on green CI, and fix failures rather than rerunning them.
3. **prek runs the fast checks before each commit.** Run `uvx prek install` once per checkout. `.pre-commit-config.yaml` holds ruff, tombi, vale, zizmor, actionlint, rustfmt, the comment policy and the bespoke-script header. Run `uvx prek run --all-files` before pushing. Never bypass it with `--no-verify`.
4. **Release by merging the release-plz PR.** `release-plz.yml` keeps a version-bump PR open. Merging it builds the six distributions (`release.yml`), smoke-tests them, publishes to PyPI through Trusted Publishing, verifies the live package, deploys the docs, and tags last. Never publish by hand. `nightly.yml` runs monolith stress, preprocessing drift and the newest-library docs build, and Renovate tracks pin freshness. See [docs/releasing.md](docs/releasing.md).

## Agent work on code

5. **Make code right with the audit loop.** For check, fix, audit or cleanup requests follow the xpd MCP server's audit loop (`audit(strict_clean=true)` until `next` is null); report findings and stop for inspection-only requests, and get approval before deletions or new suppressions. Never add `# ast-grep-ignore:` just to pass.

## Rule, fixability, and MCP invariants

6. **Never delete files or definitions under `--fix --unsafe-fixes`.** `untangle/orphaned-module` and `untangle/unreferenced` emit opt-in plans (`DeleteOrphanedModule` / `DeleteUnreferencedDef`) requiring explicit `confirm_delete: true` via `--apply-plan` or MCP `fix_apply_plan`. Keep config, orchestration, and string reference tracking intact in `src/zones.rs` and `src/untangle/python_facts.rs` (`pyproject.toml` `[tool.*]`, `.yaml`/`.yml`/`.toml`/`.json`/`.ini`/`.cfg`/`.sh`/`Makefile`/`Dockerfile`, dotted module names, and `module:attr` specs), enforced by `tests/check_modes.rs`.
7. **Maintain zero dead zones and ban destructive or toy `replaceNode` defaults.** Every Python finding must carry either a direct fix or a `fixPlan` (`src/scan.rs::ensure_fallback_plans`), never both. Never write `defaultValue: "pass"` on `replaceNode`, and use `example:` (not `defaultValue:`) on choice-less `replaceNode` rules targeting `call`, `statement`, or `node`. Enforced across all packs (including `optimize`) by `xtask verify-fixes`.
8. **Every executable fix plan candidate must clear its diagnostic on re-lint.** `src/verify_fixes.rs` re-lints each applied plan candidate and fails with `plan-not-cleared` if the target rule still fires. Fix the plan spec, rewriter, or rule guard rather than weakening the gate.
9. **Keep rule `.md` docs accurate and `indexes/vectors.bin` in sync.** Never claim "no automatic fix", "not automatically fixable", or "cannot be fixed automatically" for a rule that has a fix or `fixPlan` (enforced by `xtask verify-fixes`). After editing any `rules/**/*.md` file, run `xpd find --write-vectors indexes/vectors.bin`, rebuild, and verify `xpd find --check indexes/questions.json`.
10. **Keep MCP `fix_apply_plan` annotated as local and non-destructive.** `fix_apply_plan` uses `edits_files_annotations()` (`readOnlyHint=false, destructiveHint=false, idempotentHint=false, openWorldHint=false`) in `src/mcp/tools.rs`, enforced by `tests/protocol_surfaces.rs`.
