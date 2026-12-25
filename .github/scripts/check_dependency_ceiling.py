# Gap: enforces a total Cargo.lock package count ceiling (MAX_PACKAGES); cargo-deny enforces duplicate versions and crate bans but has no package-count cap.
# Upstream: https://github.com/EmbarkStudios/cargo-deny
"""Fail when the dependency tree grows beyond its package-count ceiling.

`Cargo.lock` may hold at most `MAX_PACKAGES` packages. Lower this ceiling when a change shrinks the
tree. Duplicate versions (`multiple-versions = "deny"`), crate bans (`sqlx`, `duroxide-pg`,
`openssl`, `openssl-sys`, `native-tls`), and advisory rules live in `deny.toml`.

Usage: check_dependency_ceiling.py
"""

import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
MAX_PACKAGES = 414


def main() -> int:
    packages = tomllib.loads((ROOT / "Cargo.lock").read_text(encoding="utf-8"))["package"]
    errors = []
    if len(packages) > MAX_PACKAGES:
        errors.append(f"Cargo.lock has {len(packages)} packages, the ceiling is {MAX_PACKAGES}")
    for error in errors:
        print(f"dependency ceiling: {error}", file=sys.stderr)
    print(f"dependency ceiling: {len(packages)} packages, {len(errors)} failures")
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
