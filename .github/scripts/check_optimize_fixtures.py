"""Fail when `xpd optimize` repeats a call that control flow keeps apart, or misses a true one.

The check writes a throwaway Git project and reads `xpd optimize --format json`:

- Not `repeated-call`: a retry loop whose `try` body returns the call and whose last line
  calls it again (pudl `helpers.retry`), a call in a `try` body repeated after the `try`,
  calls on the two arms of an `if`, a nested closure mutating `nonlocal` state, a NumPy
  `Generator` PRNG draw, and consecutive `if` guards testing the same variable against
  disjoint literals.
- `repeated-call` and `repeated-mask`: the same call or mask computed twice in a row.
- No finding of any track points into a `.pyi` stub that declares the same functions.
- `--pytest-capture MANIFEST` reads a version 1 manifest (`junit.path` relative to the
  manifest directory, `junit.sha256` over its bytes) from an unrelated working directory,
  exits 0, and reports `pytest.revision` plus `pytest.cases`, each case with the exact JUnit
  `classname` and `name`. Neither pytest nor the project's modules run: the project's
  `conftest.py`, test module and a `pytest` on `PATH` each leave a sentinel when executed.

Usage: check_optimize_fixtures.py XPD
"""

# ruff: noqa: INP001, S603, S607, T201

import hashlib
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
CAPTURE_REVISION = "0123456789abcdef0123456789abcdef01234567"
CAPTURE_CLASSNAME = "tests.test_widgets.TestScale"
CAPTURE_NAME = "test_scale[2.5-unit pair]"
CAPTURE_JUNIT = f"""\
<?xml version="1.0" encoding="utf-8"?>
<testsuites name="pytest tests"><testsuite name="pytest" errors="0" failures="0" skipped="0" \
tests="1" time="0.250"><testcase classname="{CAPTURE_CLASSNAME}" name="{CAPTURE_NAME}" \
time="0.125" /></testsuite></testsuites>
"""
SENTINEL = """\
from pathlib import Path

Path(__file__).with_name("executed-" + Path(__file__).stem).write_text("ran")
"""
CAPTURE_PROJECT = {
    "tests/conftest.py": SENTINEL,
    "tests/test_widgets.py": SENTINEL
    + """

class TestScale:
    def test_scale(self):
        assert 2.5 * 2 == 5.0
""",
}
FAKE_PYTEST = """\
#!/bin/sh
touch "$(dirname "$0")/executed-pytest"
exit 3
"""
TRACKS = [["optimize"], ["enhance", "untangle"], ["enhance", "harden"], ["enhance", "discover"]]


def findings(xpd: str, project: Path, track: list[str]) -> list[dict]:
    result = subprocess.run(
        [xpd, *track, ".", "--format", "json", "--limit", "0"],
        cwd=project,
        check=False,
        capture_output=True,
        text=True,
    )
    data = json.loads(result.stdout)
    return data["findings"] + data.get("advice", [])


def commit_all(project: Path) -> None:
    for args in [["init", "-q"], ["add", "-A"], ["commit", "-q", "--no-gpg-sign", "-m", "x"]]:
        subprocess.run(
            ["git", "-c", "user.name=check", "-c", "user.email=check@example.invalid", *args],
            cwd=project,
            check=True,
            capture_output=True,
        )


def pytest_capture_errors(xpd: str, root: Path) -> list[str]:
    """Run `optimize --pytest-capture` on a valid minimal manifest from an unrelated cwd."""
    project, capture, elsewhere, bin_dir = (root / n for n in ["project", "capture", "cwd", "bin"])
    for name, text in CAPTURE_PROJECT.items():
        (project / name).parent.mkdir(parents=True, exist_ok=True)
        (project / name).write_text(text, encoding="utf-8")
    commit_all(project)
    (capture / "reports").mkdir(parents=True)
    junit = CAPTURE_JUNIT.encode()
    (capture / "reports" / "run.xml").write_bytes(junit)
    manifest = capture / "manifest.json"
    manifest.write_text(
        json.dumps(
            {
                "version": 1,
                "revision": CAPTURE_REVISION,
                "mode": "serial",
                "junit": {"path": "reports/run.xml", "sha256": hashlib.sha256(junit).hexdigest()},
            }
        ),
        encoding="utf-8",
    )
    elsewhere.mkdir()
    bin_dir.mkdir()
    (bin_dir / "pytest").write_text(FAKE_PYTEST, encoding="utf-8")
    (bin_dir / "pytest").chmod(0o755)
    result = subprocess.run(
        [xpd, "optimize", str(project), "--pytest-capture", str(manifest), "--format", "json"],
        cwd=elsewhere,
        env={**os.environ, "PATH": f"{bin_dir}{os.pathsep}{os.environ.get('PATH', '')}"},
        check=False,
        capture_output=True,
        text=True,
    )
    errors = [
        f"pytest-capture: {path.relative_to(root)} exists, so pytest or the project ran"
        for path in sorted(root.rglob("executed-*"))
    ]
    if result.returncode != 0:
        first = next((line for line in result.stderr.splitlines() if line.strip()), "")
        return [
            *errors,
            f"pytest-capture: valid manifest rejected (exit {result.returncode}): {first}",
        ]
    report = json.loads(result.stdout).get("pytest")
    if not isinstance(report, dict):
        return [*errors, "pytest-capture: JSON report has no pytest object"]
    if report.get("revision") != CAPTURE_REVISION:
        errors.append(
            f"pytest-capture: revision {report.get('revision')!r} != {CAPTURE_REVISION!r}"
        )
    cases = [(c.get("classname"), c.get("name")) for c in report.get("cases") or []]
    if cases != [(CAPTURE_CLASSNAME, CAPTURE_NAME)]:
        errors.append(f"pytest-capture: cases {cases!r} != [{(CAPTURE_CLASSNAME, CAPTURE_NAME)!r}]")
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
    xpd = str(Path(sys.argv[1]).resolve())
    errors = []
    with tempfile.TemporaryDirectory(prefix="xpd-optimize-fixtures-") as tmp:
        project = Path(tmp) / "fixtures"
        project.mkdir()
        for name, text in FILES.items():
            (project / name).write_text(text, encoding="utf-8")
        commit_all(project)
        optimize = findings(xpd, project, ["optimize"])
        places = {(f["kind"], f["places"][0]["path"].removeprefix("./")) for f in optimize}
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
        for track in TRACKS:
            errors.extend(
                f"{' '.join(track)}: {f['kind']} points into the stub {place['path']}"
                for f in (optimize if track == ["optimize"] else findings(xpd, project, track))
                for place in f["places"]
                if place["path"].endswith(".pyi")
            )
        errors.extend(pytest_capture_errors(xpd, Path(tmp) / "capture-check"))
    for error in errors:
        print(f"optimize fixtures: {error}", file=sys.stderr)
    print(f"optimize fixtures: {len(errors)} failures")
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
