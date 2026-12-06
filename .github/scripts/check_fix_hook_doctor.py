"""Verify unified `xpd check` convergence, `--plan`/`--apply-plan`, legacy doctor, and CLI modes."""

# ruff: noqa: INP001, S603, T201

import json
import os
import pathlib
import re
import shutil
import subprocess
import sys
import tempfile

ROOT = pathlib.Path(__file__).resolve().parents[2]
ALLOWED_MODE_FLAGS = frozenset({"--fix", "--unsafe-fixes", "--plan", "--apply-plan", "--format"})


def drop_git_environment() -> None:
    """Drop every GIT_ variable exported inside git hooks."""
    for key in [key for key in os.environ if key.startswith("GIT_")]:
        del os.environ[key]


def run_cmd(
    cmd: list[str], cwd: pathlib.Path, env: dict[str, str], stdin: str | None = None
) -> subprocess.CompletedProcess:
    return subprocess.run(
        cmd, cwd=cwd, env=env, input=stdin, capture_output=True, text=True, check=False
    )


def check_cli_modes(binary: str, env: dict[str, str], errors: list[str]) -> None:
    help_text = run_cmd([binary, "check", "--help"], ROOT, env).stdout
    required_flags = (
        "--fix",
        "--unsafe-fixes",
        "--plan",
        "--apply-plan",
        "--strict-clean",
        "--audit",
    )
    errors.extend(
        f"`xpd check --help` missing `{flag}`" for flag in required_flags if flag not in help_text
    )
    declared_flags = set(re.findall(r"(?m)^\s+(?:-[a-zA-Z],\s+)?(--[a-z][a-z0-9-]*)\b", help_text))
    unexpected_mode_flags = sorted(
        flag
        for flag in declared_flags
        if any(tok in flag for tok in ("fix", "plan", "workspace", "tool", "format"))
        and flag not in ALLOWED_MODE_FLAGS
    )
    errors.extend(
        f"`xpd check --help` exposes forbidden fix/mode flag `{flag}`"
        for flag in unexpected_mode_flags
    )
    top_help = run_cmd([binary, "--help"], ROOT, env).stdout
    removed_cmds = ("fix", "audit", "doctor", "hook", "profile", "rules", "api")
    errors.extend(
        f"`xpd --help` still lists removed command `{cmd}`"
        for cmd in removed_cmds
        if any(line.startswith(f"  {cmd} ") for line in top_help.splitlines())
    )


def check_convergence_and_legacy_doctor(
    binary: str, env: dict[str, str], errors: list[str]
) -> None:
    with tempfile.TemporaryDirectory(prefix="xpd-check-gate-") as tmp:
        project = pathlib.Path(tmp)
        (project / "pyproject.toml").write_text(
            '[project]\nname = "sample"\nversion = "0.1.0"\n\n[tool.xpd.doctor]\nschema = 1\n',
            encoding="utf-8",
        )
        target = project / "bad.py"
        target.write_text(
            "import numpy as np\n\ndef f(x, y):\n    return np.alltrue(x) and bool(y)\n",
            encoding="utf-8",
        )
        res = run_cmd([binary, "check", str(target), "--fix", "--format", "json"], project, env)
        if res.returncode != 0:
            errors.append(f"`xpd check --fix` failed: rc={res.returncode} stderr={res.stderr!r}")
            return
        data = json.loads(res.stdout)
        if data.get("fixed", 0) < 1 or data.get("issues"):
            errors.append(f"`xpd check --fix` did not converge: {data}")
        audit = run_cmd(
            [binary, "check", str(target), "--strict-clean", "--format", "json"], project, env
        )
        if audit.returncode != 0:
            errors.append(
                f"`xpd check --strict-clean` failed on clean file: "
                f"rc={audit.returncode} out={audit.stdout!r}"
            )


def check_workspace_modes(binary: str, env: dict[str, str], errors: list[str]) -> None:
    with tempfile.TemporaryDirectory(prefix="xpd-ws-gate-") as tmp:
        project = pathlib.Path(tmp)
        (project / "pyproject.toml").write_text(
            '[project]\nname = "wsdemo"\nversion = "0.1.0"\n[tool.xpd]\nstyle = "strict"\n',
            encoding="utf-8",
        )
        ws_dir = project / "untangle_demo"
        shutil.copytree(ROOT / "samples" / "untangle", ws_dir)
        main_py = ws_dir / "main.py"
        orphan = ws_dir / "orphan_util.py"
        cycle_a = ws_dir / "cycle_a.py"
        cycle_b = ws_dir / "cycle_b.py"

        safe_res = run_cmd(
            [binary, "check", str(ws_dir), "--fix", "--format", "json"], project, env
        )
        if safe_res.returncode not in (0, 1):
            errors.append(
                f"safe workspace `--fix` failed: rc={safe_res.returncode} {safe_res.stderr!r}"
            )
            return
        if "ascending=True" in main_py.read_text(encoding="utf-8"):
            errors.append("`xpd check --fix` missed safe `untangle/default-argument`")
        if not orphan.exists() or "def unused_helper" not in main_py.read_text(encoding="utf-8"):
            errors.append("`xpd check --fix` applied unsafe fixes without `--unsafe-fixes`")

        unsafe_res = run_cmd(
            [binary, "check", str(ws_dir), "--fix", "--unsafe-fixes", "--format", "json"],
            project,
            env,
        )
        if unsafe_res.returncode not in (0, 1):
            errors.append(
                f"unsafe `--fix --unsafe-fixes` failed: "
                f"rc={unsafe_res.returncode} {unsafe_res.stderr!r}"
            )
            return
        if orphan.exists():
            errors.append("`xpd check --fix --unsafe-fixes` missed `untangle/orphaned-module`")
        has_tc = "TYPE_CHECKING" in cycle_a.read_text(
            encoding="utf-8"
        ) or "TYPE_CHECKING" in cycle_b.read_text(encoding="utf-8")
        if not has_tc:
            errors.append("`xpd check --fix --unsafe-fixes` did not break `untangle/import-cycle`")
        if "def unused_helper" in main_py.read_text(encoding="utf-8"):
            errors.append("`xpd check --fix --unsafe-fixes` missed `untangle/unreferenced`")
        remaining = json.loads(unsafe_res.stdout).get("issues")
        if remaining:
            errors.append(f"workspace `--fix --unsafe-fixes` left issues: {remaining}")


def check_plan_mode(binary: str, env: dict[str, str], errors: list[str]) -> None:
    with tempfile.TemporaryDirectory(prefix="xpd-plan-gate-") as tmp:
        project = pathlib.Path(tmp)
        (project / "pyproject.toml").write_text(
            '[project]\nname = "plandemo"\nversion = "0.1.0"\n',
            encoding="utf-8",
        )
        plan_file = project / "merge.py"
        plan_file.write_text(
            "import pandas as pd\n\n"
            "def join_frames(a: pd.DataFrame, b: pd.DataFrame) -> pd.DataFrame:\n"
            "    return pd.merge(a, b, on='k')\n",
            encoding="utf-8",
        )
        plan_res = run_cmd(
            [binary, "check", str(plan_file), "--plan", "--format", "json"], project, env
        )
        if plan_res.returncode != 0:
            errors.append(
                f"`xpd check --plan` failed: rc={plan_res.returncode} {plan_res.stderr!r}"
            )
            return
        plans = json.loads(plan_res.stdout).get("plans", [])
        if not plans:
            errors.append("`xpd check --plan` returned zero plans on `pd.merge` fixture")
            return
        first = plans[0]
        payload = json.dumps(
            {
                "answers": [
                    {
                        "plan_id": first["plan_id"],
                        "file_sha256": first["file_sha256"],
                        "params": first["candidates"][0],
                    }
                ]
            }
        )
        apply_res = run_cmd(
            [binary, "check", str(plan_file), "--apply-plan", "-", "--format", "json"],
            project,
            env,
            stdin=payload,
        )
        if apply_res.returncode != 0:
            errors.append(
                f"`xpd check --apply-plan -` failed: rc={apply_res.returncode} {apply_res.stderr!r}"
            )
            return
        applied = json.loads(apply_res.stdout)
        rewritten = plan_file.read_text(encoding="utf-8")
        if applied.get("applied", 0) < 1 or "validate=" not in rewritten:
            errors.append(f"`xpd check --apply-plan -` did not rewrite `pd.merge`: {applied}")


def check_zero_dead_zone(binary: str, env: dict[str, str], errors: list[str]) -> None:
    res = run_cmd([binary, "check", "samples", "--unsafe-fixes", "--format", "json"], ROOT, env)
    if res.returncode not in (0, 1):
        errors.append(f"`xpd check samples` failed: rc={res.returncode} {res.stderr!r}")
        return
    data = json.loads(res.stdout)
    dead = [
        f"{item['package']}/{item['rule']}@{item['file']}:{item['line']}"
        for item in data.get("issues", [])
        if item["package"] in ("optimize", "untangle")
        and item.get("fix") is None
        and item.get("fix_plan") is None
    ]
    if dead:
        errors.append(f"dead-zone findings in optimize/untangle ({len(dead)}): {dead[:5]}")
    opt_planned = [
        item
        for item in data.get("issues", [])
        if item["package"] == "optimize" and item.get("fix") is None and item.get("fix_plan")
    ]
    if opt_planned:
        plan_res = run_cmd(
            [binary, "check", "samples", "--plan", "--rule", "optimize", "--format", "json"],
            ROOT,
            env,
        )
        if plan_res.returncode != 0:
            errors.append(
                f"`xpd check samples --plan --rule optimize` failed: rc={plan_res.returncode}"
            )
            return
        emitted = json.loads(plan_res.stdout).get("total_plans", 0)
        if emitted < len(opt_planned):
            errors.append(
                f"`--plan --rule optimize` emitted {emitted} plans, expected >= {len(opt_planned)}"
            )


def main() -> int:
    drop_git_environment()
    default_xpd = (
        pathlib.Path(os.environ.get("CARGO_TARGET_DIR") or (ROOT / "target")) / "debug/xpd"
    )
    binary = str(pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else default_xpd).resolve())
    env = {**os.environ, "XPD_NO_CACHE": "1"}
    errors: list[str] = []
    check_cli_modes(binary, env, errors)
    check_convergence_and_legacy_doctor(binary, env, errors)
    check_workspace_modes(binary, env, errors)
    check_plan_mode(binary, env, errors)
    check_zero_dead_zone(binary, env, errors)
    for error in errors:
        print(f"check gate: {error}", file=sys.stderr)
    print(
        f"check gate: 3-mode + workspace/plan + legacy doctor + dead-zone, {len(errors)} failures"
    )
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
