"""Fail when a check script can run git or xpd with the GIT_ variables of a hook.

Inside `git commit` or `git push`, git exports GIT_DIR and GIT_INDEX_FILE to the hooks. A
check that keeps them and runs `git init`, `git commit` or `xpd` in a temporary project acts on
the repository being committed instead: from a worktree, `git init` writes core.bare = true into
the shared config of /home/bsa/src/xpd, and fixture commits land on the committing branch. Every
script in `.github/scripts` and `tools` that runs a subprocess and builds a temporary project
(it uses `tempfile` or `git init`) must drop those variables, with `drop_git_environment()` or
the `isolated_env` of check_present_accuracy.py. A script that only reads the repository it
runs in, such as tools/comments.py, keeps them.

Usage: check_hook_isolation.py
"""

# ruff: noqa: INP001, T201

import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
GUARDS = ("drop_git_environment()", "isolated_env(")
TEMPORARY = ("tempfile", '"init"', "git init")


def main() -> int:
    scripts = sorted([*(ROOT / ".github/scripts").glob("*.py"), *(ROOT / "tools").glob("*.py")])
    errors = [
        f"{script.relative_to(ROOT)} builds a temporary project and never drops the GIT_ variables"
        for script in scripts
        if "subprocess" in (text := script.read_text(encoding="utf-8"))
        and any(marker in text for marker in TEMPORARY)
        and not any(guard in text for guard in GUARDS)
    ]
    for error in errors:
        print(f"hook isolation: {error}", file=sys.stderr)
    print(f"hook isolation: {len(scripts)} scripts, {len(errors)} failures")
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
