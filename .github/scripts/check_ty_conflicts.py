"""Find where the pinned ty works against an xpd rule, and fail on drift or conflict.

This script pairs with `check_rule_conflicts.py` and checks five invariants with `ty` and `xpd`
from PATH (or `--xpd`) against `src/doctor/profile.toml` and `src/doctor/decisions.jsonl`:

```text
python3 .github/scripts/check_ty_conflicts.py [--xpd <path>] [--python <venv>]
```

```text
config    the pinned ty accepts the profile's [ty.rules] and [ty.settings] cleanly
catalog   every rule of `ty explain rule` matches a `kind = "rule"` record in decisions.jsonl
page      ty reports a new error on the code an xpd rule page recommends, and not on its old code
fix       xpd check --fix --unsafe-fixes on samples/python/ introduces a new ty error
contract  the typed NumPy, pandas and SciPy scalar idioms pass both ty check and xpd check
```
"""

# ruff: noqa: INP001, PERF401, S603

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
from collections import Counter, defaultdict
from pathlib import Path

SAMPLES_PYTHON = Path("samples/python")
PROFILE = Path("src/doctor/profile.toml")
DECISIONS = Path("src/doctor/decisions.jsonl")
XPD = ["xpd"]
DIFF_BLOCK = re.compile(r"```diff[^\n]*\n(.*?)```", re.DOTALL)
DIAG_LINE = re.compile(r"^([^:]+):\d+:\d+:\s+(error|warning)\[([^\]]+)\]\s+(.*)$")
FRAGMENT = {
    "import-not-found",
    "invalid-syntax",
    "missing-direct-dependency",
    "unresolved-import",
    "unresolved-reference",
}

CONTRACT_STUBS: dict[str, str] = {
    "numpy/__init__.pyi": """from typing import Any, Generic, TypeVar

_DTypeT = TypeVar("_DTypeT", bound=generic)
_NBitT = TypeVar("_NBitT")

class generic:
    def item(self) -> Any: ...

class number(generic): ...
class inexact(number): ...

class floating(inexact, Generic[_NBitT]):
    def item(self) -> float: ...
    def __float__(self) -> float: ...
    def __mul__(self, other: object) -> floating[Any]: ...
    def __rmul__(self, other: object) -> floating[Any]: ...
    def __truediv__(self, other: object) -> floating[Any]: ...
    def __add__(self, other: object) -> floating[Any]: ...

class float64(floating[Any], float):
    def item(self) -> float: ...

class ndarray(Generic[_DTypeT]):
    def __getitem__(self, index: Any) -> Any: ...
    def mean(self) -> Any: ...
    def std(self) -> Any: ...

def mean(a: ndarray[Any]) -> floating[Any]: ...
def vdot(a: ndarray[Any], b: ndarray[Any]) -> floating[Any]: ...
def sqrt(x: Any) -> Any: ...
def exp(x: Any) -> Any: ...
""",
    "numpy/typing/__init__.pyi": """from typing import TypeAlias, TypeVar
from numpy import generic, ndarray

_DTypeT = TypeVar("_DTypeT", bound=generic)
NDArray: TypeAlias = ndarray[_DTypeT]
""",
    "pandas/__init__.pyi": """from typing import Any, Generic, TypeVar
from numpy import floating

_T = TypeVar("_T")
Scalar = str | bytes | complex | float | floating[Any]

class Series(Generic[_T]):
    def mean(self) -> float: ...
    def std(self) -> float: ...
    def sem(self) -> Scalar: ...
    def skew(self) -> Scalar: ...
    def kurt(self) -> Scalar: ...
""",
}

CONTRACT_SOURCE = '''"""Typed NumPy, pandas, and SciPy idioms that both ty and xpd must accept."""

from typing import Any
import numpy as np
from numpy.typing import NDArray
import pandas as pd


def dot_return(scale: float, sigmas: NDArray[np.float64], dw: NDArray[np.float64]) -> float:
    return float(scale * np.vdot(sigmas, dw))


def dot_item(scale: float, sigmas: NDArray[np.float64], dw: NDArray[np.float64]) -> float:
    return scale * np.vdot(sigmas, dw).item()


def dot_ratio_return(a: NDArray[np.float64], denom: float) -> float:
    return float(np.vdot(a, a) / denom)


def dot_ratio_assignment(a: NDArray[np.float64], denom: float) -> float:
    ratio: float = float(np.vdot(a, a) / denom)
    return ratio


def floating_assignment(a: NDArray[np.floating[Any]]) -> float:
    avg: float = float(np.mean(a))
    return avg


def subscript_assignment(a: NDArray[np.float64]) -> float:
    first: float = float(a[0])
    return first


def series_scalar_narrowing(s: pd.Series[float]) -> float:
    raw = s.sem()
    if not isinstance(raw, (int, float, np.floating)):
        raise TypeError("Expected real scalar from Series.sem()")
    return float(raw)


def series_std_assignment(s: pd.Series[float]) -> float:
    spread: float = float(s.std())
    return spread


def untyped_return(val: Any, term: float) -> float:
    return float(val / term)
'''


def run_command(command: list[str], cwd: Path) -> subprocess.CompletedProcess[str]:
    """Run `command` in `cwd` and return its completed process."""
    return subprocess.run(command, cwd=cwd, check=False, capture_output=True, text=True)


TY_SECTION_HEADERS = {
    "": "[tool.ty]",
    "analysis": "[tool.ty.analysis]",
    "environment": "[tool.ty.environment]",
    "project-manager": "[tool.ty.project-manager]",
    "rules": "[tool.ty.rules]",
    "src": "[tool.ty.src]",
    "terminal": "[tool.ty.terminal]",
}


def ty_config_toml() -> str:
    """Return a pyproject.toml carrying strict xpd and the profile's ty rules and settings."""
    ty_profile = tomllib.loads(PROFILE.read_text(encoding="utf-8"))["ty"]
    tables: dict[str, dict[str, object]] = defaultdict(dict)
    for rule, level in ty_profile.get("rules", {}).items():
        tables["rules"][rule] = level
    for section, values in ty_profile.get("settings", {}).items():
        if isinstance(values, dict):
            for key, value in values.items():
                tables[section][key] = value
        else:
            tables[""][section] = values
    lines = ['[tool.xpd]\nstyle = "strict"\n']
    for name in sorted(tables):
        lines.append(TY_SECTION_HEADERS[name])
        for key, value in sorted(tables[name].items()):
            lines.append(f"{key} = {json.dumps(value)}")
        lines.append("")
    return "\n".join(lines)


def ty_diagnostics(
    folder: Path,
    targets: list[str],
    *,
    python_env: Path | None = None,
    extra_search_path: Path | None = None,
) -> tuple[int, list[tuple[str, str, str, str]]]:
    """Run `ty check` in `folder` and return `(returncode, [(file, sev, rule, msg), ...])`."""
    cmd = ["ty", "check", "--output-format", "concise"]
    if python_env is not None:
        cmd += ["--python", str(python_env)]
    if extra_search_path is not None:
        cmd += ["--extra-search-path", str(extra_search_path)]
    cmd += targets
    done = run_command(cmd, folder)
    found: list[tuple[str, str, str, str]] = []
    for line in (done.stdout + "\n" + done.stderr).splitlines():
        match = DIAG_LINE.match(line.strip())
        if match:
            found.append((match.group(1), match.group(2), match.group(3), match.group(4)))
    return done.returncode, found


def check_profile_config(root: Path, config: str) -> list[str]:
    """Verify that the pinned ty accepts the profile's `[tool.ty]` settings without diagnostics."""
    folder = root / "profile-config"
    folder.mkdir(parents=True, exist_ok=True)
    (folder / "pyproject.toml").write_text(config, encoding="utf-8")
    (folder / "check.py").write_text("value: int = 1\n", encoding="utf-8")
    code, diags = ty_diagnostics(folder, ["check.py"])
    if code == 0 and not diags:
        return []
    return [f"profile [tool.ty] rejected by ty (exit {code}): {diags}"]


def ty_stances() -> dict[tuple[str, str], str]:
    """Return every `(ty_rule, xpd_rule) -> stance` recorded in `decisions.jsonl`."""
    recorded: dict[tuple[str, str], str] = {}
    for line in DECISIONS.read_text(encoding="utf-8").splitlines():
        record = json.loads(line)
        if record["tool"] == "ty":
            for rule, stance in record.get("xpd", {}).items():
                recorded[record["id"], rule] = stance
    return recorded


def check_catalog_sync(root: Path, known_xpd: set[str]) -> list[str]:
    """Verify `decisions.jsonl` matches `ty explain rule` and every ty xpd stance is valid."""
    done = run_command(["ty", "explain", "rule", "--output-format", "json"], root)
    if done.returncode != 0:
        return [f"ty explain rule failed: {done.stderr.strip()}"]
    installed = {rule["name"]: rule["default_level"] for rule in json.loads(done.stdout)}
    catalog = {}
    for line in DECISIONS.read_text(encoding="utf-8").splitlines():
        record = json.loads(line)
        if record["tool"] == "ty" and record["surface"] == "rules" and record["kind"] == "rule":
            catalog[record["id"]] = record.get("default")
    errors: list[str] = []
    for name in sorted(set(installed) - set(catalog)):
        errors.append(f"ty rule {name} is missing from {DECISIONS}")
    for name in sorted(set(catalog) - set(installed)):
        errors.append(f"{DECISIONS} lists ty rule {name}, which installed ty lacks")
    for name in sorted(set(installed) & set(catalog)):
        if installed[name] != catalog[name]:
            got, want = installed[name], catalog[name]
            errors.append(f"ty rule {name} default is {got}, but {DECISIONS} records {want}")
    for ty_rule, xpd_rule in sorted(ty_stances()):
        if xpd_rule not in known_xpd:
            errors.append(f"ty {ty_rule} names {xpd_rule}, which is no xpd rule")
    return errors


def diff_sides(doc: str) -> tuple[str, str]:
    """Return the code before and after every diff block of a rule page."""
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


def check_pages(root: Path, config: str, rules: list[dict[str, str]]) -> list[str]:
    """Fail if an xpd rule page's recommended code introduces a new unstanced ty error."""
    old_dir = root / "pages-old"
    new_dir = root / "pages-new"
    old_dir.mkdir(parents=True, exist_ok=True)
    new_dir.mkdir(parents=True, exist_ok=True)
    (old_dir / "pyproject.toml").write_text(config, encoding="utf-8")
    (new_dir / "pyproject.toml").write_text(config, encoding="utf-8")
    names: dict[str, str] = {}
    for rule in rules:
        old, new = diff_sides(rule["doc"])
        if new.strip():
            file = f"{rule['package']}__{rule['rule']}.py".replace("-", "_")
            names[file] = f"{rule['package']}/{rule['rule']}"
            (old_dir / file).write_text(old, encoding="utf-8")
            (new_dir / file).write_text(new, encoding="utf-8")
    _, old_diags = ty_diagnostics(old_dir, ["."])
    _, new_diags = ty_diagnostics(new_dir, ["."])
    seen = Counter((f, rule) for f, sev, rule, _ in old_diags if sev == "error")
    found = Counter((f, rule) for f, sev, rule, _ in new_diags if sev == "error")
    recorded = ty_stances()
    errors: list[str] = []
    for (file, ty_rule), count in sorted(found.items()):
        if count > seen[file, ty_rule] and ty_rule not in FRAGMENT:
            xpd_rule = names.get(file, file)
            if (ty_rule, xpd_rule) not in recorded:
                errors.append(
                    f"ty {ty_rule} fires on recommended code of {xpd_rule} and has no stance"
                )
    return errors


def check_python_fixes(root: Path, config: str) -> list[str]:
    """Fail if `xpd check --fix --unsafe-fixes` on `samples/python/` adds a new ty error."""
    before = root / "fixes-before"
    after = root / "fixes-after"
    for folder in (before, after):
        shutil.copytree(SAMPLES_PYTHON, folder / "python")
        (folder / "pyproject.toml").write_text(config, encoding="utf-8")
    run_command([*XPD, "check", "python", "--fix", "--unsafe-fixes"], after)
    _, before_diags = ty_diagnostics(before, ["python"])
    _, after_diags = ty_diagnostics(after, ["python"])
    before_counts = Counter((f, rule) for f, sev, rule, _ in before_diags if sev == "error")
    after_counts = Counter((f, rule) for f, sev, rule, _ in after_diags if sev == "error")
    errors: list[str] = []
    for (file, ty_rule), count in sorted(after_counts.items()):
        if count > before_counts[file, ty_rule] and ty_rule not in FRAGMENT:
            errors.append(f"xpd --fix --unsafe-fixes introduced ty {ty_rule} in {file}")
    return errors


def check_contract(root: Path, config: str, python_env: Path | None) -> list[str]:
    """Verify the typed NumPy/pandas/SciPy contract passes both `ty check` and `xpd check`."""
    folder = root / "contract"
    folder.mkdir(parents=True, exist_ok=True)
    (folder / "pyproject.toml").write_text(config, encoding="utf-8")
    contract_file = folder / "ty_contract.py"
    contract_file.write_text(CONTRACT_SOURCE, encoding="utf-8")
    stubs_dir: Path | None = None
    if python_env is None:
        stubs_dir = folder / "stubs"
        for rel, text in CONTRACT_STUBS.items():
            stub_path = stubs_dir / rel
            stub_path.parent.mkdir(parents=True, exist_ok=True)
            stub_path.write_text(text, encoding="utf-8")
    errors: list[str] = []
    code, diags = ty_diagnostics(
        folder,
        ["ty_contract.py"],
        python_env=python_env,
        extra_search_path=stubs_dir,
    )
    ty_errors = [d for d in diags if d[1] == "error"]
    if code != 0 or ty_errors:
        for file, sev, rule, msg in ty_errors:
            errors.append(f"contract failed ty: {file} {sev}[{rule}] {msg}")
        if not ty_errors:
            errors.append(f"contract failed ty with exit {code}")
    xpd_done = run_command([*XPD, "check", "ty_contract.py", "--format", "json"], folder)
    report = json.loads(xpd_done.stdout) if xpd_done.stdout.strip() else {}
    issues = report.get("issues", []) if isinstance(report, dict) else report
    for issue in issues:
        loc = f"L{issue['line']} {issue['package']}/{issue['rule']}"
        errors.append(f"contract failed xpd: {loc}: {issue['message']}")
    return errors


def drop_git_environment() -> None:
    """Drop every GIT_ variable, which a hook inside `git commit` or `git push` exports.

    With them set, the `git` and `xpd` runs of this check, even in temporary projects, would act
    on the repository being committed: from a worktree `git init` writes core.bare = true into
    its shared config.
    """
    for key in [key for key in os.environ if key.startswith("GIT_")]:
        del os.environ[key]


def main() -> None:
    """Run all ty-versus-xpd checks and exit 1 on any failure."""
    drop_git_environment()
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--xpd", type=Path, help="the xpd to run, in place of the one on PATH")
    parser.add_argument(
        "--python",
        type=Path,
        help="optional Python environment with real numpy/pandas-stubs for the contract check",
    )
    args = parser.parse_args()
    if args.xpd:
        XPD[:] = [str(args.xpd.resolve())]
    config = ty_config_toml()
    rules = json.loads(
        run_command([*XPD, "rules", "--builtin", "--format", "json"], Path.cwd()).stdout
    )
    known_xpd = {f"{rule['package']}/{rule['rule']}" for rule in rules}
    with tempfile.TemporaryDirectory() as scratch:
        root = Path(scratch).resolve()
        errors = [
            *check_profile_config(root, config),
            *check_catalog_sync(root, known_xpd),
            *check_pages(root, config, rules),
            *check_python_fixes(root, config),
            *check_contract(root, config, args.python),
        ]
    for error in errors:
        sys.stdout.write(f"FAIL {error}\n")
    sys.stdout.write(f"ty conflict gate: {len(errors)} failures\n")
    sys.exit(1 if errors else 0)


if __name__ == "__main__":
    main()
