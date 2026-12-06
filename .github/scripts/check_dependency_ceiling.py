"""Fail when the dependency tree grows, takes back a removed crate, or ignores a fixed advisory.

`Cargo.lock` may hold at most `MAX_PACKAGES` packages and `MAX_DUPLICATES` crate names in more
than one version. These are the counts after the rusqlite provider replaced sqlx, so lower
them when a change shrinks the tree. No crate of `BANNED` may come back: sqlx and duroxide-pg
brought OpenSSL and native-tls, and the SQLite of sqlx 0.8 carried RUSTSEC-2026-0459.
`deny.toml` may not ignore an advisory of `FIXED_ADVISORIES`.

Usage: check_dependency_ceiling.py
"""

# ruff: noqa: INP001, T201

import collections
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
MAX_PACKAGES = 327
MAX_DUPLICATES = 15
BANNED = ("sqlx", "duroxide-pg", "openssl", "native-tls")
FIXED_ADVISORIES = ("RUSTSEC-2026-0459", "RUSTSEC-2026-0543")


def main() -> int:
    packages = tomllib.loads((ROOT / "Cargo.lock").read_text(encoding="utf-8"))["package"]
    names = collections.Counter(package["name"] for package in packages)
    duplicates = sorted(name for name, count in names.items() if count > 1)
    ignored = {
        entry["id"]
        for entry in tomllib.loads((ROOT / "deny.toml").read_text(encoding="utf-8"))[
            "advisories"
        ].get("ignore", [])
    }
    errors = []
    if len(packages) > MAX_PACKAGES:
        errors.append(f"Cargo.lock has {len(packages)} packages, the ceiling is {MAX_PACKAGES}")
    if len(duplicates) > MAX_DUPLICATES:
        errors.append(
            f"{len(duplicates)} crates have more than one version, the ceiling is "
            f"{MAX_DUPLICATES}: {', '.join(duplicates)}"
        )
    errors.extend(
        f"Cargo.lock holds the removed crate {name}"
        for name in sorted(names)
        if name.startswith(BANNED)
    )
    errors.extend(
        f"deny.toml ignores the fixed advisory {id_}"
        for id_ in sorted(ignored)
        if id_ in FIXED_ADVISORIES
    )
    for error in errors:
        print(f"dependency ceiling: {error}", file=sys.stderr)
    print(
        f"dependency ceiling: {len(packages)} packages, {len(duplicates)} duplicated, "
        f"{len(errors)} failures"
    )
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
