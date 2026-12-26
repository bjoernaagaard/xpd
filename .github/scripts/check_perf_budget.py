# Gap: compare two locally built revisions on identical xpd fixtures with paired alternating runs.
# Upstream: https://github.com/sharkdp/hyperfine
"""Gate the median paired slowdown against the pre-migration main revision.

Advance BASE_REV only after reviewing the ratios. Both binaries are locked release builds;
pass a release build as the candidate.
"""

import argparse
import json
import os
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from typing import NamedTuple

from _gate_lib import ROOT, git, write

BASE_REV = "74deb5f37a3d800cb83d5c935e8e8ec333ff179c"
SLOWDOWN = 1.5
PACKAGES, FILES = 120, 8
SAMPLE_PAIRS, FIXTURE_PAIRS = 8, 40
GNU_TIME = Path("/usr/bin/time")


class Sample(NamedTuple):
    wall_ms: float
    cpu_s: float | None
    rss_mb: float | None
    findings: int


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


def baseline_cache_dir() -> Path:
    cache_home = os.environ.get("XDG_CACHE_HOME")
    base = Path(cache_home) if cache_home else Path.home() / ".cache"
    return base / "xpd" / "baselines" / BASE_REV


def build_baseline(cache_dir: Path | None = None) -> Path:
    target = cache_dir if cache_dir is not None else baseline_cache_dir()
    cached = target / "xpd"
    if cached.is_file():
        return cached
    target.mkdir(parents=True, exist_ok=True)
    common = subprocess.check_output(
        ["git", "rev-parse", "--path-format=absolute", "--git-common-dir"], cwd=ROOT, text=True
    ).strip()
    cmake = [] if shutil.which("cmake") else ["uv", "run", "--no-project", "--with", "cmake"]
    staging = Path(tempfile.mkdtemp(prefix="install-", dir=target))
    try:
        subprocess.run(
            [
                *cmake,
                "cargo",
                "install",
                "--quiet",
                "--locked",
                "--force",
                "--git",
                Path(common).as_uri(),
                "--rev",
                BASE_REV,
                "--root",
                staging,
                "--bin",
                "xpd",
                "xpd",
            ],
            cwd=ROOT,
            check=True,
        )
        (staging / "bin/xpd").replace(cached)
    finally:
        shutil.rmtree(staging, ignore_errors=True)
    return cached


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
    with tempfile.TemporaryDirectory(prefix="xpd-baseline-cache-test-") as tmp:
        cached = Path(tmp) / "xpd"
        cached.write_bytes(b"cached")
        if build_baseline(Path(tmp)) != cached:
            raise AssertionError("cached baseline miss")


def run_check(root: Path, args: list[str], binary: Path, report: Path) -> Sample:
    timed = GNU_TIME.is_file() and sys.platform == "linux"
    prefix = [GNU_TIME, "-v", "-o", report] if timed else []
    start = time.perf_counter()
    done = subprocess.run(
        [*prefix, binary, "check", *args, "--format", "json"],
        cwd=root,
        env={**os.environ, "XPD_NO_CACHE": "1"},
        stdout=subprocess.PIPE,
        check=False,
    )
    wall_ms = (time.perf_counter() - start) * 1000
    if done.returncode not in (0, 1):
        raise subprocess.CalledProcessError(done.returncode, done.args)
    findings = len(json.loads(done.stdout)["issues"])
    if not timed:
        return Sample(wall_ms, None, None, findings)
    stats = dict(
        line.strip().rsplit(": ", 1) for line in report.read_text().splitlines() if ": " in line
    )
    cpu_s = float(stats["User time (seconds)"]) + float(stats["System time (seconds)"])
    rss_mb = int(stats["Maximum resident set size (kbytes)"]) / 1024
    return Sample(wall_ms, cpu_s, rss_mb, findings)


def measure(
    root: Path, args: list[str], binaries: tuple[Path, Path], report: Path, count: int
) -> list[tuple[Sample, Sample]]:
    baseline, candidate = binaries

    def timed(binary: Path) -> Sample:
        return run_check(root, args, binary, report)

    timed(baseline)
    timed(candidate)
    pairs = []
    for i in range(count):
        if i % 2:
            current = timed(candidate)
            pairs.append((timed(baseline), current))
        else:
            pairs.append((timed(baseline), timed(candidate)))
    return pairs


def summarize(label: str, samples: tuple[Sample, ...]) -> str:
    counts = {sample.findings for sample in samples}
    if len(counts) != 1:
        raise AssertionError(f"{label}: finding count varies between runs: {sorted(counts)}")
    walls = [sample.wall_ms for sample in samples]
    wall = statistics.median(walls)
    cpu = rss = "n/a"
    if samples[0].cpu_s is not None:
        cpu = f"{statistics.median(sample.cpu_s for sample in samples):.2f} s"
        rss = f"{statistics.median(sample.rss_mb for sample in samples):.1f} MB"
    return (
        f"  {label:9} wall {wall:.1f} ms (range {min(walls):.1f}-{max(walls):.1f}, "
        f"spread {(max(walls) - min(walls)) / wall:.1%})  CPU {cpu}  peak RSS {rss}  "
        f"findings {counts.pop()}"
    )


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("xpd", type=Path, help="candidate release binary")
    parser.add_argument(
        "--baseline", type=Path, help="prebuilt release binary to use instead of building BASE_REV"
    )
    args = parser.parse_args()
    check_cases()
    candidate = args.xpd.resolve()
    if args.baseline:
        baseline, base_name = args.baseline.resolve(), str(args.baseline)
    else:
        baseline = build_baseline()
        base_name = BASE_REV[:8]
    failed = False
    with tempfile.TemporaryDirectory(prefix="xpd-perf-budget-") as tmp:
        for name, setup, flags in [
            ("samples-j1", None, ["samples", "-j", "1"]),
            ("samples-j8", None, ["samples", "-j", "8"]),
            ("untangle-subpath", monorepo, ["internal", "--rule", "untangle", "-j", "8"]),
            ("check-python", adapter_project, [".", "-j", "8"]),
        ]:
            root = ROOT
            if setup:
                root = Path(tmp) / name
                root.mkdir()
                setup(root)
            count = FIXTURE_PAIRS if setup else SAMPLE_PAIRS
            pairs = measure(root, flags, (baseline, candidate), Path(tmp) / "time.txt", count)
            ratio, regression = compare([(old.wall_ms, new.wall_ms) for old, new in pairs])
            print(f"perf budget: {name} vs {base_name} {ratio:.3f}x wall (limit {SLOWDOWN}x)")
            for label, samples in zip(
                ("baseline", "candidate"), zip(*pairs, strict=True), strict=True
            ):
                print(summarize(label, samples))
            failed |= regression
    return int(failed)


if __name__ == "__main__":
    sys.exit(main())
