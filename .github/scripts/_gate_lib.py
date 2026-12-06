"""Shared subprocess, git-hook isolation, and fixture helpers for `.github/scripts/check_*.py`."""

# ruff: noqa: INP001, S603, S607

import os
import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
DIFF_BLOCK = re.compile(r"```diff[^\n]*\n(.*?)```", re.DOTALL)


def drop_git_environment() -> None:
    """Drop every `GIT_*` variable exported inside git commit or push hooks."""
    for key in [key for key in os.environ if key.startswith("GIT_")]:
        del os.environ[key]


def isolated_env(root: Path, *, extra: dict[str, str] | None = None) -> dict[str, str]:
    """Return a hook-safe environment with `GIT_*` stripped and `XDG_CONFIG_HOME` isolated."""
    env = {k: v for k, v in os.environ.items() if not k.startswith("GIT_")}
    xdg = root / "empty-xdg"
    xdg.mkdir(parents=True, exist_ok=True)
    env["XDG_CONFIG_HOME"] = str(xdg)
    if extra:
        env.update(extra)
    return env


def git(repo: Path, *args: str) -> None:
    """Run a non-interactive git command inside a temporary fixture repository."""
    subprocess.run(
        ["git", "-c", "user.name=check", "-c", "user.email=check@example.invalid", *args],
        cwd=repo,
        check=True,
        capture_output=True,
    )


def write(path: Path, text: str) -> None:
    """Create parent directories and write UTF-8 text to `path`."""
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text, encoding="utf-8")


def diff_sides(doc: str) -> tuple[str, str]:
    """Return the code before and after every fenced `diff` block in a rule page."""
    before: list[str] = []
    after: list[str] = []
    for block in DIFF_BLOCK.findall(doc):
        for line in block.splitlines():
            if not line.startswith("+"):
                before.append(line[1:])
            if not line.startswith("-"):
                after.append(line[1:])
        before.append("")
        after.append("")
    return "\n".join(before), "\n".join(after)
