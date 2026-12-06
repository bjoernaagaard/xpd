"""Fail when a subpath `untangle/unreferenced` misjudges names used outside it.

The check builds a throwaway Git repository with Go and JavaScript packages across 40 filler
packages, then runs `xpd check internal --rule untangle/unreferenced` cold (`XPD_NO_CACHE=1`) and
warm:

- A Go function and a JavaScript export used only by `cmd/b`, outside `internal`, are not
  reported as `unreferenced`.
- A Go function and a JavaScript export with no callers anywhere are reported as `unreferenced`.
- Cold and warm cached runs produce identical findings.

Usage: check_untangle_external.py XPD
"""

# ruff: noqa: INP001, S603, T201

import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

from _gate_lib import drop_git_environment, git, write

FILLER_PACKAGES = 40
FILES_PER_PACKAGE = 5
UNTANGLE = ["check", "internal", "--rule", "untangle/unreferenced"]


def build(repo: Path) -> None:
    git(repo, "init", "-q")
    write(repo / "go.mod", "module example.com/mono\n\ngo 1.22\n")
    write(
        repo / "internal/a/a.go",
        "package a\n\n"
        "func UsedElsewhere() int { return 1 }\n\n"
        "func UsedInside() int { return 2 }\n\n"
        "func NeverCalled() int { return 3 }\n",
    )
    write(
        repo / "internal/c/c.go",
        'package c\n\nimport "example.com/mono/internal/a"\n\n'
        "func Inside() int { return a.UsedInside() }\n",
    )
    write(
        repo / "internal/a/lib.js",
        "export function usedFromB() { return 1; }\n"
        "export function usedHere() { return 2; }\n"
        "export function neverImported() { return 3; }\n",
    )
    write(
        repo / "internal/a/index.js",
        'import { usedHere } from "./lib.js";\n\nexport const here = usedHere();\n',
    )
    write(
        repo / "cmd/b/main.go",
        'package main\n\nimport "example.com/mono/internal/a"\n\n'
        "func main() { _ = a.UsedElsewhere() }\n",
    )
    write(
        repo / "cmd/b/index.js",
        'import { usedFromB } from "../../internal/a/lib.js";\n\n'
        "export const value = usedFromB();\n",
    )
    for package in range(FILLER_PACKAGES):
        for number in range(FILES_PER_PACKAGE):
            name = f"Filler{package}x{number}"
            write(
                repo / f"filler/p{package}/f{number}.go",
                f"package p{package}\n\nfunc {name}() int {{ return {number} }}\n",
            )
            write(
                repo / f"web/p{package}/f{number}.js",
                f"export function filler{package}x{number}() {{ return {number}; }}\n",
            )
    write(repo / "web/main.js", 'import "./p0/f0.js";\n')
    git(repo, "add", "-A")
    git(repo, "commit", "-q", "--no-gpg-sign", "-m", "start")


def unreferenced(xpd: str, repo: Path, *, no_cache: bool) -> set[str]:
    env = dict(os.environ)
    if no_cache:
        env["XPD_NO_CACHE"] = "1"
    else:
        env.pop("XPD_NO_CACHE", None)
    result = subprocess.run(
        [xpd, *UNTANGLE, "--format", "json"],
        cwd=repo,
        env=env,
        check=False,
        capture_output=True,
        text=True,
    )
    data = json.loads(result.stdout)
    return {
        issue["message"] for issue in data.get("issues", []) if issue.get("rule") == "unreferenced"
    }


def main() -> int:
    drop_git_environment()
    xpd = str(Path(sys.argv[1]).resolve())
    errors = []
    with tempfile.TemporaryDirectory(prefix="xpd-untangle-external-") as tmp:
        repo = Path(tmp) / "mono"
        repo.mkdir()
        build(repo)
        cold = unreferenced(xpd, repo, no_cache=True)
        warm = unreferenced(xpd, repo, no_cache=False)
        if cold != warm:
            errors.append(f"cold and warm untangle findings diverged: {cold!r} vs {warm!r}")
        found = " ".join(sorted(cold))
        errors.extend(
            f"`{name}` has no caller anywhere but was not reported"
            for name in ["NeverCalled", "neverImported"]
            if name not in found
        )
        errors.extend(
            f"`{name}` is used from cmd/b but was reported as unreferenced"
            for name in ["UsedElsewhere", "usedFromB"]
            if name in found
        )
    for error in errors:
        print(f"untangle external: {error}", file=sys.stderr)
    print(f"untangle external: {len(errors)} failures")
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
