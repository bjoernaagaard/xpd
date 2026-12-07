"""Fail when the dependency tree grows beyond its package or duplicate-version ceiling.

`Cargo.lock` may hold at most `MAX_PACKAGES` packages and `MAX_DUPLICATES` crate names in more
than one version. Lower these ceilings when a change shrinks the tree. Crate bans (`sqlx`,
`duroxide-pg`, `openssl`, `openssl-sys`, `native-tls`) and advisory rules live in `deny.toml`.

Usage: check_dependency_ceiling.py
"""

# ruff: noqa: INP001, T201

import collections
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
MAX_PACKAGES = 283
MAX_DUPLICATES = 15


def main() -> int:
    packages = tomllib.loads((ROOT / "Cargo.lock").read_text(encoding="utf-8"))["package"]
    names = collections.Counter(package["name"] for package in packages)
    duplicates = sorted(name for name, count in names.items() if count > 1)
    errors = []
    if len(packages) > MAX_PACKAGES:
        errors.append(f"Cargo.lock has {len(packages)} packages, the ceiling is {MAX_PACKAGES}")
    if len(duplicates) > MAX_DUPLICATES:
        errors.append(
            f"{len(duplicates)} crates have more than one version, the ceiling is "
            f"{MAX_DUPLICATES}: {', '.join(duplicates)}"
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
