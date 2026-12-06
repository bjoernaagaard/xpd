"""Fail when a subpath `untangle/unreferenced` misjudges names used outside it or reads the repository badly.

The check builds a throwaway Git repository with Go and JavaScript packages, then runs
`xpd check internal --rule untangle/unreferenced` on the packages that define the names:

- A Go function and a JavaScript export that only `cmd/b`, outside `internal`, uses are
  not `unreferenced`; a Go function and a JavaScript export that nothing uses are.
- Under `strace`, every survey of the run shares one walk of the repository (each folder
  outside `internal` is opened once), and more than one thread reads the files outside it.

Usage: check_untangle_external.py XPD
"""

# ruff: noqa: INP001, S603, S607, T201

import collections
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

FILLER_PACKAGES = 40
FILES_PER_PACKAGE = 5
MIN_READER_THREADS = 2
UNTANGLE = ["check", "internal", "--rule", "untangle/unreferenced"]


def git(repo: Path, *args: str) -> None:
    subprocess.run(
        ["git", "-c", "user.name=check", "-c", "user.email=check@example.invalid", *args],
        cwd=repo,
        check=True,
        capture_output=True,
    )


def write(path: Path, text: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8")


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


def unreferenced(xpd: str, repo: Path) -> set[str]:
    result = subprocess.run(
        [xpd, *UNTANGLE, "--format", "json"],
        cwd=repo,
        check=False,
        capture_output=True,
        text=True,
    )
    data = json.loads(result.stdout)
    return {
        issue["message"]
        for issue in data.get("issues", [])
        if issue.get("rule") == "unreferenced"
    }


def traced_reads(xpd: str, repo: Path, trace: Path) -> tuple[collections.Counter[str], set[str]]:
    env = {**os.environ, "XPD_NO_CACHE": "1"}
    subprocess.run(
        ["strace", "-f", "-e", "trace=openat,execve", "-o", str(trace), xpd, *UNTANGLE],
        cwd=repo,
        env=env,
        check=False,
        capture_output=True,
    )
    folders: collections.Counter[str] = collections.Counter()
    readers: set[str] = set()
    lines = trace.read_text(encoding="utf-8", errors="replace").splitlines()
    other_programs = {
        line.split()[0]
        for line in lines
        if " execve(" in line and " = 0" in line and not line.split('"')[1].endswith("/xpd")
    }
    pattern = re.compile(r'^(\d+)\s+openat\(AT_FDCWD, "([^"]+)", ([A-Z_|]+)')
    for line in lines:
        match = pattern.search(line)
        if not match or " = -1" in line:
            continue
        tid, path, flags = match.groups()
        if tid in other_programs or ("/filler/" not in path and "/web/" not in path):
            continue
        if "O_DIRECTORY" in flags:
            folders[path] += 1
        elif path.endswith((".go", ".js")):
            readers.add(tid)
    return folders, readers


def drop_git_environment() -> None:
    """Drop every GIT_ variable, which a hook inside `git commit` or `git push` exports.

    With them set, the `git init`, `git commit` and `xpd` runs in the temporary repositories
    of this check would act on the repository being committed: `git init` writes
    core.bare = true into its shared config, and fixture commits land on its branch.
    """
    for key in [key for key in os.environ if key.startswith("GIT_")]:
        del os.environ[key]


def main() -> int:
    drop_git_environment()
    xpd = str(Path(sys.argv[1]).resolve())
    errors = []
    with tempfile.TemporaryDirectory(prefix="xpd-untangle-external-") as tmp:
        repo = Path(tmp) / "mono"
        repo.mkdir()
        build(repo)
        found = " ".join(unreferenced(xpd, repo))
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
        if shutil.which("strace") is None:
            errors.append("strace is not installed, so the walk and the threads cannot be checked")
        else:
            folders, readers = traced_reads(xpd, repo, Path(tmp) / "trace.txt")
            walked_twice = sorted(path for path, opened in folders.items() if opened > 1)
            if not folders:
                errors.append("no folder outside internal was walked")
            if walked_twice:
                errors.append(
                    f"{len(walked_twice)} folders outside internal were walked more than once, "
                    f"such as {walked_twice[0]}"
                )
            if len(readers) < MIN_READER_THREADS:
                errors.append(f"the files outside internal were read by {len(readers)} thread")
    for error in errors:
        print(f"untangle external: {error}", file=sys.stderr)
    print(f"untangle external: {len(errors)} failures")
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
