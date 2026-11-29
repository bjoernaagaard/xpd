"""Enforce static CI/build invariants in pre-commit and hard runtime budgets in GitHub Actions."""

# ruff: noqa: INP001, T201

from __future__ import annotations

import argparse
import ast
import os
import re
import sys
import time
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
WORKFLOWS = ROOT / ".github" / "workflows"
ACTIONS = ROOT / ".github" / "actions"

MAX_LIMITS = {
    "ci": {"self_hosted": 120, "hosted": 240, "cold_hosted": 240, "timeout_minutes": 10},
    "docs": {"self_hosted": 150, "hosted": 300, "cold_hosted": 300, "timeout_minutes": 12},
    "release": {"self_hosted": 480, "hosted": 480, "cold_hosted": 1140, "timeout_minutes": 22},
}


def check_banned_patterns() -> list[str]:
    errors: list[str] = []
    files = sorted(WORKFLOWS.glob("*.yml")) + sorted(ACTIONS.rglob("*.yml"))
    for path in files:
        text = path.read_text(encoding="utf-8")
        rel = path.relative_to(ROOT).as_posix()
        if re.search(r"sccache\s*:\s*['\"]?true['\"]?", text) or "SCCACHE_GHA_ENABLED" in text:
            errors.append(f"{rel}: sccache on GHA Cache is banned (0% hit rate / HTTP 429)")
        if "jdx/mr-boxington-action" in text:
            errors.append(f"{rel}: mr-boxington-action is banned on hosted runners (6 GB cache)")
        if re.search(r"^ {4}cache-mode\s*:", text, re.MULTILINE):
            errors.append(f"{rel}: job-level cache-mode is ignored by GitHub Actions; remove it")
    return errors


def _check_budget_flags(wf_name: str, rel: str, text: str, limits: dict[str, int]) -> list[str]:
    errors: list[str] = []
    flag_specs = (
        ("--self-hosted-max-seconds", "self_hosted", wf_name != "release"),
        ("--hosted-max-seconds", "hosted", True),
        ("--cold-hosted-max-seconds", "cold_hosted", False),
    )
    for flag, key, required in flag_specs:
        m = re.search(rf"{re.escape(flag)}\s+(\d+)", text)
        if m is None:
            if required:
                errors.append(f"{rel}: missing {flag} in budget gate")
        elif int(m.group(1)) > limits[key]:
            errors.append(f"{rel}: {flag} {m.group(1)}s exceeds cap {limits[key]}s")
    return errors


def check_workflow_budgets() -> list[str]:
    errors: list[str] = []
    for wf_name, limits in MAX_LIMITS.items():
        path = WORKFLOWS / f"{wf_name}.yml"
        rel = path.relative_to(ROOT).as_posix()
        text = path.read_text(encoding="utf-8")
        if f"check_ci_budget.py --enforce --workflow {wf_name}" not in text:
            errors.append(f"{rel}: missing check_ci_budget.py --enforce --workflow {wf_name}")
        if wf_name in {"ci", "docs"} and not re.search(r"clean:\s*false\b", text):
            errors.append(
                f"{rel}: actions/checkout must set clean: false to preserve self-hosted caches"
            )
        for match in re.finditer(r"timeout[-_]minutes:\s*(\d+)", text):
            minutes = int(match.group(1))
            if minutes > limits["timeout_minutes"]:
                errors.append(f"{rel}: timeout-minutes {minutes} > cap {limits['timeout_minutes']}")
        for match in re.finditer(r"cold_max_seconds:\s*(\d+)", text):
            seconds = int(match.group(1))
            if seconds > limits["cold_hosted"]:
                errors.append(
                    f"{rel}: cold_max_seconds {seconds}s exceeds cap {limits['cold_hosted']}s"
                )
        errors.extend(_check_budget_flags(wf_name, rel, text, limits))
    return errors


def check_cargo_profile() -> list[str]:
    errors: list[str] = []
    data = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))
    allowed = {0, "none", "line-tables-only"}
    dev = data.get("profile", {}).get("dev", {})
    if dev.get("debug") not in allowed:
        errors.append("Cargo.toml: [profile.dev] must set debug = 0 (or line-tables-only)")
    dep_debug = dev.get("package", {}).get("*", {}).get("debug")
    if dep_debug not in allowed:
        errors.append('Cargo.toml: [profile.dev.package."*"] must set debug = 0')
    return errors


def check_lefthook() -> list[str]:
    errors: list[str] = []
    text = (ROOT / "lefthook.yml").read_text(encoding="utf-8")
    if "check_ci_budget.py --static" not in text:
        errors.append("lefthook.yml: pre-commit must run check_ci_budget.py --static")
    pre_commit_part = text.split("pre-push:", maxsplit=1)[0]
    cargo_runs = re.findall(r"\bcargo\s+(?:run|build)\b", pre_commit_part)
    if len(cargo_runs) > 1:
        errors.append(
            f"lefthook.yml: pre-commit has {len(cargo_runs)} cargo run/build jobs; build once"
        )
    return errors


def check_chart_example_imports() -> list[str]:
    errors: list[str] = []
    path = ROOT / "website" / "scripts" / "chart-example.py"
    tree = ast.parse(path.read_text(encoding="utf-8"), filename=str(path))
    for node in tree.body:
        is_import = isinstance(node, ast.Import) and any(
            alias.name.startswith("plotly") for alias in node.names
        )
        is_from = isinstance(node, ast.ImportFrom) and (node.module or "").startswith("plotly")
        if is_import or is_from:
            errors.append("website/scripts/chart-example.py: top-level plotly import is banned")
    return errors


def run_static() -> int:
    errors = [
        *check_banned_patterns(),
        *check_workflow_budgets(),
        *check_cargo_profile(),
        *check_lefthook(),
        *check_chart_example_imports(),
    ]
    if errors:
        for error in errors:
            sys.stderr.write(f"ci-budget FAIL: {error}\n")
        return 1
    print("CI budget static invariants passed.")
    return 0


def directory_size_mib(path: Path) -> float:
    if not path.exists():
        return 0.0
    total = 0
    for root_dir, _, filenames in os.walk(path):
        for name in filenames:
            try:
                total += (Path(root_dir) / name).lstat().st_size
            except OSError:
                continue
    return total / (1024 * 1024)


def run_enforce(args: argparse.Namespace) -> int:
    now = int(time.time())
    elapsed = max(0, now - args.start_epoch)
    runner_env = os.environ.get("RUNNER_ENVIRONMENT", "github-hosted")
    is_self_hosted = runner_env == "self-hosted"
    is_cold_hosted = (
        not is_self_hosted and args.cache_warm == "false" and args.cold_hosted_max_seconds > 0
    )
    if is_self_hosted:
        budget = args.self_hosted_max_seconds
    elif is_cold_hosted:
        budget = args.cold_hosted_max_seconds
    else:
        budget = args.hosted_max_seconds
    mode_label = f"{runner_env} (cold)" if is_cold_hosted else runner_env
    failures: list[str] = []

    if elapsed > budget:
        failures.append(
            f"{args.workflow} exceeded {mode_label} wall-time budget: {elapsed}s > {budget}s"
        )

    target_mib = directory_size_mib(ROOT / "target") if args.max_target_mib else 0.0
    if args.max_target_mib and target_mib > args.max_target_mib:
        failures.append(
            f"{args.workflow} target/ size {target_mib:.0f} MiB > {args.max_target_mib} MiB"
        )

    for required in args.require_file:
        expanded = Path(os.path.expandvars(required)).expanduser()
        if not expanded.is_file():
            failures.append(f"{args.workflow} missing required cached file: {expanded}")

    print(
        f"ci-budget [{args.workflow} / {mode_label}]: "
        f"elapsed={elapsed}s budget={budget}s"
        + (f" target={target_mib:.0f}MiB/{args.max_target_mib}MiB" if args.max_target_mib else "")
    )
    if failures:
        for failure in failures:
            sys.stderr.write(f"::error title=CI Performance Budget Exceeded::{failure}\n")
        return 1
    return 0


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Enforce xpd CI performance invariants and runtime budgets."
    )
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument("--static", action="store_true", help="Check static invariants.")
    group.add_argument("--enforce", action="store_true", help="Check runtime wall-time budgets.")
    parser.add_argument("--workflow", choices=tuple(MAX_LIMITS))
    parser.add_argument("--start-epoch", type=int)
    parser.add_argument("--self-hosted-max-seconds", type=int, default=480)
    parser.add_argument("--hosted-max-seconds", type=int, default=480)
    parser.add_argument("--cold-hosted-max-seconds", type=int, default=0)
    parser.add_argument("--cache-warm", choices=("true", "false"), default="true")
    parser.add_argument("--max-target-mib", type=int, default=0)
    parser.add_argument("--require-file", action="append", default=[])
    return parser.parse_args()


def main() -> int:
    args = parse_args()
    if args.static:
        return run_static()
    if args.workflow is None or args.start_epoch is None:
        sys.stderr.write("--enforce requires --workflow and --start-epoch\n")
        return 2
    return run_enforce(args)


if __name__ == "__main__":
    sys.exit(main())
