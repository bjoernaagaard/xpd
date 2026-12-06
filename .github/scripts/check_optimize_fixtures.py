"""Fail when `xpd check --rule optimize` repeats a call that control flow keeps apart, or misses a true one.

The check writes a throwaway Git project and reads `xpd check . --rule optimize --format json`:

- Not `repeated-call`: a retry loop whose `try` body returns the call and whose last line
  calls it again (pudl `helpers.retry`), a call in a `try` body repeated after the `try`,
  calls on the two arms of an `if`, a nested closure mutating `nonlocal` state, a NumPy
  `Generator` PRNG draw, and consecutive `if` guards testing the same variable against
  disjoint literals.
- `repeated-call` and `repeated-mask`: the same call or mask computed twice in a row.
- No finding of `optimize`, `harden`, or `untangle` points into a `.pyi` stub that declares
  the same functions.

Usage: check_optimize_fixtures.py XPD
"""

# ruff: noqa: INP001, S603, S607, T201

import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

FILES = {
    "retry.py": """\
import time


def retry(func, retry_on, max_retries=5, **kwargs):
    for try_count in range(max_retries):
        try:
            return func(**kwargs)
        except retry_on:
            time.sleep(2**try_count)
    return func(**kwargs)
""",
    "fallback.py": """\
def load(read, path):
    try:
        text = read(path)
    except OSError:
        text = ""
    return text or read(path)
""",
    "branches.py": """\
def pick(compute, flag, value):
    if flag:
        result = compute(value)
    else:
        result = compute(value) * 2
    return result
""",
    "nonlocal_closure.py": """\
def allocate(size):
    offset = 0

    def alloc(width):
        nonlocal offset
        start = offset
        offset += width
        return start

    first = alloc(size)
    second = alloc(size)
    return first, second
""",
    "rng_generator.py": """\
import numpy as np


def draw_pair(shape, rng=None):
    gen = np.random.default_rng(0) if rng is None else rng
    z1 = gen.standard_normal(shape)
    z2 = gen.standard_normal(shape)
    return z1, z2
""",
    "disjoint_if.py": """\
def resolve(compute, kind, value):
    bound = None
    radius = None
    if kind == "ridge" and bound is None:
        bound = compute(value)
    elif kind != "ols" and bound is None:
        bound = 1.0
    if kind == "l1_l2" and radius is None and bound is not None:
        radius = compute(value)
    return bound, radius
""",
    "repeat.py": """\
def twice(compute, value):
    first = compute(value)
    second = compute(value)
    return first + second


def masked(frame):
    low = frame[frame["a"] > 1]["b"].sum()
    high = frame[frame["a"] > 1]["c"].sum()
    return low + high
""",
    "stubbed.py": """\
def area(width, height):
    return width * height


def perimeter(width, height):
    return 2 * (width + height)
""",
    "stubbed.pyi": """\
def area(width: float, height: float) -> float: ...
def perimeter(width: float, height: float) -> float: ...
""",
}

NOT_REPEATED = [
    "retry.py",
    "fallback.py",
    "branches.py",
    "nonlocal_closure.py",
    "rng_generator.py",
    "disjoint_if.py",
]
REPEATED = [("repeated-call", "repeat.py"), ("repeated-mask", "repeat.py")]
PACKS = ["optimize", "untangle", "harden"]


def check_issues(xpd: str, project: Path, pack: str) -> list[dict]:
    result = subprocess.run(
        [xpd, "check", ".", "--rule", pack, "--format", "json"],
        cwd=project,
        check=False,
        capture_output=True,
        text=True,
    )
    return json.loads(result.stdout).get("issues", [])


def commit_all(project: Path) -> None:
    for args in [["init", "-q"], ["add", "-A"], ["commit", "-q", "--no-gpg-sign", "-m", "x"]]:
        subprocess.run(
            ["git", "-c", "user.name=check", "-c", "user.email=check@example.invalid", *args],
            cwd=project,
            check=True,
            capture_output=True,
        )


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
    with tempfile.TemporaryDirectory(prefix="xpd-optimize-fixtures-") as tmp:
        project = Path(tmp) / "fixtures"
        project.mkdir()
        for name, text in FILES.items():
            (project / name).write_text(text, encoding="utf-8")
        commit_all(project)
        optimize = check_issues(xpd, project, "optimize")
        places = {(issue["rule"], issue["file"].removeprefix("./")) for issue in optimize}
        errors.extend(
            f"{name}: reported as repeated-call, though it is not a redundant pure call"
            for name in NOT_REPEATED
            if ("repeated-call", name) in places
        )
        errors.extend(
            f"{name}: {kind} was not reported"
            for kind, name in REPEATED
            if (kind, name) not in places
        )
        for pack in PACKS:
            issues = optimize if pack == "optimize" else check_issues(xpd, project, pack)
            errors.extend(
                f"{pack}: {issue['rule']} points into the stub {issue['file']}"
                for issue in issues
                if issue["file"].endswith(".pyi")
            )
    for error in errors:
        print(f"optimize fixtures: {error}", file=sys.stderr)
    print(f"optimize fixtures: {len(errors)} failures")
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
