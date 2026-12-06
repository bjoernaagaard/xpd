"""Fail when a check script can run git or xpd with the GIT_ variables of a hook.

Inside `git commit` or `git push`, git exports `GIT_DIR` and `GIT_INDEX_FILE` to hooks. Every
script in `.github/scripts` and `tools` that runs a subprocess and builds a temporary project
must call `drop_git_environment()` or `isolated_env(...)` (typically imported from `_gate_lib`).

Usage: check_hook_isolation.py
"""

# ruff: noqa: INP001, T201

import ast
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
GUARD_CALLS = frozenset({"drop_git_environment", "isolated_env"})


def _uses_subprocess(tree: ast.AST) -> bool:
    for node in ast.walk(tree):
        if isinstance(node, ast.Import) and any(alias.name == "subprocess" for alias in node.names):
            return True
        if isinstance(node, ast.ImportFrom) and node.module == "subprocess":
            return True
    return False


def _builds_temp_project(tree: ast.AST) -> bool:
    for node in ast.walk(tree):
        if isinstance(node, ast.Import) and any(alias.name == "tempfile" for alias in node.names):
            return True
        if isinstance(node, ast.ImportFrom) and node.module == "tempfile":
            return True
        if isinstance(node, ast.Constant) and node.value in {"init", "git init"}:
            return True
    return False


def _calls_guard(tree: ast.AST) -> bool:
    for node in ast.walk(tree):
        if not isinstance(node, ast.Call):
            continue
        func = node.func
        if isinstance(func, ast.Name) and func.id in GUARD_CALLS:
            return True
        if isinstance(func, ast.Attribute) and func.attr in GUARD_CALLS:
            return True
    return False


def main() -> int:
    scripts = sorted(
        script
        for script in [*(ROOT / ".github/scripts").glob("*.py"), *(ROOT / "tools").glob("*.py")]
        if script.name != "_gate_lib.py"
    )
    errors = []
    for script in scripts:
        tree = ast.parse(script.read_text(encoding="utf-8"), filename=str(script))
        if _uses_subprocess(tree) and _builds_temp_project(tree) and not _calls_guard(tree):
            errors.append(
                f"{script.relative_to(ROOT)} builds a temporary project and never calls "
                "drop_git_environment() or isolated_env()"
            )
    for error in errors:
        print(f"hook isolation: {error}", file=sys.stderr)
    print(f"hook isolation: {len(scripts)} scripts, {len(errors)} failures")
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
