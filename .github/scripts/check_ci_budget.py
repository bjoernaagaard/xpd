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
    "ci": {"self_hosted": 120, "hosted": 240, "timeout_minutes": 10},
    "docs": {"self_hosted": 150, "hosted": 300, "timeout_minutes": 12},
    "release": {"self_hosted": 1140, "hosted": 1140, "timeout_minutes": 22},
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
        if path == WORKFLOWS / "release.yml" and (
            "Swatinem/rust-cache" in text or "actions/cache" in text
        ):
            errors.append(f"{rel}: release builds must stay cache-free for clean reproducibility")
    return errors


def _check_budget_flags(wf_name: str, rel: str, text: str, limits: dict[str, int]) -> list[str]:
    errors: list[str] = []
    flag_specs = (
        ("--self-hosted-max-seconds", "self_hosted", wf_name != "release"),
        ("--hosted-max-seconds", "hosted", True),
    )
    for flag, key, required in flag_specs:
        m = re.search(rf"{re.escape(flag)}\s+(\d+)", text)
        if m is not None:
            if int(m.group(1)) > limits[key]:
                errors.append(f"{rel}: {flag} {m.group(1)}s exceeds cap {limits[key]}s")
        elif required and f"{flag} ${{{{ matrix.max_seconds }}}}" not in text:
            errors.append(f"{rel}: missing {flag} in budget gate")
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
        for match in re.finditer(r"max_seconds:\s*(\d+)", text):
            seconds = int(match.group(1))
            if seconds > limits["hosted"]:
                errors.append(f"{rel}: max_seconds {seconds}s exceeds cap {limits['hosted']}s")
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


def _yaml_sections(text: str, indent: int = 0) -> dict[str, str]:
    """Split a YAML document into `{key: block_text}` slices at a fixed indentation level."""
    pattern = re.compile(rf"^{' ' * indent}([A-Za-z0-9_-]+):\s*(?:#.*)?$")
    sections: dict[str, list[str]] = {}
    current: str | None = None
    for line in text.splitlines():
        match = pattern.match(line)
        if match:
            current = match.group(1)
            sections[current] = [line]
        elif current is not None:
            if line.strip() and not line.startswith(" " * (indent + 1)):
                current = None
            else:
                sections[current].append(line)
    return {key: "\n".join(lines) for key, lines in sections.items()}


def _workflow_jobs(text: str) -> dict[str, str]:
    jobs_block = _yaml_sections(text, indent=0).get("jobs", "")
    return _yaml_sections(jobs_block, indent=2)


def check_cache_isolation() -> list[str]:
    errors: list[str] = []
    runner_scoped_target = re.compile(
        r"CARGO_TARGET_DIR=.*(?:\$\{?RUNNER_NAME\b|\$\{\{\s*runner\.name\s*\}\})"
    )
    ephemeral_target = re.compile(
        r"CARGO_TARGET_DIR(?:=|\s*:\s*).*(?:\$\{?RUNNER_TEMP\b|\$\{\{\s*runner\.temp\s*\}\})"
    )
    hardcoded_target = re.compile(r"(?<![/}\w-])(?:\./)?target/debug/")

    for wf_name in ("ci", "docs"):
        path = WORKFLOWS / f"{wf_name}.yml"
        rel = path.relative_to(ROOT).as_posix()
        text = path.read_text(encoding="utf-8")
        jobs = _workflow_jobs(text)
        if not jobs or not any(runner_scoped_target.search(body) for body in jobs.values()):
            errors.append(
                f"{rel}: must set runner-scoped persistent CARGO_TARGET_DIR outside the repo"
            )
        if hardcoded_target.search(text):
            errors.append(f"{rel}: hardcoded target/debug/ path bypasses CARGO_TARGET_DIR")

    ci_jobs = _workflow_jobs((WORKFLOWS / "ci.yml").read_text(encoding="utf-8"))
    ci_lefthook = ci_jobs.get("lefthook", "")
    if not re.search(r"\blefthook\s+run\s+ci\b", ci_lefthook):
        errors.append(".github/workflows/ci.yml: lefthook job must invoke `lefthook run ci`")
    if re.search(r"\blefthook\s+run\s+pre-push\b", ci_lefthook):
        errors.append(".github/workflows/ci.yml: must not chain `lefthook run pre-push` serially")

    rel_text = (WORKFLOWS / "release.yml").read_text(encoding="utf-8")
    rel_jobs = _workflow_jobs(rel_text)
    for job_name in ("wheels", "sdist"):
        body = rel_jobs.get(job_name, "")
        if not ephemeral_target.search(body):
            errors.append(
                f".github/workflows/release.yml: job `{job_name}` must set ephemeral "
                "CARGO_TARGET_DIR under RUNNER_TEMP"
            )
    if ".cache/xpd-ci" in rel_text:
        errors.append(
            ".github/workflows/release.yml: must not touch persistent CI/Docs cache directory"
        )
    return errors


def _check_lefthook_hooks(hooks: dict[str, str]) -> list[str]:
    ci_only_cmds = (
        "cargo deny check",
        "check_rule_conflicts.py",
        "check_ty_conflicts.py",
    )
    errors = [
        f"lefthook.yml: missing top-level `{name}:` hook"
        for name in ("pre-commit", "ci", "pre-push")
        if name not in hooks
    ]
    pre_commit = hooks.get("pre-commit", "")
    if "check_ci_budget.py --static" not in pre_commit:
        errors.append("lefthook.yml: pre-commit must run check_ci_budget.py --static")
    errors.extend(
        f"lefthook.yml: pre-commit must stay local-only (move `{cmd}` to `ci:`)"
        for cmd in (*ci_only_cmds, "check_host_supervision.py")
        if cmd in pre_commit
    )
    ci_hook = hooks.get("ci", "")
    if "check_host_supervision.py" in ci_hook:
        errors.append("lefthook.yml: host-specific check_host_supervision.py belongs in ci.yml")
    errors.extend(
        f"lefthook.yml: `ci` hook missing `{cmd}`"
        for cmd in (*ci_only_cmds, "check_perf_budget.py")
        if cmd not in ci_hook
    )
    return errors


def check_lefthook() -> list[str]:
    text = (ROOT / "lefthook.yml").read_text(encoding="utf-8")
    hooks = _yaml_sections(text, indent=0)
    errors = _check_lefthook_hooks(hooks)
    if re.search(r"(?<![/}\w-])(?:\./)?target/debug/", text):
        errors.append("lefthook.yml: hardcoded target/debug/ path bypasses CARGO_TARGET_DIR")
    if re.search(r"^\s*-\s*README\.md\s*$", text, re.MULTILINE):
        errors.append("lefthook.yml: README.md is not a build input; remove from build_inputs")
    for hook_name in ("pre-commit", "ci"):
        cargo_runs = re.findall(r"\bcargo\s+(?:run|build)\b", hooks.get(hook_name, ""))
        if len(cargo_runs) != 1:
            errors.append(
                f"lefthook.yml: `{hook_name}` has {len(cargo_runs)} cargo build/run jobs; "
                "expected 1"
            )
    pre_push = hooks.get("pre-push", "")
    if not re.search(
        r"^\s*run:\s*cargo build --quiet --bin xpd --example xtask\s*$",
        pre_push,
        re.MULTILINE,
    ):
        errors.append(
            "lefthook.yml: pre-push must call `cargo build --quiet --bin xpd --example xtask`"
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
        *check_cache_isolation(),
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
    budget = args.self_hosted_max_seconds if is_self_hosted else args.hosted_max_seconds
    failures: list[str] = []

    if elapsed > budget:
        failures.append(
            f"{args.workflow} exceeded {runner_env} wall-time budget: {elapsed}s > {budget}s"
        )

    target_dir = Path(os.environ.get("CARGO_TARGET_DIR") or (ROOT / "target"))
    target_mib = directory_size_mib(target_dir) if args.max_target_mib else 0.0
    if args.max_target_mib and target_mib > args.max_target_mib:
        failures.append(
            f"{args.workflow} target/ size {target_mib:.0f} MiB > {args.max_target_mib} MiB"
        )

    for required in args.require_file:
        expanded = Path(os.path.expandvars(required)).expanduser()
        if not expanded.is_file():
            failures.append(f"{args.workflow} missing required cached file: {expanded}")

    print(
        f"ci-budget [{args.workflow} / {runner_env}]: "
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
