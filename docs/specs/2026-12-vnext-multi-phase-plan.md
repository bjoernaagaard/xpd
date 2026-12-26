# `xpd` vNext Multi-Phase / Multi-PR Execution Plan

Playbook: `poteto-mode` -> `playbooks/multi-phase-plan.md` (with `principle-sequence-verifiable-units`).  
Umbrella tracker: [#38](https://github.com/bjoernaagaard/xpd/issues/38).  
Target audience: **cold-start agents with zero prior conversation context**, plus the operator auditing each PR from its checked evidence.

---

## 1. What Changes

Transform `xpd` from a monolithic 89.5k-LOC `ast-grep`/tree-sitter/YAML-interpreted crate into an 18-crate Salsa-incremental Python linter, flow-sensitive domain fact engine, AOT-compiled rule engine, and unified fix/plan transaction pipeline built on Astral's exact-pinned pure-Rust `ruff_*` / `ty_*` (`=0.0.25`) crates. Every external contract (CLI flags/JSON, `audit` schema, 11 MCP tools / 4 prompts / 2026-07-28, LSP, `xpd find --check indexes/questions.json`, `../xpo` contract, and 5 release wheels `<= 152 MB`) stays green at every PR boundary.

---

## 2. Cold-Start Agent Briefing (Read First — Zero Prior Context Assumed)

Every future agent picking up one PR below MUST respect these verified repository realities:

1. **Non-negotiable repo gates (all enforced in `.github/workflows/ci.yml`):**
   - **Zero ordinary comments:** `uv run --quiet tools/comments.py lint` rejects every ordinary `//` and `#` comment across `.rs`, `.toml`, `.yml`, `.py`. Use ONLY `///` / `//!` Rust doc comments and `// SAFETY:` on unsafe blocks.
   - **TOML lint:** `uvx tombi==1.12.1 lint --offline`.
   - **Dependency ceiling:** `python3 .github/scripts/check_dependency_ceiling.py` enforces a tight `MAX_PACKAGES` cap on `Cargo.lock`. Update `MAX_PACKAGES` to the exact count whenever deps are added, and lower it whenever legacy deps are removed.
   - **CMake for `llama-cpp-2`:** Always run Cargo via `uv run --no-project --with cmake cargo ...` on hosts without system `cmake`.
   - **Strict Rust lints:** `cargo fmt --all -- --check`, `cargo clippy --locked --workspace --all-targets --all-features -- -D warnings`, `RUSTDOCFLAGS="-D warnings" cargo doc --locked --workspace --no-deps`, `cargo deny check --all-features`.
   - **Owner-confirmed deletions (`AGENTS.md`):** Never delete legacy `src/` modules until zero callers remain AND the PR explicitly lists the deletions for owner confirmation.
2. **Locked architectural decisions (do NOT re-litigate):**
   - **Build `xpd_rulec` (AOT + JIT)** — Phase 0e measured `668k lines/s` `-j 1`, `1.1 ms` program decode vs `241 ms` YAML compile, `100%` Match Oracle parity (`1,605/1,605` on `samples/`, `1,197/1,197` on 252 pandas/sklearn files), and `84.8 ms` cold 8-thread with pandas overlay.
   - **Drop `notify`** — keeps `cargo deny` green with zero extra license exceptions; MCP detects external edits via stat/mtime checks on tool entry.
   - **Approved license exceptions in `deny.toml`:** `colored` (`MPL-2.0`) and `ruff_unicode_names2` (`Unicode-DFS-2016`). `libcst`, `RUSTSEC-2024-0436`, `PSF-2.0` (`libcst`), and `annotate-snippets@0.11.5` are permanently banned/removed.
   - **Keep `xpd` as the root Cargo package** (`[workspace] members = [".", "crates/*"]`) so `maturin sdist`, `.cargo/`, `rules/`, `indexes/`, `licenses/`, and `.github/workflows/ci.yml` (`hashFiles('src/embed.rs')`) stay intact.
   - **Quarantine enforced by `cargo deny` `[bans.deny]` `wrappers`:** `ty_*` only in `xpd_db` / `xpd_python`; `oxc_*` only in `xpd_lang_js`; `ast-grep-*` only in `xpd_lang_treesitter` (and root `xpd` until Phase 6).
3. **Verified Astral `=0.0.25` & Salsa `0.29.0` operational facts:**
   - Concrete `ProjectDatabase` lives in `xpd_python` (Rust orphan rule blocks implementing `ty`'s `Db` traits in `xpd_db`); `xpd_python::Db: ty_python_semantic::Db`.
   - `ty_python_semantic` subtyping/member lookup is crate-private; `HasType::inferred_type -> Type::definition -> file_to_module` IS public. Never leak `ty::Type` outside `xpd_python`.
   - `ty_project` and `ty_server` are NOT published on crates.io; `xpd` owns its compact `ProjectDatabase` and `lsp-server` worker loop.
   - `parsed_module` and `semantic_index` are `no_eq`: editing a file recomputes that file's facts (~10–20 ms), while `exported_fact` and `module_facts` stop propagation across files.
   - `ruff_db` SIEVE eviction does **not** evict ASTs within a single revision: large-repo cold runs (`>= 1M` LOC) must measure RSS and chunk-batch if needed.
   - Salsa writes (`&mut ProjectDatabase`) block until all cloned snapshots drop: NEVER hold a snapshot across `equiv` subprocesses, `llama-cpp-2` calls, or long non-query loops.
   - `ruff_python_codegen::Generator` drops comments: use it ONLY for newly synthesized nodes; copy preserved expressions verbatim by byte range.
   - `ruff_db::diagnostic::DiagnosticId` requires static lint IDs: keep `xpd`'s own `Diagnostic` + `annotate-snippets 0.12`.
4. **Trunk performance baseline (`12.4.0` HEAD `1baff2ad`, release, `XPD_NO_CACHE=1`, measured on 32-thread host):**
   - `check samples -j 1`: `5.5–7.6 s` CPU (`pack_compile` 27.3%, `rule_match` 23.2%, `libcst` 21.1%, `workspace_and_untangle` 16.7%, `semantic_proofs` 9.5%).
   - `check samples -j 8`: `0.86–1.58 s` wall, `715–790 MB` peak RSS, `3,792` findings (`676` fixable).
   - Always measure **paired release binaries on the same host** (`base` vs `new`) with `XPD_NO_CACHE=1`, reporting wall ms, CPU s (`-j 1` and `-j 8`), peak RSS (`/usr/bin/time -v`), and exact finding count.

---

## 3. PR Landing Order & Dependency Graph

```text
PR-01 (#27, Phase 1: Workspace + libcst->ruff + quarantine + Session)   [MERGED #39]
  ├──► PR-02 (#37, CI: weekly Astral canary + release perf budget + macOS wheel)  [MERGED #40]
  └──► PR-03 (#28, Phase 2: SyntaxView + xpd_rule_compiler + xpd_lint + 3 oracles) [MERGED #41]
         └──► PR-04 (#29, Phase 3: xpd_models + xpd_facts + mutations/effects) [PR-04a: #42, PR-04b: #43]
                ├──► PR-05 (#30, Phase 4a: xpd_fix core + overlay Verifier + Transaction + templates/plans)
                │      └──► PR-06 (#30, Phase 4b: family-by-family structuralFix port)
                │             └──► PR-07 (#31, Phase 5: xpd_graph + untangle + workspaceFix + notebooks + cache gate)
                │                    ├──► PR-09 (#33, Phase 7a: xpd_lang_js on oxc)           [independent optional]
                │                    └──► PR-08 (#32, Phase 6: cancellable LSP + warm MCP + legacy deletion)
                │                           ├──► PR-10 (#34, Phase 7b: pure-Rust embed eval) [independent optional]
                │                           └──► PR-12 (#36, Phase 7d: xpd index on ty)      [independent optional]
                └──► PR-11 (#35, Phase 7c: semantic anchors via xtask upgrade-anchors)       [independent optional after PR-04]
```

### Cost-Effective Execution & Model Sizing Guide

- **Start fresh per PR:** One new thread / fresh agent per PR using its GitHub issue (`#27`–`#37`) + this plan section. No session needs history from earlier PRs.
- **Parallelizable seams after prerequisites land:**
  - `PR-02` (`#37`, CI/bench) runs in parallel with `PR-03` (`#28`) — zero overlapping files (`.github/workflows/`, `.github/scripts/` vs `crates/xpd_rule_compiler/`, `crates/xpd_lint/`).
  - `PR-09` (`#33`, `xpd_lang_js`) runs in parallel with `PR-08` (`#32`, surfaces) once `PR-07` lands `LanguageBackend`.
  - `PR-10` (`#34`), `PR-11` (`#35`), and `PR-12` (`#36`) are completely independent optional PRs.
- **Model tiering:**
  - **High-reasoning implementation** (`claude-opus-5-6` `high`): `PR-01`, `PR-03`, `PR-04`, `PR-05`, `PR-07`, `PR-08` (core compiler, Salsa queries, fix verifier, concurrent LSP/MCP).
  - **Medium-reasoning / mechanical** (`claude-sonnet-5-6` `medium` or `gemini-4-neon` `medium`): `PR-02` (CI/scripts), `PR-06` (family-by-family fixer ports following the PR-05 template), `PR-09`, `PR-10`, `PR-11`, `PR-12`.
  - **Independent cross-model review** (every PR before merge): one reviewer from a different vendor family (`antigravity/gemini-4-carbon` or `cursor/grok-4.7` when Claude authored; `claudeAgent/claude-opus-5-6` when Gemini authored).

---

## 4. Per-PR Execution Checklists

### `PR-01` — Phase 1: Workspace Foundation, `libcst` Removal, Quarantine & `Session` ([#27](https://github.com/bjoernaagaard/xpd/issues/27)) *(merged in #39 at `74deb5f3`)*

- [x] **Depends on:** `main` (`1baff2ad`).
- [x] **Files it may edit:** `Cargo.toml`, `Cargo.lock`, `deny.toml`, `pyproject.toml`, `.github/scripts/check_dependency_ceiling.py`, `examples/xtask.rs`, `rules/sklearn/pinball-linprog.yml`, `rules/numpy/unpackbits-popcount.yml`, `crates/{xpd_wire,xpd_rule_ir,xpd_db,xpd_python}/**`, `src/{lib,syntax,service,cli,lsp,workflow_id,fix_safety,severity,rule_id}.rs`, `src/mcp/tools.rs`, `src/fix_plan/plan_apply.rs`, `src/codemod/{files,python_workspace,untangle_fixes}.rs`, `src/scan/mod.rs`.
- [x] **The one change it builds:** Fix the 2 broken YAML patterns, establish the layered Cargo workspace (`xpd_wire`, `xpd_rule_ir`, `xpd_db`, `xpd_python`) with `deny.toml` quarantine + `xtask check-layers`, replace all 5 `libcst` call sites with `xpd_python`, and add `src/service.rs` (`Session`).
- [x] **The result you see:** Zero `libcst` in `Cargo.lock`, zero `RUSTSEC-2024-0436` / `PSF-2.0` (`libcst`), live `xpd_python` parsing & `ProjectDatabase` unit tests, enforced layer DAG.
- [x] **Unit verification:** `cargo fmt --all -- --check`, `uvx tombi==1.12.1 lint --offline`, `tools/comments.py lint`, `check_dependency_ceiling.py`, `cargo deny check --all-features`, `cargo clippy --locked --workspace --all-targets --all-features -- -D warnings`, `RUSTDOCFLAGS="-D warnings" cargo doc --locked --workspace --no-deps`, `cargo test --locked --workspace`, `xtask check-layers`, `xtask check-rule-admission`.
- [x] **Live surface verification:** `xtask verify-fixes samples --unsafe-fixes --verify-plans` exits 0; `xpd find --check indexes/questions.json` exits 0; `XPD_NO_CACHE=1 xpd check samples --format json` matches `12.4.0` baseline (except documented fixes from the 2 repaired rules); `tests/protocol_surfaces.rs` and `tests/check_modes.rs` pass.
- [x] **Perf verification:** Paired release `XPD_NO_CACHE=1 xpd check samples -j 1` vs `12.4.0` baseline; fail if wall/CPU regresses (expected `-15%` to `-21%` CPU win from `libcst` removal).
- [x] **Review gate:** Cross-model review before merge. No legacy `src/` module deletion yet.

---

### `PR-02` — CI Hardening, Astral Canary, Release Perf Budget & macOS Wheel ([#37](https://github.com/bjoernaagaard/xpd/issues/37)) *(merged in #40 at `99c5b41b`)*

- [x] **Depends on:** `PR-01`. Independent of `PR-03`.
- [x] **Files it may edit:** `.github/workflows/astral-canary.yml` (new), `.github/scripts/check_perf_budget.py`, `docs/releasing.md`.
- [x] **The one change it builds:** Add non-gating weekly Astral `0.0.x` canary workflow, switch `check_perf_budget.py` from debug to paired release builds (`-j 1`, `-j 8`, RSS, finding count), and add macOS arm64 + wheel-from-sdist smoke verification notes.
- [x] **The result you see:** Automated weekly warning on upstream `0.0.x` churn and trustworthy paired release benchmarks.
- [x] **Unit verification:** `actionlint`, `zizmor`, `ruff check`, `tools/comments.py lint`, bespoke `Gap:`/`Upstream:` script header check.
- [x] **Live surface verification:** Run `python3 .github/scripts/check_perf_budget.py` against a paired release build; verify macOS arm64 wheel build on `mini` (via T3 linked environment) and wheel-from-sdist on `vps`.
- [x] **Perf verification:** Confirm paired release comparison completes with `< 5%` run-to-run variance and prints wall ms, CPU s, peak RSS, and finding count.
- [x] **Review gate:** Cross-model review before merge.

---

### `PR-03` — Phase 2: `SyntaxView`, `xpd_rule_compiler`, `xpd_lint` & 3 Differential Oracles ([#28](https://github.com/bjoernaagaard/xpd/issues/28)) *(merged in #41 at `2fb9c077`)*

- [x] **Depends on:** `PR-01`.
- [x] **Files it may edit:** `Cargo.toml`, `Cargo.lock`, `deny.toml`, `.github/scripts/check_dependency_ceiling.py`, `examples/xtask.rs` (layer table), `crates/xpd_python/**` (`SyntaxView`), `crates/xpd_rule_ir/**`, `crates/xpd_rule_compiler/**` (new), `crates/xpd_lint/**` (new), `crates/xpd_rules/**` (new), `crates/xpd_testkit/**` (new dev crate), `src/scan/**` (temporary range bridge).
- [x] **The one change it builds:** Implement `SyntaxView` (with graceful error-node handling on broken syntax), AOT + JIT `xpd_rule_compiler` for existing YAML syntax unchanged, `xpd_lint` single-pass executor with `(SynKind, anchor_atom)` dispatch + `FixedBitSet` pack gating, `ast-grep` fallback for unsupported user Python rules, and the 3 dev-only oracles (Tree, Match, Report) + shrinking `Unsupported` ratchet.
- [x] **The result you see:** All `2,571` bundled Python docs compile at build time (`Unsupported = 0`) and match `ast-grep-core` across `samples/` and held-out OSS repos.
- [x] **Unit verification:** Full CI lint/deny/clippy/doc/layer suite + `xpd_testkit` Tree Oracle (`>= 99.5%` files equal, `100%` on `samples/`, zero panics on broken syntax like `x = = 1`) + Match Oracle (`0` unexplained diffs across all `2,571` docs on `samples/` and held-out pandas/sklearn files) + `candidates_tried / nodes_visited < 2.0` assertion.
- [x] **Live surface verification:** `xpd check samples --format json` Report Oracle is byte-identical to `PR-01`; `xpd catalog` reports engine (`compiled` vs `ast-grep`) for user rules; `tests/check_modes.rs` and `tests/protocol_surfaces.rs` pass.
- [x] **Perf verification:** Detection-only `check samples -j 1 <= 450 ms` (`>= 45k lines/s`, fail if `> 450 ms`), peak RSS `<= 150 MB` (fail if `> 150 MB`), 5-import empty file `-j 1 <= 12 ms` (trunk baseline `460–534 ms`), program decode `<= 5 ms`.
- [x] **Review gate:** Cross-model review before merge. No legacy deletions yet.

---

### `PR-04` — Phase 3: Salsa Domain Fact Engine (`xpd_facts`), Dual-Output `xpd_models` & Mutations/Effects ([#29](https://github.com/bjoernaagaard/xpd/issues/29))

- [x] **`PR-04a` (#42):** `models/*.toml`, `xpd_models`, `xpd_facts`, and the metadata predicates `holds`, `frame`, `array`, `frameScript` and `unlessKeysProven` on `xpd_facts`. The report of `samples/` is byte-identical, and the `Registry` probes have `0` false positives: a project class is recognised by its constructor or type hint, also from another module or a base class, for calls, `.loc` and wrappers such as `len()`. A method that returns something whose class cannot be read still gives `Unknown`, and an `Unknown` receiver keeps its findings. `frames`, `arrays` and `key_guarantees` have no callers left and wait for owner-confirmed deletion.
- [x] **`PR-04b` (#43, Closes #29):** the Python `rustAnalyzer` rules of `optimize`, `harden`, `bloat`, `lookalikes`, `math_opt`, `mock_echo`, `steps` and `import-side-effect` live in `xpd_rules` and read one `SyntaxView` per file. `xpd_facts::calls` replaces `python_effects`, also for the `optimize` fixes, and `math_opt` asks `FileFacts` for assignments and full names. The reports and the applied fixes of `samples/` are byte-identical. JavaScript, TypeScript, Go and Rust keep their analyzers in `src/`.
- [x] **Retired and deleted (owner-confirmed):** `src/frames.rs`, `src/arrays.rs`, `src/key_guarantees.rs`, `src/lookalikes.rs`, `src/math_opt_static.rs`, `src/mock_echo.rs`, `src/python_effects.rs`, `src/steps.rs`, `src/optimize/optimize_python.rs`, and `src/harden/harden_python.rs`, along with the dead proof and detector helpers in `src/names.rs`, `src/bloat.rs`, `src/python_outline.rs`, `src/harden.rs`, and `src/output.rs`.
- [ ] **Left for later phases:** the fixers still call the remaining live helpers in `src/names.rs` and `src/python_ast.rs`, `local_index` and `index` still call `src/return_identity.rs` (and callable extraction in `src/python_outline.rs`), and the fix of `repeated-block` stays in `src/bloat.rs`. `PR-06` and `PR-07` move them.
- [x] **Depends on:** `PR-03`.
- [x] **Files it may edit:** `Cargo.toml`, `Cargo.lock`, `models/*.toml` (new), `crates/xpd_models/**` (new), `crates/xpd_facts/**` (new), `crates/xpd_python/**` (`Semantics` extensions), `crates/xpd_lint/**`, `crates/xpd_rules/**` (port `optimize`, `harden`, `bloat`, `lookalikes`, `math_opt_static`, `mock_echo`, `steps`), `examples/xtask.rs` (model codegen + layers).
- [x] **The one change it builds:** Author `models/*.toml` generating both `.pyi` overlays for `ty` and static transfer tables for `xpd_facts`; implement `DomainFact`, `Truth`, `definition_fact`, `function_effects`, `mutations` (for `inplace=True` / subscript aliasing), `exported_fact`, and on-demand `ty_python_semantic` evidence; port file-level `rustAnalyzer` Python rules onto `xpd_facts`.
- [ ] **The result you see:** One Salsa fact engine replaces `names`, `frames`, `arrays`, `python_effects`, `key_guarantees`, and `return_identity` with zero hardcoded depth/node cutoffs and deterministic no-`.venv` behavior.
- [x] **Unit verification:** Full CI suite + Salsa cycle convergence tests (loops, branches, cross-file early cutoff) + `Registry` probe returns `0` false positives + `check_rule_conflicts.py` + `check_ty_conflicts.py`.
- [x] **Live surface verification:** Report Oracle parity on `samples/`; classified diff on wider OSS corpus with zero bugs remaining; `xtask verify-fixes samples --unsafe-fixes --verify-plans` passes.
- [ ] **Perf verification:** Full-size pandas `.pyi` overlay + `xpd_facts` on `check samples -j 8`: fail if total exceeds `150 ms` (or if type-evidence queries fire on `> 5%` of non-matching nodes); single small file `<= 15 ms`.
- [x] **Review gate:** Cross-model review + owner-confirmed deletion completed for `frames.rs`, `arrays.rs`, `python_effects.rs`, `key_guarantees.rs`, `lookalikes.rs`, `math_opt_static.rs`, `mock_echo.rs`, `steps.rs`, `optimize/optimize_python.rs`, `harden/harden_python.rs`, and the dead proof helpers in `names.rs` (remaining live helpers in `names.rs` and `return_identity.rs` stay until `PR-06`/`PR-07`).

---

### `PR-05` — Phase 4a: Unified `xpd_fix` Core, Typed-Hole `FixPlan`, Overlay `Verifier` & `Transaction` ([#30](https://github.com/bjoernaagaard/xpd/issues/30))

- [ ] **Depends on:** `PR-04`.
- [ ] **Files it may edit:** `Cargo.toml`, `Cargo.lock`, `crates/xpd_fix/**` (new), `crates/xpd_python/**` (`plan_import`, `fresh_name`, `references_to`, `Stylist`/`Generator`), `crates/xpd_lint/**` (compiled `FixTemplate` + `transform`/`rewriters`), `examples/xtask.rs`.
- [ ] **The one change it builds:** Implement `Remedy`, `WorkspaceFix::new` (constructor-enforced deletion `Confirm` gate + notebook cell-boundary check), `FixPlan` (`25` published `FixPlanKind`s), `CallEditor`, `StmtEditor`, `ImportEditor`, `Rename`, multi-pass `IsolationLevel::Group` loop, journaled `Transaction`, and overlay `Verifier` (syntax + self-clearing + no new findings `>=` fixed severity + idempotence).
- [ ] **The result you see:** All `1,296` YAML `fix:` templates, `438` `rewrite:` specs, and `25` `FixPlanKind`s run on one edit type, one applier, and one overlay verifier.
- [ ] **Unit verification:** Full CI suite + constructor unit tests proving deletion without `Confirm` returns `Err(NeedsPlan)` even with `--unsafe-fixes` + journal crash-recovery test stopping at every step (staging, manifest, rename) proving idempotent recovery.
- [ ] **Live surface verification:** `xtask verify-fixes samples --unsafe-fixes --verify-plans` passes for all YAML `fix:`, `rewrite:`, and `fixPlan` rules; `tests/fix_names.rs` and `tests/check_modes.rs` pass.
- [ ] **Perf verification:** Paired release `xtask verify-fixes samples --unsafe-fixes --verify-plans` wall time vs `PR-04` (fail if regresses).
- [ ] **Review gate:** Cross-model review + operator check on the verified safe-deletion allowlist (e.g. unused imports) matching current behavior.

---

### `PR-06` — Phase 4b: Family-by-Family `structuralFix` Migration ([#30](https://github.com/bjoernaagaard/xpd/issues/30))

- [ ] **Depends on:** `PR-05`. (May be split into 2–3 sub-PRs by family: `pandas+polars`, `numpy+scipy+arrays`, `sklearn+ml+plotly+python` for cheap, parallelizable reviews.)
- [ ] **Files it may edit:** `crates/xpd_rules/src/fixers/**` (new), `src/rewrite/**` (disconnect migrated families), `src/fix_plan/**` (disconnect migrated plan ops).
- [ ] **The one change it builds:** Port all `~128` `structuralFix` rewriters (`224` docs) onto `xpd_fix` builders (`CallEditor`, `StmtEditor`, `ImportEditor`, `Render`) preserving untouched code slices and comments verbatim.
- [ ] **The result you see:** Zero bundled rules call legacy `src/rewrite/`.
- [ ] **Unit verification:** Full CI suite + per-family unit tests.
- [ ] **Live surface verification:** `xtask verify-fixes samples --unsafe-fixes --verify-plans` passes with byte-identical fixed output on `samples/` (or explicit approved changelog diffs); `tests/check_modes.rs` passes.
- [ ] **Perf verification:** Paired release `xpd check samples -j 8` and `verify-fixes` show zero regression vs `PR-05`.
- [ ] **Review gate:** Cross-model review + **owner confirmation before deleting** `src/rewrite/`, `src/fix_plan/`, `src/text_edit.rs`, `src/fix_driver.rs` once zero callers remain.

---

### `PR-07` — Phase 5: Salsa Project Graph (`xpd_graph`), `untangle`, `workspaceFix`, Notebooks & 1M-LOC Cache Gate ([#31](https://github.com/bjoernaagaard/xpd/issues/31))

- [ ] **Depends on:** `PR-06`.
- [ ] **Files it may edit:** `Cargo.toml`, `Cargo.lock`, `deny.toml`, `.github/scripts/check_dependency_ceiling.py`, `crates/xpd_graph/**` (new), `crates/xpd_lang_treesitter/**` (new), `crates/xpd_project/**` (new), `crates/xpd_python/**` (`ruff_notebook` `.ipynb`), `examples/xtask.rs`.
- [ ] **The one change it builds:** Implement `LanguageBackend` + `ModuleGraphFacts`, `xpd_graph` (`petgraph` cycles, facade bypass, forwarders, unreferenced symbols, zones), `xpd_lang_treesitter` (Rust/Go + user `ast-grep` fallback), `xpd_project` (`ProjectHost`, `Distributions`, `GitTreeSystem`, `Recheck`, `audit`, `map`), migrate all `15` `workspaceFix` rules + `codemod` renames, enable `.ipynb` support, and run the 1M-LOC cache/RSS gate.
- [ ] **The result you see:** Every Python rule, fact, fix, plan, and workspace check runs on `xpd_project`; no bundled Python file touches tree-sitter; disk cache decision settled by measurement.
- [ ] **Unit verification:** Full CI suite + `tests/untangle_*.rs`, `tests/workspace_cases.rs`, `tests/code_clone_discovery.rs`, `.ipynb` round-trip tests (including rejecting cross-cell edits).
- [ ] **Live surface verification:** `xpd check samples --rule untangle`, `xpd check src`, `xpd audit --format json`, `xpd map`, E6 fleet sweep (every finding diff classified), and 1M-LOC OSS repo cold check.
- [ ] **Perf verification:** Paired release cold (`XPD_NO_CACHE=1`): `check samples --rule untangle <= 80 ms` (trunk baseline `444–688 ms`), `check src <= 120 ms` (trunk baseline `436–695 ms`), 1M-LOC repo `<= 10 s` and bounded RSS (triggers chunk batching or `ruff_cache` `module_facts` store if failed).
- [ ] **Review gate:** Cross-model review + **owner confirmation before deleting** `src/untangle/`, `src/codemod/`, and (if cache gate passes) `src/check_cache.rs` + `workspace-facts`.

---

### `PR-08` — Phase 6: Non-Blocking Cancellable LSP, Warm MCP Sessions, Full Perf Gates & Legacy Retirement ([#32](https://github.com/bjoernaagaard/xpd/issues/32))

- [ ] **Depends on:** `PR-07`.
- [ ] **Files it may edit:** `Cargo.toml`, `Cargo.lock`, `deny.toml`, `.github/scripts/check_dependency_ceiling.py`, `crates/{xpd_embed,xpd_find,xpd_service,xpd_cli,xpd_lsp,xpd_mcp}/**` (new), `src/**` (retire remaining legacy monolith), `docs/**` (if user-visible behavior or docs change).
- [ ] **The one change it builds:** Extract `xpd_embed` (sole C++ crate), `xpd_find`, `xpd_service`, and thin `xpd_cli`/`xpd_lsp`/`xpd_mcp` adapters (sole Tokio crate = `xpd_mcp`); implement `ty_server`-pattern non-blocking cancellable LSP worker pool and warm per-root MCP `ProjectHost`s (dropping snapshots before `equiv`/`embed`, stat/mtime change checks, Salsa-diff subscriptions); retire all remaining legacy modules and the Phase 2 range bridge.
- [ ] **The result you see:** One Salsa `ProjectDatabase` drives CLI, LSP, and MCP; sub-100 ms cold `check samples`; sub-20 ms LSP edits; clean workspace.
- [ ] **Unit verification:** Full CI suite + `cargo deny check --all-features` (strict `wrappers` on `ast-grep-core` limited to `xpd_lang_treesitter` only!) + `xtask check-layers` + Salsa event-log test proving body edits do NOT re-run `project_graph` or untouched files.
- [ ] **Live surface verification:** `tests/protocol_surfaces.rs`, `tests/check_modes.rs`, `tests/surface_parity.rs`, `xpd find --check indexes/questions.json`, `../xpo` `cargo xtask run contract`, all 4 Linux Zig wheels + macOS arm64 wheel + wheel-from-sdist smoke tests (`x86_64` manylinux binary `<= 152,000,000` bytes).
- [ ] **Perf verification:** Full paired release gate table (`XPD_NO_CACHE=1`):
  - `check samples -j 8 <= 100 ms` (`<= 0.6 s` CPU) and `-j 1 <= 450 ms` (trunk baseline `859–1,580 ms` / `5.5–7.6 s`), peak RSS `<= 150 MB` (baseline `715–790 MB`).
  - `samples/good.py <= 15 ms`; 5-import empty file `<= 12 ms`.
  - Scripted 200-edit LSP replay (body + signature edits): `<= 20 ms` p95.
  - Warm MCP repeat `check` after 1-file edit: `<= 30 ms`.
- [ ] **Review gate:** Cross-model review + **owner confirmation before deleting** remaining legacy files and cutting the major release.

---

### Independent Optional Follow-Ups (Phase 7 — Each Ships or Declines Alone)

#### `PR-09` — Phase 7a: `xpd_lang_js` on `oxc_parser`, `oxc_semantic`, `oxc_resolver` ([#33](https://github.com/bjoernaagaard/xpd/issues/33))
- [ ] **Depends on:** `PR-07`. Independent of `PR-08`.
- [ ] **Files:** `Cargo.toml`, `Cargo.lock`, `deny.toml`, `.github/scripts/check_dependency_ceiling.py`, `crates/xpd_lang_js/**`, `crates/xpd_lang_treesitter/**`, `crates/xpd_project/**`.
- [ ] **Change & result:** Replace `57 KB` of tree-sitter JS/TS code with quarantined `oxc_*` backend implementing `LanguageBackend`.
- [ ] **Verify (unit / live / perf):** Full CI + `deny.toml` `oxc_*` wrappers; JS/TS `untangle`/`harden`/`optimize`/`discover` tests identical or classified improvement; JS/TS scan time improves vs tree-sitter baseline; all wheels `<= 152 MB`.
- [ ] **Review gate:** Cross-model review + owner confirmation to delete legacy JS tree-sitter code.

#### `PR-10` — Phase 7b: Evaluate Pure-Rust Embedding Replacement in `xpd_embed` ([#34](https://github.com/bjoernaagaard/xpd/issues/34))
- [ ] **Depends on:** `PR-08`. Independent of `PR-09`, `PR-11`, `PR-12`.
- [ ] **Files:** `crates/xpd_embed/**`, `Cargo.toml`, `Cargo.lock`, `deny.toml`, `indexes/vectors.bin`, `docs/releasing.md`.
- [ ] **Change & result:** Swap `llama-cpp-2` ONLY if a pure-Rust backend passes `find --check indexes/questions.json`, `cargo deny`, and removes CMake from builds; otherwise close as declined.
- [ ] **Verify (unit / live / perf):** `xpd find --write-vectors indexes/vectors.bin` + rebuild + `xpd find --check indexes/questions.json` zero regression; `cargo deny` green; query latency and wheel size `<= 152 MB`.
- [ ] **Review gate:** Cross-model review + owner approval of any new dependency license.

#### `PR-11` — Phase 7c: Pack-by-Pack Semantic Anchor Tightening ([#35](https://github.com/bjoernaagaard/xpd/issues/35))
- [ ] **Depends on:** `PR-04`. Independent of `PR-05`–`PR-10`.
- [ ] **Files:** `crates/xpd_rule_ir/**`, `crates/xpd_rule_compiler/**`, `crates/xpd_lint/**`, `examples/xtask.rs` (`upgrade-anchors`), `rules/<pack>/*.yml` (pack-by-pack).
- [ ] **Change & result:** Add semantic `call:` / `resolves_or_calls:` operators and migrate packs with reviewed corpus finding diffs, deleting YAML import-resolution boilerplate.
- [ ] **Verify (unit / live / perf):** Full CI + `xtask verify-fixes` + `xtask check-rule-admission` + reviewed finding diff per pack; `check samples -j 8` stays `<= 100 ms`.
- [ ] **Review gate:** **Operator review required** per pack because findings change (false positives removed, aliased imports caught).

#### `PR-12` — Phase 7d: Rebuild `xpd index` on `ty` `SemanticIndex` ([#36](https://github.com/bjoernaagaard/xpd/issues/36))
- [ ] **Depends on:** `PR-08`. Independent of `PR-09`, `PR-10`, `PR-11`.
- [ ] **Files:** `crates/xpd_find/**`, `crates/xpd_python/**`.
- [ ] **Change & result:** Replace `local_index.rs` tree-sitter walker with `xpd_python` `SemanticIndex` extraction preserving sidecar JSON schema.
- [ ] **Verify (unit / live / perf):** Full CI + `xpd index` parity + `xpd find --index <sidecar.json>` + `../xpo` contract; indexing speed `<=` baseline.
- [ ] **Review gate:** Cross-model review + owner confirmation to delete legacy local indexer.

---

## 5. What Stays Unproven Until Execution Gates

- Full-corpus lowering beyond the 3 measured packs (`1,554` remaining docs across `41` packs) — settled in `PR-03`.
- Full-size pandas/numpy/sklearn `.pyi` overlay timing and memory at scale (`1M+` LOC repo under `ruff_db`'s same-revision AST retention) — settled in `PR-04` and `PR-07`.
- `macOS arm64` wheel build with the new workspace — settled in `PR-02` and `PR-08`.
- Pure-Rust embedding replacement quality against `indexes/questions.json` — settled in `PR-10`.
