"""Fail when `xpd optimize` runs an adapter twice or judges adapter timing as one sum.

Each case builds a throwaway Git project with a performance adapter that has a small `hot`
workload and a large `cold` one, starts an optimize run, commits a fix and gates it:

- `single-run`: `start` and `gate` each call the adapter's `workloads()` exactly once, and
  `plan` reuses what `start` measured on the same commit.
- `pareto`: a fix that makes `hot` four times faster is kept although the sum of both
  workloads stays inside its noise, and a fix that makes `cold` faster while `hot` regresses
  is rejected although the sum gets faster.

The workloads sleep, so their timings hold steady on a busy machine. `cold` alternates between
two lengths, so its runs spread over 40 ms: the sum of both workloads overlaps before and after
any change to `hot`, while `hot` alone moves far outside its own noise.

Usage: check_adapter_gate.py XPD [--case single-run|pareto|all]
"""

# ruff: noqa: INP001, S603, S607, T201

import argparse
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

ADAPTER = """\
import os
import pathlib

import work

COUNTER = pathlib.Path(os.environ["XPD_CHECK_ADAPTER_COUNT"])


def workloads():
    with COUNTER.open("a") as calls:
        calls.write("workloads\\n")
    return {"hot": work.hot, "cold": work.cold}
"""

WORK = """\
import itertools
import time

CALLS = itertools.count()


def hot():
    time.sleep({hot} / 1000)


def cold():
    time.sleep(({cold_even} if next(CALLS) % 2 == 0 else {cold_odd}) / 1000)
"""

START = {"hot": 24, "cold_even": 20, "cold_odd": 60}
FASTER_HOT = {"hot": 6, "cold_even": 20, "cold_odd": 60}
SLOWER_HOT_FASTER_COLD = {"hot": 60, "cold_even": 2, "cold_odd": 2}


def git(project: Path, *args: str) -> None:
    subprocess.run(
        ["git", "-c", "user.name=check", "-c", "user.email=check@example.invalid", *args],
        cwd=project,
        check=True,
        capture_output=True,
    )


def write_work(project: Path, times: dict[str, int]) -> None:
    (project / "work.py").write_text(WORK.format(**times), encoding="utf-8")


def calls(counter: Path) -> int:
    return len(counter.read_text(encoding="utf-8").splitlines()) if counter.exists() else 0


class Project:
    def __init__(self, xpd: str, root: Path) -> None:
        self.xpd = xpd
        self.root = root
        self.counter = root.parent / f"{root.name}.calls"
        self.env = {**os.environ, "XPD_CHECK_ADAPTER_COUNT": str(self.counter)}
        root.mkdir()
        git(root, "init", "-q")
        (root / ".gitignore").write_text("__pycache__/\n", encoding="utf-8")
        (root / "perf_adapter.py").write_text(ADAPTER, encoding="utf-8")
        write_work(root, START)
        git(root, "add", "-A")
        git(root, "commit", "-q", "--no-gpg-sign", "-m", "start")

    def xpd_run(self, *args: str) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            [self.xpd, "optimize", *args],
            cwd=self.root,
            env=self.env,
            check=False,
            capture_output=True,
            text=True,
        )

    def start(self) -> None:
        started = self.xpd_run("start", "--adapter", "perf_adapter.py", ".")
        if started.returncode != 0:
            sys.exit(f"optimize start failed:\n{started.stdout}{started.stderr}")

    def plan(self) -> None:
        fix = {"id": "speed", "title": "Change the work", "goal": "faster", "findings": []}
        plan = {"fixes": [fix]}
        plan_file = self.root.parent / f"{self.root.name}.plan.json"
        plan_file.write_text(json.dumps(plan), encoding="utf-8")
        planned = self.xpd_run("plan", str(plan_file))
        if planned.returncode != 0:
            sys.exit(f"optimize plan failed:\n{planned.stdout}{planned.stderr}")

    def start_and_plan(self) -> None:
        self.start()
        self.plan()

    def gate(self, times: dict[str, int]) -> subprocess.CompletedProcess[str]:
        write_work(self.root, times)
        git(self.root, "commit", "-q", "--no-gpg-sign", "-am", "fix")
        return self.xpd_run("gate", "speed")


def single_run(xpd: str, base: Path) -> list[str]:
    project = Project(xpd, base / "single")
    errors = []
    for command, expected, step in [
        ("start", 1, project.start),
        ("plan", 0, project.plan),
        ("gate", 1, lambda: project.gate(FASTER_HOT)),
    ]:
        before = calls(project.counter)
        step()
        if (n := calls(project.counter) - before) != expected:
            errors.append(
                f"single-run: `{command}` called workloads() {n} times, expected {expected}"
            )
    return errors


def pareto(xpd: str, base: Path) -> list[str]:
    errors = []
    diluted = Project(xpd, base / "diluted")
    diluted.start_and_plan()
    kept = diluted.gate(FASTER_HOT)
    if kept.returncode != 0:
        errors.append(
            "pareto: a 4x faster hot workload beside a noisy cold one was rejected:\n"
            + (kept.stdout + kept.stderr)[-600:]
        )
    hidden = Project(xpd, base / "hidden")
    hidden.start_and_plan()
    rejected = hidden.gate(SLOWER_HOT_FASTER_COLD)
    if rejected.returncode == 0:
        errors.append(
            "pareto: a fix that made the hot workload 2.5x slower was kept because the sum got"
            " faster"
        )
    elif "Workload hot" not in rejected.stdout + rejected.stderr:
        errors.append(
            "pareto: the hidden regression was rejected without naming the hot workload:\n"
            + (rejected.stdout + rejected.stderr)[-600:]
        )
    return errors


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
    parser.add_argument("--case", choices=["single-run", "pareto", "all"], default="all")
    args = parser.parse_args()
    xpd = str(Path(args.xpd).resolve())
    errors = []
    with tempfile.TemporaryDirectory(prefix="xpd-adapter-gate-") as tmp:
        if args.case in {"single-run", "all"}:
            errors += single_run(xpd, Path(tmp))
        if args.case in {"pareto", "all"}:
            errors += pareto(xpd, Path(tmp))
    for error in errors:
        print(f"adapter gate: {error}", file=sys.stderr)
    print(f"adapter gate: {args.case}, {len(errors)} failures")
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
