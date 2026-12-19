# Releasing xpd

Format: Diátaxis (how-to)

Build from the exact `main` commit you intend to release. The release profile runs the dependency audit, builds the distributions and tests the resulting wheels. It skips the full CI suite.

## 1. Prepare `main`

1. Bump `Cargo.toml` and `Cargo.lock` together in one commit on `main` and push it. The `pre-push` hook runs the full gate, including `cargo deny check`, `npm audit` and the docs build.
2. Confirm the tag is free: `git ls-remote --tags origin "refs/tags/v$VERSION"` prints nothing.
3. Run the slow and reporting checks that used to run on a schedule, and fix or file what they find:
   - Monolith stress, static then behavioral: `uv run --no-project --python 3.14 tools/stress-monoliths.py static --verify-zero`, then the `behavioral` mode against DSPy at a pinned revision (see `tools/stress-monoliths.py --help`; set `UV_CONCURRENT_BUILDS=2 UV_CONCURRENT_INSTALLS=2`).
   - Upstream preprocessing drift: `uv run --no-project --python 3.14 tools/report-preprocessing-drift.py`.
   - Dependency pin freshness: `python3 .github/scripts/check_deps_freshness.py` (add `--upsert-issue` to refresh the GitCafe tracking issue).
   - Docs against the newest example libraries: `XPD_NEWEST_LIBRARIES=1 npm run build --prefix website`.

## 2. Build and smoke-test the artifacts

Use clean checkouts at the same SHA on Linux x86_64 (`vps`) and macOS arm64 (`mini`). Start with an empty `dist/` or the artifacts of this same version. Keep the Cargo target directory and the compiler cache between builds. Both hosts need rustup, uv and cargo-deny. Linux also needs Clang, CMake, Podman and arm64 binfmt support.

Run this on each host, in parallel if available.

```bash
# hk is removed: run the release_dist and release_smoke steps from git show 6c8e364e:hk.pkl by hand
sccache --show-stats
```

On `vps` wrap each release command with `systemd-run --user --scope --slice=app-t3code.slice --unit="t3code-job-$(systemd-id128 new)" --`. The Linux step keeps its pinned maturin and Zig tools outside the checkout so bindgen can resolve Zig headers. It builds manylinux2014 and musllinux 1.2 wheels for x86_64 and aarch64 plus the sdist. Only Zig builds clear the native linker flags. The x86_64 manylinux executable must fit in 152,000,000 bytes. Podman runs the aarch64 manylinux wheel.

On `mini`, maturin builds the native macOS 11 arm64 wheel. Each host tests its native wheel in an isolated uv environment with the CLI and MCP discovery, tool listing and a `fix_plan` call. Copy the Mac wheel to `dist/` on `vps` and verify the six filenames and version before publishing.

## 3. Publish, promote the docs, then tag

1. Publish all six files from `vps`: `uv publish dist/*` with the host-local `UV_PUBLISH_TOKEN`.
2. Smoke-test the published package once PyPI serves it: the `release` profile steps in `git show 6c8e364e:hk.pkl` on both machines. Retry while the index catches up; never publish again.
3. Promote the docs only after `uvx xpd@latest --version` reports `$VERSION` built from the release commit. Build at the release commit and deploy with the host-local Cloudflare token:

   ```bash
   npm ci --prefix website && npm run build --prefix website
   (cd website && cf deploy ./out --force --tag "v$VERSION" --message "xpd $VERSION $(git rev-parse HEAD)")
   (cd website && node scripts/check-version.mjs --live --release)
   ```

   If promotion fails, rebuild and deploy at the exact published revision, verify the public pages, then tag. Do not publish again.
4. Create the tag last, with the GitCafe Release: `git log --no-merges --format='- %s (%h)' "$PREVIOUS_TAG..HEAD" | cafe release create "v$VERSION" --target "$(git rev-parse HEAD)" --title "v$VERSION" --notes-file -`. The wheels and sdist live on PyPI; the cafe CLI cannot upload release assets yet.

## GitHub Actions on the public mirror

GitCafe remains the source of truth. Its push mirror at `github.com/bjoernaagaard/xpd` runs the former hk gate (removed) on pushes to `main` and manual dispatch. The CI checkout includes the history needed for the performance baseline. The hosted jobs use the tool pins in `.github/aqua.yaml`. CI caches the GGUF model under `$XPD_CACHE_DIR/models` separately from the compiler cache.

After section 1, select the Release workflow on the mirror and dispatch it on `main` at the green commit. Ubuntu and macOS 15 arm64 each run the `release` profile steps in `git show 6c8e364e:hk.pkl`. Download the two artifact bundles, verify the run SHA and the six filenames, and put the files in an empty `dist/` on `vps`. Continue with section 3. Publication, docs promotion and tagging stay local.
