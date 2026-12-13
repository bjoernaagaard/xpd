"""Check which locked version `check_deps_freshness.py` reports for each direct crate.

A direct crate is current at the version the root package resolves to, never at a newer copy
that only a transitive dependency pulls in. Each row is a named `cargo metadata` boundary.

Usage: check_deps_freshness_cases.py
"""

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from check_deps_freshness import direct_crate_versions

ROOT_ID = "path+file:///work/app#app@1.0.0"


def registry(name, version):
    return f"registry+https://github.com/rust-lang/crates.io-index#{name}@{version}"


def metadata(direct, transitive=()):
    """Build a `cargo metadata` payload: `direct` holds (extern name, package, version, kinds)."""
    packages = [{"id": ROOT_ID, "name": "app", "version": "1.0.0"}]
    deps = []
    for extern, name, version, kinds in direct:
        packages.append({"id": registry(name, version), "name": name, "version": version})
        deps.append(
            {
                "name": extern,
                "pkg": registry(name, version),
                "dep_kinds": [{"kind": kind, "target": None} for kind in kinds],
            }
        )
    nodes = [{"id": ROOT_ID, "deps": deps}]
    for parent, name, version in transitive:
        packages.append({"id": registry(name, version), "name": name, "version": version})
        nodes.append(
            {
                "id": registry(*parent),
                "deps": [
                    {
                        "name": name.replace("-", "_"),
                        "pkg": registry(name, version),
                        "dep_kinds": [{"kind": None, "target": None}],
                    }
                ],
            }
        )
    return {"packages": packages, "resolve": {"root": ROOT_ID, "nodes": nodes}}


CASES = [
    (
        "direct older copy beside a newer transitive copy",
        metadata(
            [("sha2", "sha2", "0.10.9", [None]), ("rmcp", "rmcp", "3.12.1", [None])],
            [(("rmcp", "3.12.1"), "sha2", "0.11.3")],
        ),
        {"sha2": "0.10.9", "rmcp": "3.12.1"},
    ),
    (
        "single locked copy",
        metadata([("serde", "serde", "1.0.230", [None])]),
        {"serde": "1.0.230"},
    ),
    (
        "hyphenated crate keeps its package name",
        metadata([("serde_saphyr", "serde-saphyr", "3.0.0", [None])]),
        {"serde-saphyr": "3.0.0"},
    ),
    (
        "build dependency counts as direct",
        metadata([("anyhow", "anyhow", "1.0.105", ["build"])]),
        {"anyhow": "1.0.105"},
    ),
    (
        "dev-only dependency is not direct",
        metadata([("tempfile", "tempfile", "3.27.0", ["dev"])]),
        {},
    ),
]


def main() -> int:
    failures = 0
    for name, payload, expected in CASES:
        actual = direct_crate_versions(payload)
        if actual != expected:
            failures += 1
            print(f"FAIL {name}: expected {expected}, got {actual}", file=sys.stderr)
    print(f"deps freshness cases: {len(CASES)} rows, {failures} failures")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
