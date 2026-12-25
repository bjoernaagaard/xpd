# xpd

Use the checkout binary for unreleased changes. The fleet CLI and MCP server use the published pin.
Keep native dependencies self contained for Zig wheel builds. Target system headers are unavailable to both build and runtime dependencies.
Follow [the release procedure](docs/releasing.md). Promote docs from the published commit before tagging.
If promotion fails, repeat only that step because PyPI versions cannot be replaced.

Ask before deleting code or adding suppressions. A static scan can miss references in configuration or strings.
Deletion needs a confirmed plan even when a caller opts into unsafe fixes.
Verify that each plan clears its own diagnostic. A successful edit can still leave the original problem in place.
Keep rule descriptions and `indexes/vectors.bin` in sync because the binary embeds the search index.
After editing rule docs, run `target/debug/xpd find --write-vectors indexes/vectors.bin` and rebuild before running `find --check`.

The mode tests launch the compiled xtask. On homelab, uv supplies CMake for the native build.

```sh
uv run --no-project --with cmake cargo build --locked --bin xpd --example xtask
uv run --no-project --with cmake cargo test --locked --test check_modes --test protocol_surfaces
target/debug/examples/xtask check-layers
target/debug/examples/xtask verify-fixes samples --unsafe-fixes --verify-plans
target/debug/xpd find --check indexes/questions.json
```

After CLI JSON, MCP schema or argument changes, sidecar changes or a release, run
`cargo xtask run contract` in `../xpo`. This checks the published interfaces.
