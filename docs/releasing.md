# Releasing xpd

Format: Diátaxis (how-to)

xpd has no forge CI and no runners. A release is a local runbook: Linux wheels, the sdist, PyPI publication and docs promotion run on `vps`, and the macOS arm64 wheel builds on `mini`. The `git push` gate (`hk check --all --profile ci` through the `pre-push` hook) already covers every check that used to run in CI.

## 1. Prepare `main`

1. Bump `Cargo.toml` and `Cargo.lock` together in one commit on `main` and push it. The `pre-push` hook runs the full gate, including `cargo deny check`, `npm audit` and the docs build.
2. Confirm the tag is free: `git ls-remote --tags origin "refs/tags/v$VERSION"` prints nothing.
3. Run the slow and reporting checks that used to run on a schedule, and fix or file what they find:
   - Monolith stress, static then behavioral: `uv run --no-project --python 3.14 tools/stress-monoliths.py static --verify-zero`, then the `behavioral` mode against DSPy at a pinned revision (see `tools/stress-monoliths.py --help`; set `UV_CONCURRENT_BUILDS=2 UV_CONCURRENT_INSTALLS=2`).
   - Upstream preprocessing drift: `uv run --no-project --python 3.14 tools/report-preprocessing-drift.py`.
   - Dependency pin freshness: `python3 .github/scripts/check_deps_freshness.py` (add `--upsert-issue` to refresh the GitCafe tracking issue).
   - Docs against the newest example libraries: `XPD_NEWEST_LIBRARIES=1 npm run build --prefix website`.

## 2. Build and smoke-test the artifacts

Build into a fresh target directory without a build cache (`lto = "thin"`, `codegen-units = 16` come from `Cargo.toml`). On `vps`, from a clean checkout of the release commit:

```bash
export CARGO_TARGET_DIR=$(mktemp -d) CARGO_ZIGBUILD_CACHE_DIR=$(mktemp -d)
uv venv "$CARGO_TARGET_DIR/maturin" --python /usr/bin/python3
uv pip install --python "$CARGO_TARGET_DIR/maturin/bin/python" maturin==1.16.0 ziglang==0.17.1 patchelf==0.19.3.0
export PATH="$CARGO_TARGET_DIR/maturin/bin:$PATH" CARGO_ZIGBUILD_PYTHON_PATH="$CARGO_TARGET_DIR/maturin/bin/python"
for spec in x86_64-unknown-linux-gnu:2014 aarch64-unknown-linux-gnu:2014 \
            x86_64-unknown-linux-musl:musllinux_1_2 aarch64-unknown-linux-musl:musllinux_1_2; do
  target=${spec%%:*}; rustup target add "$target"
  case "$target" in x86_64-*) flags="GGML_SSE42=ON GGML_AVX=ON GGML_AVX2=ON GGML_FMA=ON GGML_F16C=ON" ;; *) flags= ;; esac
  env $flags maturin build --release --zig --target "$target" --manylinux "${spec#*:}" --out dist
done
maturin sdist --out dist
python3 .github/scripts/check_binary_size.py dist/*manylinux*x86_64*.whl --max-bytes 152000000
XPD_PACKAGE=$(ls dist/*manylinux*x86_64*.whl) hk check --profile release --step release_smoke
podman run --rm --platform linux/arm64 -v "$PWD:/src:ro" -w /src \
  ghcr.io/astral-sh/uv:python3.13-bookworm-slim@sha256:d5e34701320b43e3f110543e96d8ee5e676b9a716d9f6868a0d02e525fd30ded \
  sh -ec 'uv run --isolated --no-project --with "$(ls dist/*manylinux*aarch64*.whl)" -- xpd check samples/good.py --format text'
```

On `mini`, at the same commit, build and smoke-test the macOS wheel, then copy it into `dist/` on `vps`. Only a Mac can build it, because llama.cpp links Apple's frameworks:

```bash
CARGO_TARGET_DIR=$(mktemp -d) MACOSX_DEPLOYMENT_TARGET=11.0 uvx --from maturin==1.16.0 maturin build --release --out dist
XPD_PACKAGE=$(ls dist/*macosx*arm64*.whl) hk check --profile release --step release_smoke
```

## 3. Publish, promote the docs, then tag

1. Publish all six files from `vps`: `uv publish dist/*` with the host-local `UV_PUBLISH_TOKEN`.
2. Smoke-test the published package once PyPI serves it: `XPD_PACKAGE="xpd==$VERSION" hk check --profile release --step release_smoke` on both machines. Retry while the index catches up; never publish again.
3. Promote the docs only after `uvx xpd@latest --version` reports `$VERSION` built from the release commit. Build at the release commit and deploy with the host-local Cloudflare token:

   ```bash
   npm ci --prefix website && npm run build --prefix website
   (cd website && cf deploy ./out --force --tag "v$VERSION" --message "xpd $VERSION $(git rev-parse HEAD)")
   (cd website && node scripts/check-version.mjs --live --release)
   ```

   If promotion fails, rebuild and deploy at the exact published revision, verify the public pages, then tag. Do not publish again.
4. Create the tag last, with the GitCafe Release: `git log --no-merges --format='- %s (%h)' "$PREVIOUS_TAG..HEAD" | cafe release create "v$VERSION" --target "$(git rev-parse HEAD)" --title "v$VERSION" --notes-file -`. The wheels and sdist live on PyPI; the cafe CLI cannot upload release assets yet.
