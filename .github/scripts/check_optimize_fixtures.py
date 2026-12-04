"""Fail when `xpd optimize` repeats a call that control flow keeps apart, or misses a true one.

The check writes a throwaway Git project and reads `xpd optimize --format json`:

- Not `repeated-call`: a retry loop whose `try` body returns the call and whose last line
  calls it again (pudl `helpers.retry`), a call in a `try` body repeated after the `try`, and
  calls on the two arms of an `if`.
- `repeated-call` and `repeated-mask`: the same call or mask computed twice in a row.
- No finding of any track points into a `.pyi` stub that declares the same functions.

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

NOT_REPEATED = ["retry.py", "fallback.py", "branches.py"]
REPEATED = [("repeated-call", "repeat.py"), ("repeated-mask", "repeat.py")]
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
        project = Path(tmp)
        for name, text in FILES.items():
            (project / name).write_text(text, encoding="utf-8")
        for args in [["init", "-q"], ["add", "-A"], ["commit", "-q", "--no-gpg-sign", "-m", "x"]]:
            subprocess.run(
                ["git", "-c", "user.name=check", "-c", "user.email=check@example.invalid", *args],
                cwd=project,
                check=True,
                capture_output=True,
            )
        optimize = findings(xpd, project, ["optimize"])
        places = {(f["kind"], f["places"][0]["path"].removeprefix("./")) for f in optimize}
        errors.extend(
            f"{name}: reported as repeated-call, but control flow keeps the calls apart"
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
    for error in errors:
        print(f"optimize fixtures: {error}", file=sys.stderr)
    print(f"optimize fixtures: {len(errors)} failures")
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
