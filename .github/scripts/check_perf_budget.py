"""Fail when subpath `untangle` or Python `xpd check` gets slower.

The check builds a throwaway Go and JavaScript monorepo and a small Python project, times two
commands with hyperfine, and compares each median with `.github/perf-baseline.json`:

- `untangle-subpath`: `xpd check internal --rule untangle` in the monorepo, which reads every
  Go and JavaScript file outside `internal` for the names used there.
- `check-python`: `xpd check .` in the Python project with cache disabled.

A command fails when its median is more than 1.5 times the baseline median and even its
fastest run is more than 1.5 times the baseline's slowest, so noise on a busy machine, which
slows some runs but rarely all of them, does not fail it. Times
come from the binary given, so record the baseline with the same build:
`check_perf_budget.py target/debug/xpd --record`.

Usage: check_perf_budget.py XPD [--record]
"""

# ruff: noqa: INP001, S603, S607, T201

import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
BASELINE = ROOT / ".github/perf-baseline.json"
SLOWDOWN = 1.5
PACKAGES, FILES = 120, 8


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


def timed(commands: dict[str, tuple[Path, str, str]], export: Path) -> dict[str, dict]:
    args = ["hyperfine", "--shell=default", "--warmup", "1", "--runs", "7"]
    args += ["--export-json", str(export)]
    for name, (folder, prepare, command) in commands.items():
        args += ["--command-name", name]
        args += ["--prepare", prepare or "true"]
        args += [f"cd {folder} && {command}"]
    subprocess.run(args, check=True, capture_output=True)
    results = json.loads(export.read_text(encoding="utf-8"))["results"]
    times = {}
    for result in results:
        wall = result["summary"]["time_wall_clock"]
        times[result["name"]] = {key: round(wall[key], 4) for key in ["median", "min", "max"]}
    return times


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
    parser = argparse.ArgumentParser()
    parser.add_argument("xpd")
    parser.add_argument("--record", action="store_true")
    args = parser.parse_args()
    if shutil.which("hyperfine") is None:
        print("perf budget: hyperfine is not installed", file=sys.stderr)
        return 1
    xpd = str(Path(args.xpd).resolve())
    with tempfile.TemporaryDirectory(prefix="xpd-perf-budget-") as tmp:
        mono, project = Path(tmp) / "mono", Path(tmp) / "project"
        mono.mkdir()
        project.mkdir()
        monorepo(mono)
        adapter_project(project)
        times = timed(
            {
                "untangle-subpath": (
                    mono,
                    "",
                    f"XPD_NO_CACHE=1 {xpd} check internal --rule untangle --format json",
                ),
                "check-python": (
                    project,
                    "",
                    f"XPD_NO_CACHE=1 {xpd} check . --format json",
                ),
            },
            Path(tmp) / "hyperfine.json",
        )
    if args.record:
        BASELINE.write_text(json.dumps(times, indent=2, sort_keys=True) + "\n", encoding="utf-8")
        print(f"perf budget: recorded {times}")
        return 0
    baseline = json.loads(BASELINE.read_text(encoding="utf-8"))
    errors = []
    for name, now in times.items():
        was = baseline.get(name)
        if was is None:
            errors.append(f"{name} has no baseline; record one with --record")
        elif now["median"] > was["median"] * SLOWDOWN and now["min"] > was["max"] * SLOWDOWN:
            errors.append(
                f"{name} median went from {was['median']:.3f} s to {now['median']:.3f} s "
                f"(fastest {now['min']:.3f} s, baseline slowest {was['max']:.3f} s)"
            )
        print(f"perf budget: {name} {was and was['median']} s -> {now['median']} s")
    for error in errors:
        print(f"perf budget: {error}", file=sys.stderr)
    print(f"perf budget: {len(errors)} failures")
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
