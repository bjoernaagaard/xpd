# Cache Rust compilations across releases

Keep Cargo's target directory between builds on the same host. Fleet configures sccache as the Rust compiler wrapper and mold as the native Linux linker. Hosted jobs set `RUSTC_WRAPPER=sccache` and use separate GitHub Actions cache keys for CI and each release platform. Set `RUSTC_WRAPPER=""` to diagnose a broken wrapper locally.

For Linux wheels, maturin uses Zig's linker. Clear Cargo's target and build rustflags and set `RUSTFLAGS=""` on that command so the native mold argument cannot reach Zig. Keep the wrapper enabled.

The performance gate builds the pinned baseline from the local Git history under the Cargo target directory. It compares paired timings with caches disabled in both xpd processes. Review both workload ratios before moving `BASE_REV` in the gate script.
