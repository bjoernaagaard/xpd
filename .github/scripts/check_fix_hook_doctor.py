"""Verify `xpd fix` convergence, `xpd hook` latency/exit parity, and `xpd doctor` rule parity."""

import json
import os
import pathlib
import subprocess
import sys
import tempfile
import time
import tomllib

ROOT = pathlib.Path(__file__).resolve().parents[2]
HOOK_LATENCY_BUDGET_SECONDS = 1.0


def tool_env() -> dict[str, str]:
    env = os.environ.copy()
    proc = subprocess.run(
        ["mise", "bin-paths"],
        cwd=ROOT,
        capture_output=True,
        text=True,
        timeout=10.0,
        check=False,
    )
    if proc.returncode == 0 and proc.stdout.strip():
        extra = [line.strip() for line in proc.stdout.splitlines() if line.strip()]
        env["PATH"] = os.pathsep.join([*extra, env.get("PATH", "")])
    return env


def run_cmd(
    args: list[str],
    cwd: pathlib.Path,
    env: dict[str, str],
    stdin: str | None = None,
) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        args,
        cwd=cwd,
        env=env,
        input=stdin,
        capture_output=True,
        text=True,
        timeout=30.0,
        check=False,
    )


def check_fix(binary: str, env: dict[str, str], errors: list[str]) -> None:
    with tempfile.TemporaryDirectory(prefix="xpd-fix-gate-") as tmp:
        root = pathlib.Path(tmp)
        (root / "pyproject.toml").write_text(
            '[project]\nname = "demo"\nversion = "0.1.0"\nrequires-python = ">=3.13"\n',
            encoding="utf-8",
        )
        dirty = root / "dirty.py"
        original = (
            "import os\n"
            "import sys\n"
            "import pandas as pd\n\n"
            "def chart(df: pd.DataFrame):\n"
            "    return df.plot(kind='bar', x='team', y='score')\n"
        )
        dirty.write_text(original, encoding="utf-8")

        pass1 = run_cmd([binary, "fix", "--format", "json", str(dirty)], cwd=root, env=env)
        if pass1.returncode not in (0, 1):
            errors.append(f"`xpd fix` pass 1 failed with exit {pass1.returncode}: {pass1.stderr}")
            return
        try:
            report1 = json.loads(pass1.stdout)
        except json.JSONDecodeError as exc:
            errors.append(f"`xpd fix` pass 1 emitted invalid JSON: {exc}; stdout={pass1.stdout!r}")
            return

        step_tools = [step.get("tool") for step in report1.get("tools", [])]
        expected_prefix = ["ruff", "xpd", "ty"]
        if step_tools[:3] != expected_prefix:
            errors.append(
                f"`xpd fix` tool order was {step_tools!r}, expected prefix {expected_prefix!r}"
            )
        if report1.get("changed_files", 0) == 0:
            errors.append("`xpd fix` pass 1 reported 0 changed_files on dirty fixture")

        after_pass1 = dirty.read_text(encoding="utf-8")
        if after_pass1 == original:
            errors.append("`xpd fix` pass 1 made no edits to dirty Python fixture")
        if "df.plot.bar(" not in after_pass1:
            errors.append(f"`xpd fix` pass 1 did not apply xpd safe fix: {after_pass1!r}")

        pass2 = run_cmd([binary, "fix", "--format", "json", str(dirty)], cwd=root, env=env)
        if pass2.returncode not in (0, 1):
            errors.append(f"`xpd fix` pass 2 failed with exit {pass2.returncode}: {pass2.stderr}")
            return
        try:
            report2 = json.loads(pass2.stdout)
        except json.JSONDecodeError as exc:
            errors.append(f"`xpd fix` pass 2 emitted invalid JSON: {exc}")
            return

        after_pass2 = dirty.read_text(encoding="utf-8")
        if after_pass2 != after_pass1:
            errors.append("`xpd fix` pass 2 was not idempotent (file changed on second pass)")
        nonzero_steps = [
            step["tool"] for step in report2.get("tools", []) if step.get("changed_files", 0) != 0
        ]
        if nonzero_steps or report2.get("changed_files", 0) != 0:
            errors.append(
                f"`xpd fix` pass 2 reported changed files: total={report2.get('changed_files')}, tools={nonzero_steps}"
            )


def check_hook(binary: str, env: dict[str, str], errors: list[str]) -> None:
    with tempfile.TemporaryDirectory(prefix="xpd-hook-gate-") as tmp:
        root = pathlib.Path(tmp)
        (root / "pyproject.toml").write_text('[tool.xpd]\nstyle = "strict"\n', encoding="utf-8")
        edited = root / "edited.py"
        source = (
            "import pandas as pd\n"
            "df = pd.DataFrame({'a': [1, 2]})\n"
            "df.plot(kind='bar', x='a', y='a')\n"
            "for i, row in df.iterrows():\n"
            "    print(i, row)\n"
        )
        edited.write_text(source, encoding="utf-8")
        payload = json.dumps(
            {
                "cwd": str(root),
                "hook_event_name": "PostToolUse",
                "tool_name": "Edit",
                "tool_input": {"file_path": str(edited)},
            }
        )
        started = time.monotonic()
        res = run_cmd([binary, "hook"], cwd=root, env=env, stdin=payload)
        elapsed = time.monotonic() - started
        if res.returncode != 0:
            errors.append(f"`xpd hook` exited {res.returncode}, expected 0; stderr={res.stderr!r}")
        if res.stderr:
            errors.append(f"`xpd hook` wrote unexpected stderr: {res.stderr!r}")
        if elapsed > HOOK_LATENCY_BUDGET_SECONDS:
            errors.append(
                f"`xpd hook` took {elapsed:.3f}s, exceeding {HOOK_LATENCY_BUDGET_SECONDS:.1f}s budget"
            )
        try:
            out = json.loads(res.stdout)
            ctx = out["hookSpecificOutput"]["additionalContext"]
            if "auto-fixed 1 safe issue(s)" not in ctx:
                errors.append(
                    f"`xpd hook` missing safe auto-fix notice in additionalContext: {ctx!r}"
                )
            if "iterrows" not in ctx:
                errors.append(f"`xpd hook` missing remaining finding in additionalContext: {ctx!r}")
        except (json.JSONDecodeError, KeyError, TypeError) as exc:
            errors.append(f"`xpd hook` returned invalid output ({exc}): {res.stdout!r}")
        edited_after = edited.read_text(encoding="utf-8")
        if "df.plot.bar(" not in edited_after or "df.plot(kind=" in edited_after:
            errors.append(f"`xpd hook` did not persist safe fix to disk: {edited_after!r}")

        clean = root / "clean.py"
        clean_src = "total = 1 + 2\n"
        clean.write_text(clean_src, encoding="utf-8")
        clean_payload = json.dumps(
            {
                "cwd": str(root),
                "hook_event_name": "PostToolUse",
                "tool_name": "Edit",
                "tool_input": {"file_path": str(clean)},
            }
        )
        clean_res = run_cmd([binary, "hook"], cwd=root, env=env, stdin=clean_payload)
        if clean_res.returncode != 0 or clean_res.stdout or clean_res.stderr:
            errors.append(
                f"`xpd hook` on clean file was not silent: rc={clean_res.returncode} out={clean_res.stdout!r} err={clean_res.stderr!r}"
            )
        if clean.read_text(encoding="utf-8") != clean_src:
            errors.append("`xpd hook` unexpectedly modified clean file")


def check_doctor(binary: str, env: dict[str, str], errors: list[str]) -> None:
    mise = tomllib.loads((ROOT / "mise.toml").read_text(encoding="utf-8"))
    mise_ruff = mise["tools"]["ruff"]
    mise_ty = mise["tools"]["ty"]
    mise_uv = mise["tools"]["uv"]

    spec_proc = run_cmd([binary, "doctor", "--dump-spec"], cwd=ROOT, env=env)
    if spec_proc.returncode != 0:
        errors.append(f"`xpd doctor --dump-spec` exited {spec_proc.returncode}: {spec_proc.stderr}")
        return
    try:
        spec = json.loads(spec_proc.stdout)
    except json.JSONDecodeError as exc:
        errors.append(f"`xpd doctor --dump-spec` invalid JSON: {exc}")
        return

    pins = spec["pins"]
    if pins.get("ruff") != mise_ruff:
        errors.append(f"doctor spec ruff pin {pins.get('ruff')!r} != mise.toml {mise_ruff!r}")
    if pins.get("ty") != mise_ty:
        errors.append(f"doctor spec ty pin {pins.get('ty')!r} != mise.toml {mise_ty!r}")
    if pins.get("uv") != mise_uv:
        errors.append(f"doctor spec uv pin {pins.get('uv')!r} != mise.toml {mise_uv!r}")

    req_ver = spec["ruff"]["required_version"]
    if mise_ruff not in req_ver:
        errors.append(f"doctor ruff required-version {req_ver!r} does not reference {mise_ruff!r}")

    ruff_ver_proc = run_cmd(["ruff", "--version"], cwd=ROOT, env=env)
    ruff_tokens = ruff_ver_proc.stdout.strip().split()
    ruff_actual = ruff_tokens[1] if len(ruff_tokens) >= 2 else ""
    if ruff_ver_proc.returncode != 0 or ruff_actual != mise_ruff:
        errors.append(
            f"installed ruff version {ruff_actual!r} ({ruff_ver_proc.stdout.strip()!r}) != mise.toml {mise_ruff!r}"
        )
    ty_ver_proc = run_cmd(["ty", "--version"], cwd=ROOT, env=env)
    ty_tokens = ty_ver_proc.stdout.strip().split()
    ty_actual = ty_tokens[1] if len(ty_tokens) >= 2 else ""
    if ty_ver_proc.returncode != 0 or ty_actual != mise_ty:
        errors.append(
            f"installed ty version {ty_actual!r} ({ty_ver_proc.stdout.strip()!r}) != mise.toml {mise_ty!r}"
        )

    ruff_rules_proc = run_cmd(
        ["ruff", "rule", "--all", "--output-format", "json"], cwd=ROOT, env=env
    )
    if ruff_rules_proc.returncode != 0:
        errors.append(f"`ruff rule --all` failed: {ruff_rules_proc.stderr}")
    else:
        ruff_rules = json.loads(ruff_rules_proc.stdout)
        valid_codes = {r["code"] for r in ruff_rules if isinstance(r.get("code"), str)}
        for sel in [*spec["ruff"]["extend_select"], *spec["ruff"]["unfixable"]]:
            if sel not in valid_codes:
                errors.append(
                    f"doctor spec ruff code `{sel}` does not exist in ruff {mise_ruff}"
                )
        for sel in spec["ruff"]["ignore"]:
            if not any(code == sel or code.startswith(sel) for code in valid_codes):
                errors.append(
                    f"doctor spec ruff ignore `{sel}` matches no rule in ruff {mise_ruff}"
                )

    ty_rules_proc = run_cmd(["ty", "explain", "rule", "--output-format", "json"], cwd=ROOT, env=env)
    if ty_rules_proc.returncode != 0:
        errors.append(f"`ty explain rule --output-format json` failed: {ty_rules_proc.stderr}")
    else:
        ty_rules = json.loads(ty_rules_proc.stdout)
        valid_ty = {r["name"] for r in ty_rules}
        for name in spec["ty"]["rules"]:
            if name not in valid_ty:
                errors.append(f"doctor spec ty rule `{name}` does not exist in ty {mise_ty}")

    doc_proc = run_cmd([binary, "doctor", "--format", "json"], cwd=ROOT, env=env)
    if doc_proc.returncode != 0:
        errors.append(f"`xpd doctor --format json` exited {doc_proc.returncode}: {doc_proc.stderr}")
    else:
        try:
            doc_json = json.loads(doc_proc.stdout)
            stale = [key for key in ("schema", "revision") if key in doc_json or key in spec]
            if stale:
                errors.append(f"`xpd doctor` JSON or --dump-spec still emits doctor {stale}")
            if not isinstance(doc_json.get("overlays"), list):
                errors.append(f"`xpd doctor` JSON overlays is not a list: {doc_json.get('overlays')!r}")
            if "src_exclude" in spec.get("ty", {}):
                errors.append("`xpd doctor --dump-spec` still emits dead ty.src_exclude")
        except json.JSONDecodeError as exc:
            errors.append(f"`xpd doctor --format json` invalid JSON: {exc}")


def drop_git_environment() -> None:
    """Drop every GIT_ variable, which a hook inside `git commit` or `git push` exports.

    With them set, the `git` and `xpd` runs of this check, even in temporary projects, would act
    on the repository being committed: from a worktree `git init` writes core.bare = true into
    its shared config.
    """
    for key in [key for key in os.environ if key.startswith("GIT_")]:
        del os.environ[key]


def main() -> int:
    drop_git_environment()
    default_xpd = (
        pathlib.Path(os.environ.get("CARGO_TARGET_DIR") or (ROOT / "target")) / "debug/xpd"
    )
    binary = str(pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else default_xpd).resolve())
    env = tool_env()
    errors: list[str] = []
    check_fix(binary, env, errors)
    check_hook(binary, env, errors)
    check_doctor(binary, env, errors)
    for error in errors:
        print(f"fix/hook/doctor: {error}", file=sys.stderr)
    print(f"fix/hook/doctor: convergence + hook + doctor parity, {len(errors)} failures")
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
