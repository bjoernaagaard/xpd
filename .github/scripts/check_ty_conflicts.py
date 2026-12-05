"""Find where the pinned ty works against an xpd rule, and fail on drift or conflict.

This script pairs with `check_rule_conflicts.py` and checks six invariants with `ty` and `xpd`
from PATH (or `--xpd`) against `xpd doctor --dump-spec`, across the five ty gate profiles
(Core, pure-python, scientific, pep723-script and legacy-baseline):

```text
python3 .github/scripts/check_ty_conflicts.py [--xpd <path>] [--python <venv>]
```

```text
parity    the generated [tool.ty] equals what `xpd doctor --apply` writes into a real fixture
config    the pinned ty accepts each profile's full [tool.ty] cleanly, file-level warnings included
catalog   every rule in core and overlay ty specs exists in `ty explain rule`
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
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

SAMPLES_PYTHON = Path("samples/python")
XPD = ["xpd"]
DIFF_BLOCK = re.compile(r"```diff[^\n]*\n(.*?)```", re.DOTALL)
DIAG_LINE = re.compile(r"^([^:]+)(?::\d+:\d+)?:\s+(error|warning)\[([^\]]+)\]\s+(.*)$")
TY_GATE_PROFILES: tuple[tuple[str, tuple[str, ...]], ...] = (
    ("core", ()),
    ("pure-python", ("pure-python",)),
    ("scientific", ("scientific",)),
    ("pep723-script", ("pep723-script",)),
    ("legacy-baseline", ("legacy-baseline",)),
)
SCRIPT_PROFILES = {"pep723-script"}
TY_ANALYSIS_KEYS = {
    "respect_type_ignore_comments": "respect-type-ignore-comments",
    "return_type_inference": "return-type-inference",
    "strict_generic_narrowing": "strict-generic-narrowing",
    "strict_equality_semantics": "strict-equality-semantics",
}
TY_PROJECT_MANAGER_KEYS = {
    "project_manager_project": "project",
    "project_manager_script": "script",
}
EMPTY_TY_BASELINE = '{\n  "version": 0,\n  "files": {}\n}\n'
PROFILE_PROJECT = (
    '[project]\nname = "ty-profile"\nversion = "0.1.0"\nrequires-python = ">=3.12"\n\n'
)
PROFILE_SOURCE = "value: int = 1\n"
SCRIPT_SOURCE = (
    '# /// script\n# requires-python = ">=3.12"\n# dependencies = []\n# ///\nvalue: int = 1\n'
)
APPLY_COOLDOWN = "\n[tool.uv.exclude-newer-package]\nty = false\n"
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


def run_command(
    command: list[str], cwd: Path, env: dict[str, str] | None = None
) -> subprocess.CompletedProcess[str]:
    """Run `command` in `cwd`, with `env` added to the environment, and return its process."""
    full_env = {**os.environ, **env} if env else None
    return subprocess.run(
        command, cwd=cwd, check=False, capture_output=True, text=True, env=full_env
    )


TY_SECTION_HEADERS = {
    "": "[tool.ty]",
    "analysis": "[tool.ty.analysis]",
    "environment": "[tool.ty.environment]",
    "project-manager": "[tool.ty.project-manager]",
    "rules": "[tool.ty.rules]",
    "src": "[tool.ty.src]",
    "terminal": "[tool.ty.terminal]",
}


def dump_spec(overlays: list[str] | tuple[str, ...] | None = None) -> dict:
    """Return the composed doctor spec JSON from the active `xpd` binary."""
    cmd = [*XPD, "doctor", "--dump-spec"]
    if overlays:
        cmd += ["--overlay", ",".join(overlays)]
    done = run_command(cmd, Path.cwd())
    if done.returncode != 0:
        raise RuntimeError(f"`{' '.join(cmd)}` failed: {done.stderr}")
    return json.loads(done.stdout)


def ty_tables(ty_spec: dict) -> dict[str, dict[str, object]]:
    """Return the spec's effective `[tool.ty]` keys grouped by table, `""` for `[tool.ty]` itself.

    Every optional setting the spec leaves `null` stays absent, so the tables match what
    `xpd doctor --apply` writes rather than spelling out ty's defaults.
    """
    tables: dict[str, dict[str, object]] = defaultdict(dict)
    if ty_spec.get("baseline") is not None:
        tables[""]["baseline"] = ty_spec["baseline"]
    tables["terminal"]["error-on-warning"] = ty_spec["error_on_warning"]
    for spec_key, toml_key in TY_ANALYSIS_KEYS.items():
        if ty_spec.get(spec_key) is not None:
            tables["analysis"][toml_key] = ty_spec[spec_key]
    for spec_key, toml_key in TY_PROJECT_MANAGER_KEYS.items():
        if ty_spec.get(spec_key) is not None:
            tables["project-manager"][toml_key] = ty_spec[spec_key]
    for rule, level in ty_spec.get("rules", {}).items():
        tables["rules"][rule] = level
    return tables


def ty_config_toml(spec: dict) -> str:
    """Return a pyproject.toml carrying strict xpd and the spec's full effective `[tool.ty]`."""
    ty_spec = spec["ty"]
    tables = ty_tables(ty_spec)
    lines = ['[tool.xpd]\nstyle = "strict"\n']
    for name in sorted(tables):
        lines.append(TY_SECTION_HEADERS[name])
        for key, value in sorted(tables[name].items()):
            lines.append(f"{key} = {json.dumps(value)}")
        lines.append("")
    for override in ty_spec.get("overrides", []):
        lines.append("[[tool.ty.overrides]]")
        lines.append(f"include = {json.dumps(override['include'])}")
        rules_inline = ", ".join(
            f"{json.dumps(k)} = {json.dumps(v)}" for k, v in sorted(override["rules"].items())
        )
        lines.append(f"rules = {{ {rules_inline} }}")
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


def isolated_env(root: Path) -> dict[str, str]:
    """Return environment overrides that hide the user's uv and xpd config behind an empty dir."""
    return {"XDG_CONFIG_HOME": str(root / "empty-xdg")}


def applied_ty_profile(
    root: Path, profile: str, overlays: tuple[str, ...]
) -> tuple[dict, list[str], str]:
    """Return `(tool.ty, overlays, error)` that `xpd doctor --apply` writes into a fresh fixture."""
    folder = root / f"applied-{profile}"
    folder.mkdir(parents=True, exist_ok=True)
    run_command(["git", "init", "-q"], folder)
    if profile in SCRIPT_PROFILES:
        (folder / "pyproject.toml").write_text(APPLY_COOLDOWN.lstrip(), encoding="utf-8")
        (folder / "tool.py").write_text(SCRIPT_SOURCE, encoding="utf-8")
    else:
        (folder / "pyproject.toml").write_text(PROFILE_PROJECT + APPLY_COOLDOWN, encoding="utf-8")
        package = folder / "src" / "ty_profile"
        package.mkdir(parents=True, exist_ok=True)
        (package / "__init__.py").write_text("", encoding="utf-8")
    if profile == "legacy-baseline":
        (folder / "ty-baseline.json").write_text(EMPTY_TY_BASELINE, encoding="utf-8")
    cmd = [*XPD, "doctor", "--apply", "--format", "json"]
    if overlays:
        cmd += ["--overlay", ",".join(overlays)]
    done = run_command(cmd, folder, isolated_env(root))
    report = json.loads(done.stdout) if done.stdout.strip().startswith("{") else {}
    if done.returncode != 0 or report.get("stage") != "completed":
        reason = report.get("error") or done.stderr.strip()
        return {}, [], f"xpd doctor --apply failed for ty profile `{profile}`: {reason}"
    with (folder / "pyproject.toml").open("rb") as handle:
        applied = tomllib.load(handle).get("tool", {}).get("ty", {})
    return applied, list(report.get("overlays", overlays)), ""


def ty_table_diff(generated: dict, applied: dict) -> list[str]:
    """Return the dotted `tool.ty` keys whose generated and applied values differ."""
    keys = sorted(set(generated) | set(applied))
    found: list[str] = []
    for key in keys:
        left, right = generated.get(key), applied.get(key)
        if isinstance(left, dict) and isinstance(right, dict):
            found += [f"{key}.{sub}" for sub in ty_table_diff(left, right)]
        elif left != right:
            found.append(f"{key} (generated {json.dumps(left)}, applied {json.dumps(right)})")
    return found


def profile_config(root: Path, profile: str, overlays: tuple[str, ...]) -> tuple[str, list[str]]:
    """Return the profile's generated config and its structural parity errors against `--apply`."""
    applied, applied_overlays, failure = applied_ty_profile(root, profile, overlays)
    if failure:
        return ty_config_toml(dump_spec(overlays)), [failure]
    config = ty_config_toml(dump_spec(applied_overlays))
    generated = tomllib.loads(config)["tool"]["ty"]
    errors: list[str] = []
    for diff in ty_table_diff(generated, applied):
        errors.append(
            f"ty profile `{profile}` generated [tool.ty] differs from `xpd doctor --apply`: {diff}"
        )
    return config, errors


def profile_configs(root: Path) -> tuple[dict[str, str], list[str], set[str]]:
    """Return every gate profile's config, the parity errors, and the profiles compared."""

    def compare(item: tuple[str, tuple[str, ...]]) -> tuple[str, str, list[str]]:
        profile, overlays = item
        return (profile, *profile_config(root, profile, overlays))

    with ThreadPoolExecutor() as pool:
        results = list(pool.map(compare, TY_GATE_PROFILES))
    configs: dict[str, str] = {}
    errors: list[str] = []
    for profile, config, found in results:
        configs[profile] = config
        errors += found
    return configs, errors, set(configs)


def ty_profile_rejections(
    root: Path, profile: str, config: str, *, script: bool, sync: bool = True
) -> tuple[int, list[tuple[str, str, str, str]]]:
    """Run ty on a profile-appropriate project for `config` and return its exit and diagnostics.

    A package profile gets a minimal `[project]` and, with `sync`, a synced empty `.venv`, so
    ty's `project-manager.project = "uv"` resolves; a script profile stays tool-only with a
    `# /// script` file. A configured baseline gets a valid empty ty baseline. File-level
    diagnostics count like positioned ones.
    """
    folder = root / f"profile-{profile}"
    folder.mkdir(parents=True, exist_ok=True)
    pyproject = config if script else PROFILE_PROJECT + config
    (folder / "pyproject.toml").write_text(pyproject, encoding="utf-8")
    (folder / "check.py").write_text(SCRIPT_SOURCE if script else PROFILE_SOURCE, encoding="utf-8")
    baseline = tomllib.loads(config)["tool"]["ty"].get("baseline")
    if baseline:
        (folder / baseline).write_text(EMPTY_TY_BASELINE, encoding="utf-8")
    if sync and not script:
        run_command(["uv", "sync", "--quiet"], folder, isolated_env(root))
    return ty_diagnostics(folder, ["check.py"])


def check_profile_config(root: Path, configs: dict[str, str]) -> tuple[list[str], set[str]]:
    """Verify the pinned ty accepts each profile's full `[tool.ty]` with zero diagnostics.

    A file-level warning such as `warning[project-manager]` fails the profile even at exit 0.
    """

    def reject(item: tuple[str, str]) -> tuple[str, int, list[tuple[str, str, str, str]]]:
        profile, config = item
        script = profile in SCRIPT_PROFILES
        return (profile, *ty_profile_rejections(root, profile, config, script=script))

    with ThreadPoolExecutor() as pool:
        results = list(pool.map(reject, configs.items()))
    errors: list[str] = []
    for profile, code, diags in results:
        if code != 0 or diags:
            errors.append(f"ty profile `{profile}` [tool.ty] rejected by ty (exit {code}): {diags}")
    return errors, {profile for profile, _, _ in results}


def check_profile_negative_control(root: Path, configs: dict[str, str]) -> list[str]:
    """Fail unless Core's `project = "uv"` config in a never-synced package project is rejected.

    With no uv environment ty reports only the file-level `pyproject.toml: warning[project-manager]`
    at exit 0, so this proves the gate still parses and fails diagnostics without a position.
    """
    code, diags = ty_profile_rejections(
        root, "negative-control", configs["core"], script=False, sync=False
    )
    if any(rule == "project-manager" and sev == "warning" for _, sev, rule, _ in diags):
        return []
    message = "ty profile negative control missed file-level warning[project-manager]"
    return [f"{message} (exit {code}): {diags}"]


def check_catalog_sync(root: Path) -> tuple[list[str], set[str]]:
    """Verify every rule referenced in core and overlay ty specs exists in `ty explain rule`."""
    done = run_command(["ty", "explain", "rule", "--output-format", "json"], root)
    if done.returncode != 0:
        return [f"ty explain rule failed: {done.stderr.strip()}"], set()
    installed = {rule["name"] for rule in json.loads(done.stdout)}
    errors: list[str] = []
    covered: set[str] = set()
    for profile, overlays in TY_GATE_PROFILES:
        spec = dump_spec(overlays)
        covered.add(profile)
        for name in sorted(spec["ty"]["rules"]):
            if name not in installed:
                errors.append(f"doctor ty spec ({profile}) lists unknown rule `{name}`")
        for ov in spec["ty"].get("overrides", []):
            for name in sorted(ov.get("rules", {})):
                if name not in installed:
                    errors.append(f"doctor ty override ({profile}) lists unknown rule `{name}`")
    return errors, covered


def check_profile_coverage(check: str, covered: set[str]) -> list[str]:
    """Fail when a profile check skipped any ty gate profile."""
    missing = sorted({profile for profile, _ in TY_GATE_PROFILES} - covered)
    return [f"ty profile coverage: `{check}` skipped profiles {missing}"] if missing else []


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
    errors: list[str] = []
    for (file, ty_rule), count in sorted(found.items()):
        if count > seen[file, ty_rule] and ty_rule not in FRAGMENT:
            xpd_rule = names.get(file, file)
            errors.append(f"ty {ty_rule} fires on recommended code of {xpd_rule}")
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
    rules = json.loads(
        run_command([*XPD, "rules", "--builtin", "--format", "json"], Path.cwd()).stdout
    )
    with tempfile.TemporaryDirectory() as scratch:
        root = Path(scratch).resolve()
        (root / "empty-xdg").mkdir()
        configs, parity_errors, parity_covered = profile_configs(root)
        config_errors, config_covered = check_profile_config(root, configs)
        catalog_errors, catalog_covered = check_catalog_sync(root)
        config = configs["core"]
        errors = [
            *check_profile_coverage("parity", parity_covered),
            *check_profile_coverage("config", config_covered),
            *check_profile_coverage("catalog", catalog_covered),
            *parity_errors,
            *config_errors,
            *check_profile_negative_control(root, configs),
            *catalog_errors,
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
