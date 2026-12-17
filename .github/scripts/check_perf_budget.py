# Gap: compare two locally built revisions on identical xpd fixtures with paired alternating runs.
# Upstream: https://github.com/sharkdp/hyperfine
"""Gate the median paired slowdown against the pre-migration main revision.

Advance BASE_REV only after reviewing the ratios. Both binaries use the locked dev profile.
"""

import argparse
import os
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

from _gate_lib import ROOT, git, write

BASE_REV = "64955d10ffbfc2804c1ca5a598b518c3ae37826a"
SLOWDOWN = 1.5
PACKAGES, FILES = 120, 8


def monorepo(repo: Path) -> None:
    git(repo, "init", "-q")
    write(repo / "go.mod", "module example.com/mono\n\ngo 1.22\n")
    for package in range(PACKAGES):
        for number in range(FILES):
            write(
                repo / f"internal/p{package}/f{number}.go",
                f"package p{package}\n\nfunc F{number}(x int) int {{ return x + {number} }}\n",
            )
            write(
                repo / f"cmd/c{package}/f{number}.go",
                f'package c{package}\n\nimport "example.com/mono/internal/p{package}"\n\n'
                f"func G{number}() int {{ return p{package}.F{number}({number}) }}\n",
            )
            write(
                repo / f"web/w{package}/f{number}.js",
                f"export function h{package}x{number}(value) {{ return value * {number}; }}\n",
            )
    git(repo, "add", "-A")
    git(repo, "commit", "-q", "--no-gpg-sign", "-m", "start")


def adapter_project(repo: Path) -> None:
    git(repo, "init", "-q")
    write(repo / ".gitignore", "__pycache__/\n")
    write(repo / "pkg/__init__.py", "")
    for i in range(60):
        write(
            repo / f"pkg/m{i}.py",
            f"def total_{i}(n):\n    return sum(range(n + {i}))\n",
        )
    imports = "\n".join(f"from pkg.m{i} import total_{i}" for i in range(60))
    calls = " + ".join(f"total_{i}(10)" for i in range(60))
    write(repo / "pkg/app.py", f"{imports}\n\n\ndef run():\n    return {calls}\n")
    git(repo, "add", "-A")
    git(repo, "commit", "-q", "--no-gpg-sign", "-m", "start")


def build_baseline(target: Path) -> Path:
    common = subprocess.check_output(
        ["git", "rev-parse", "--path-format=absolute", "--git-common-dir"], cwd=ROOT, text=True
    ).strip()
    subprocess.run(
        [
            "cargo",
            "install",
            "--quiet",
            "--locked",
            "--force",
            "--debug",
            "--git",
            Path(common).as_uri(),
            "--rev",
            BASE_REV,
            "--target-dir",
            target / "build",
            "--root",
            target,
            "--bin",
            "xpd",
            "xpd",
        ],
        cwd=ROOT,
        check=True,
    )
    return target / "bin/xpd"


def compare(pairs: list[tuple[float, float]]) -> tuple[float, bool]:
    ratio = statistics.median(candidate / baseline for baseline, candidate in pairs)
    return ratio, ratio > SLOWDOWN


def check_cases() -> None:
    for label, baseline, candidate, fails in [
        ("shared contention", 2.4, 2.4, False),
        ("candidate regression", 1.0, 2.4, True),
        ("at budget", 1.0, 1.5, False),
        ("over budget", 1.0, 1.501, True),
    ]:
        pairs = [(baseline * t, candidate * t) for t in (1, 2, 4)]
        if compare(pairs)[1] != fails:
            raise AssertionError(label)
    if compare([(1, 1), (10, 10), (1, 20)]) != (1.0, False):
        raise AssertionError("isolated scheduling delay")


def measure(
    root: Path, args: list[str], baseline: Path, candidate: Path
) -> list[tuple[float, float]]:
    env = {**os.environ, "XPD_NO_CACHE": "1"}

    def timed(binary: Path) -> float:
        start = time.perf_counter()
        subprocess.run(
            [binary, "check", *args, "--format", "json"],
            cwd=root,
            env=env,
            stdout=subprocess.DEVNULL,
            check=True,
        )
        return time.perf_counter() - start

    timed(baseline)
    timed(candidate)
    pairs = []
    for i in range(8):
        if i % 2:
            current = timed(candidate)
            pairs.append((timed(baseline), current))
        else:
            pairs.append((timed(baseline), timed(candidate)))
    return pairs


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("xpd", type=Path)
    args = parser.parse_args()
    check_cases()
    candidate = args.xpd.resolve()
    baseline = build_baseline(candidate.parents[1] / "perf-baseline")
    failed = False
    with tempfile.TemporaryDirectory(prefix="xpd-perf-budget-") as tmp:
        for name, setup, flags in [
            ("untangle-subpath", monorepo, ["internal", "--rule", "untangle"]),
            ("check-python", adapter_project, ["."]),
        ]:
            root = Path(tmp) / name
            root.mkdir()
            setup(root)
            ratio, regression = compare(measure(root, flags, baseline, candidate))
            print(f"perf budget: {name} vs {BASE_REV[:8]} {ratio:.3f}x (limit {SLOWDOWN}x)")
            failed |= regression
    return int(failed)


if __name__ == "__main__":
    sys.exit(main())
