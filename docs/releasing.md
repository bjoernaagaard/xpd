# Releasing xpd

Format: Diátaxis (how-to)

Build from the exact `main` commit you intend to release. The release commands run the dependency audit, build the distributions, and test the resulting wheels.

## 1. Prepare `main`

Pull requests and pushes to `main` run `.github/workflows/ci.yml` and `.github/workflows/docs.yml` on GitHub-hosted `ubuntu-latest` runners.

1. Bump `Cargo.toml` and `Cargo.lock` together in one commit on `main` and verify the local checks (`cargo deny check`, `cargo clippy --all-targets --all-features -- -D warnings`, `cargo nextest run --no-fail-fast`, `npm audit --prefix website --audit-level=high`, and the website build) before pushing.
2. Confirm the tag is free: `git ls-remote --tags origin "refs/tags/v$VERSION"` prints nothing.
3. Run the slow and reporting checks and fix or file what they find:
   - Monolith stress, static then behavioral: `uv run --no-project --python 3.14 tools/stress-monoliths.py static --verify-zero`, then the `behavioral` mode against DSPy at a pinned revision (see `tools/stress-monoliths.py --help`; set `UV_CONCURRENT_BUILDS=2 UV_CONCURRENT_INSTALLS=2`).
   - Upstream preprocessing drift: `uv run --no-project --python 3.14 tools/report-preprocessing-drift.py`.
   - Dependency pin freshness: `python3 .github/scripts/check_deps_freshness.py` (add `--upsert-issue` to refresh the GitHub tracking issue).
   - Paired performance budget against `BASE_REV` on a quiet local host (omitted from shared hosted CI runners because wall-clock variance is noisy): `cargo build --bin xpd && python3 .github/scripts/check_perf_budget.py target/debug/xpd`.
   - Docs against the newest example libraries: `XPD_NEWEST_LIBRARIES=1 npm run build --prefix website`.

## 2. Build and smoke-test the artifacts

Use clean checkouts at the same SHA on Linux x86_64 (`vps`) and macOS arm64 (`mini`). Start with an empty `dist/` or the artifacts of this same version. Keep the Cargo target directory and the compiler cache between builds. Both hosts need rustup, uv and cargo-deny. Linux also needs Clang, CMake, Podman and arm64 binfmt support.

Run the build and smoke steps on each host, in parallel if available. On `vps`, wrap each release build command with `systemd-run --user --scope --slice=app-t3code.slice --unit="t3code-job-$(systemd-id128 new)" --`.

### Linux x86_64 (`vps`)

The Linux build keeps its pinned maturin and Zig tools outside the checkout so bindgen can resolve Zig headers. It builds manylinux2014 and musllinux 1.2 wheels for x86_64 and aarch64 plus the sdist. Only Zig builds clear the native linker flags. The x86_64 manylinux executable must fit in 152,000,000 bytes.

```bash
(
  set -eu
  cargo deny check
  tools="${XDG_CACHE_HOME:-$HOME/.cache}/xpd/release"
  uv venv --allow-existing "$tools" --python 3.13
  uv pip install --python "$tools/bin/python" maturin==1.16.0 ziglang==0.17.1 patchelf==0.19.3.0
  export PATH="$tools/bin:$PATH" CARGO_ZIGBUILD_PYTHON_PATH="$tools/bin/python"
  for spec in x86_64-unknown-linux-gnu:2014 aarch64-unknown-linux-gnu:2014 \
              x86_64-unknown-linux-musl:musllinux_1_2 aarch64-unknown-linux-musl:musllinux_1_2; do
    target=${spec%%:*}
    rustup target add "$target"
    case "$target" in
      x86_64-*) set -- GGML_SSE42=ON GGML_AVX=ON GGML_AVX2=ON GGML_FMA=ON GGML_F16C=ON ;;
      *) set -- ;;
    esac
    env "$@" CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS="" CARGO_BUILD_RUSTFLAGS="" RUSTFLAGS="" \
      maturin build --locked --release --zig --target "$target" --manylinux "${spec#*:}" --out dist
  done
  maturin sdist --out dist
  python3 .github/scripts/check_binary_size.py dist/*manylinux*x86_64*.whl --max-bytes 152000000
  sccache --show-stats
)
```

### macOS arm64 (`mini`)

```bash
(
  set -eu
  cargo deny check
  MACOSX_DEPLOYMENT_TARGET=11.0 uvx --from maturin==1.16.0 maturin build --locked --release --out dist
  sccache --show-stats
)
```

### Smoke-test the built wheels

Run on both `vps` and `mini`. On Linux, Podman first checks the aarch64 manylinux wheel. Then each host tests its native wheel in an isolated uv environment with the CLI and MCP discovery, tool listing, and a `fix_plan` call. Set `XPD_PACKAGE` to test a published package instead of a local wheel.

```bash
(
  set -eu
  if [ -z "${XPD_PACKAGE:-}" ]; then
    case "$(uname -s)" in
      Darwin) set -- dist/*macosx_11_0_arm64.whl ;;
      Linux)
        set -- dist/*manylinux*aarch64*.whl
        test "$#" -eq 1 && test -f "$1" || exit 1
        podman run --rm --platform linux/arm64 -v "$PWD:/src:ro" -w /src \
          ghcr.io/astral-sh/uv:python3.13-bookworm-slim@sha256:d5e34701320b43e3f110543e96d8ee5e676b9a716d9f6868a0d02e525fd30ded \
          uv run --isolated --no-project --with "$1" -- xpd check samples/good.py --format text
        set -- dist/*manylinux*x86_64*.whl
        ;;
    esac
    test "$#" -eq 1 && test -f "$1" || exit 1
    XPD_PACKAGE=$1
  fi
  uv run --isolated --no-project --python 3.13 --refresh-package xpd --with "$XPD_PACKAGE" -- python - <<'PY'
import json, os, pathlib, subprocess, sys
META = {"io.modelcontextprotocol/protocolVersion": "2026-07-28", "io.modelcontextprotocol/clientInfo": {"name": "xpd-protocol-gate", "version": "1.0"}, "io.modelcontextprotocol/clientCapabilities": {"extensions": {"io.modelcontextprotocol/tasks": {}}, "roots": {}}}
class McpClient:
    def __init__(self, cmd, cwd, env):
        self.proc = subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, cwd=cwd, env=env)
        self.next_id = 1
    def call(self, method, params=None):
        req_id = self.next_id
        self.next_id += 1
        payload = dict(params or {})
        payload["_meta"] = META
        self.proc.stdin.write((json.dumps({"jsonrpc": "2.0", "id": req_id, "method": method, "params": payload}) + "\n").encode())
        self.proc.stdin.flush()
        while True:
            line = self.proc.stdout.readline()
            if not line:
                raise EOFError("MCP stdout closed unexpectedly")
            msg = json.loads(line)
            if msg.get("id") == req_id and ("result" in msg or "error" in msg):
                return msg
    def close(self):
        if self.proc.stdin and not self.proc.stdin.closed:
            self.proc.stdin.close()
        try:
            return self.proc.wait(timeout=10)
        finally:
            if self.proc.poll() is None:
                self.proc.kill()
                self.proc.wait(timeout=5)
subprocess.run(["xpd", "check", "samples/good.py", "--format", "text"], check=True)
client = McpClient(["xpd", "mcp", "--root", "."], pathlib.Path.cwd(), dict(os.environ))
try:
    disc = client.call("server/discover")["result"]
    assert disc["_meta"]["io.modelcontextprotocol/serverInfo"]["name"] == "xpd", disc
    assert "2026-07-28" in disc["supportedVersions"], disc
    tools = client.call("tools/list")["result"]["tools"]
    assert any(tool["name"] == "fix_plan" for tool in tools), tools
    result = client.call("tools/call", {"name": "fix_plan", "arguments": {"paths": ["samples/good.py"]}})["result"]
    assert not result.get("isError") and "structuredContent" in result, result
finally:
    status = client.close()
sys.exit(status)
PY
)
```

Copy the Mac wheel to `dist/` on `vps` and verify the six filenames and version before publishing.

## 3. Publish, promote the docs, then tag

1. Publish all six files from `vps`: `uv publish dist/*` with the host-local `UV_PUBLISH_TOKEN`.
2. Smoke-test the published package once PyPI serves it by running the smoke-test block above with `XPD_PACKAGE="xpd==$VERSION"` on both `vps` and `mini`. Retry while the index catches up; never publish again.
3. Promote the docs only after `uvx xpd@latest --version` reports `$VERSION` built from the release commit. `.github/workflows/docs.yml` skips deployment on `push` to `main` whenever `Cargo.toml` or the commit differs from the published PyPI `xpd@latest` build. While `main` HEAD is still the exact published release commit, trigger `.github/workflows/docs.yml` on `main`. The workflow requires repository secrets `CLOUDFLARE_API_TOKEN` and `CLOUDFLARE_ACCOUNT_ID`:

   ```bash
   gh workflow run docs.yml --ref main
   ```

   If `main` has moved past the release commit or you are promoting from a local checkout, build at the exact published revision and deploy with the host-local Cloudflare token:

   ```bash
   npm ci --prefix website && npm run build --prefix website
   (cd website && cf deploy ./out --force --tag "v$VERSION" --message "xpd $VERSION $(git rev-parse HEAD)")
   (cd website && node scripts/check-version.mjs --live --release)
   ```

   If promotion fails, rebuild and deploy at the exact published revision, verify the public pages, then tag. Do not publish again.
4. Create the tag last, with the GitHub Release (wheels and sdist live on PyPI):

   ```bash
   git log --no-merges --format='- %s (%h)' "$PREVIOUS_TAG..HEAD" | \
     gh release create "v$VERSION" --target "$(git rev-parse HEAD)" --title "v$VERSION" --notes-file -
   ```
