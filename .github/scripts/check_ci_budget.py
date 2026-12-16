# Gap: enforces per-second workflow runtime budgets and static CI/hk invariants beyond GitCafe Actions timeout-minutes.
# Upstream: https://github.com/jdx/hk
"""Enforce static CI/build invariants in pre-commit and hard runtime budgets in GitHub Actions."""

from __future__ import annotations

import argparse
import ast
import os
import re
import sys
import time
import tomllib
from pathlib import Path
from typing import TypeGuard

ROOT = Path(__file__).resolve().parents[2]
WORKFLOWS = ROOT / ".github" / "workflows"
ACTIONS = ROOT / ".github" / "actions"
NEXTEST = ROOT / ".config" / "nextest.toml"
PROTOCOL_SURFACES = ROOT / ".github" / "scripts" / "check_protocol_surfaces.py"
HK_READ_AGGREGATORS = frozenset({"perf_budget"})
MAX_PROTOCOL_DEFAULT_TIMEOUT = 15.0
MAX_PROTOCOL_CALL_TIMEOUT = 20.0
MAX_HK_JOBS = 4

MAX_LIMITS = {
    "ci": {"self_hosted": 240, "hosted": 240, "timeout_minutes": 10},
    "docs": {"self_hosted": 270, "hosted": 300, "timeout_minutes": 12},
    "release": {"self_hosted": 960, "hosted": 960, "timeout_minutes": 22},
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
        if "XPD_EMBED_" in text:
            errors.append(
                f"{rel}: XPD_EMBED_* settings are banned in CI; fix embedding in src/embed.rs"
            )
        if path == WORKFLOWS / "release.yml" and (
            "Swatinem/rust-cache" in text or "actions/cache" in text or "sccache" in text.lower()
        ):
            errors.append(f"{rel}: release builds must stay cache-free for clean reproducibility")
    return errors


def check_budget_flags(wf_name: str, rel: str, text: str, limits: dict[str, int]) -> list[str]:
    errors: list[str] = []
    if f"check_ci_budget.py --enforce --workflow {wf_name}" not in text:
        errors.append(f"{rel}: missing check_ci_budget.py --enforce --workflow {wf_name}")
    for key in ("self_hosted", "hosted"):
        flag = f"--{key.replace('_', '-')}-max-seconds"
        if not (match := re.search(rf"{flag}\s+(\d+)", text)):
            errors.append(f"{rel}: missing {flag} in budget gate")
        elif (seconds := int(match.group(1))) > limits[key]:
            errors.append(f"{rel}: {flag} {seconds}s exceeds cap {limits[key]}s")
    return errors


def check_wheel_budgets(rel: str, text: str) -> list[str]:
    jobs = workflow_jobs(text)
    linux = jobs.get("wheels-linux", "")
    errors = check_budget_flags(
        "release",
        f"{rel}: wheels-macos",
        jobs.get("wheels-macos", ""),
        {"self_hosted": 840, "hosted": 840},
    )
    if "check_ci_budget.py --enforce --workflow release" not in linux:
        errors.append(f"{rel}: wheels-linux missing release budget gate")
    for flag in ("--self-hosted-max-seconds", "--hosted-max-seconds"):
        if f"{flag} ${{{{ matrix.max_seconds }}}}" not in linux:
            errors.append(f"{rel}: wheels-linux must use matrix.max_seconds for {flag}")
    return errors


def check_workflow_budgets() -> list[str]:
    errors: list[str] = []
    for wf_name, limits in MAX_LIMITS.items():
        path = WORKFLOWS / f"{wf_name}.yml"
        rel = path.relative_to(ROOT).as_posix()
        text = path.read_text(encoding="utf-8")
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
        if wf_name == "release":
            errors.extend(check_wheel_budgets(rel, text))
        else:
            errors.extend(check_budget_flags(wf_name, rel, text, limits))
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
    release = data.get("profile", {}).get("release", {})
    if release.get("lto") != "thin" or release.get("codegen-units") != 16:
        errors.append("Cargo.toml: [profile.release] requires thin LTO and 16 codegen units")
    return errors


def yaml_sections(text: str, indent: int = 0) -> dict[str, str]:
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


def workflow_jobs(text: str) -> dict[str, str]:
    jobs_block = yaml_sections(text, indent=0).get("jobs", "")
    return yaml_sections(jobs_block, indent=2)


def check_cache_isolation() -> list[str]:
    errors: list[str] = []
    ephemeral_target = re.compile(
        r"CARGO_TARGET_DIR(?:=|\s*:\s*).*(?:\$\{?RUNNER_TEMP\b|\$\{\{\s*runner\.temp\s*\}\})"
    )
    hardcoded_target = re.compile(r"(?<![/}\w-])(?:\./)?target/debug/")

    for wf_name in ("ci", "docs"):
        path = WORKFLOWS / f"{wf_name}.yml"
        rel = path.relative_to(ROOT).as_posix()
        text = path.read_text(encoding="utf-8")
        if hardcoded_target.search(text):
            errors.append(f"{rel}: hardcoded target/debug/ path bypasses CARGO_TARGET_DIR")

    ci_jobs = workflow_jobs((WORKFLOWS / "ci.yml").read_text(encoding="utf-8"))
    ci_check = ci_jobs.get("check", "")
    if not re.search(r"\bhk\s+check\b.*--profile\s+ci\b", ci_check):
        errors.append(".github/workflows/ci.yml: check job must invoke `hk check ... --profile ci`")
    if re.search(r"\bhk\s+run\s+pre-push\b", ci_check):
        errors.append(".github/workflows/ci.yml: must not chain `hk run pre-push` serially")

    rel_text = (WORKFLOWS / "release.yml").read_text(encoding="utf-8")
    rel_jobs = workflow_jobs(rel_text)
    for job_name in ("wheels-linux", "wheels-macos", "sdist"):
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


def check_hk() -> list[str]:
    text = (ROOT / "hk.pkl").read_text(encoding="utf-8")
    errors: list[str] = []
    if "check_ci_budget.py" not in text:
        errors.append("hk.pkl: missing check_ci_budget.py --static step")
    required = (
        "cargo deny check",
        "check_rule_conflicts.py",
        "check_ty_conflicts.py",
        "check_perf_budget.py",
    )
    errors.extend(f"hk.pkl: missing `{cmd}`" for cmd in required if cmd not in text)
    if re.search(r"(?<![/}\w-])(?:\./)?target/debug/", text):
        errors.append("hk.pkl: hardcoded target/debug/ path bypasses CARGO_TARGET_DIR")
    jobs = re.search(r"^jobs\s*=\s*(\d+)\s*$", text, re.MULTILINE)
    if jobs is None or not 1 <= int(jobs.group(1)) <= MAX_HK_JOBS:
        errors.append(f"hk.pkl: must set `jobs` to at most {MAX_HK_JOBS} parallel steps")
    if '["pre-push"]' not in text:
        errors.append("hk.pkl: missing `pre-push` hook")
    if "cargo build --quiet --bin xpd --example xtask" not in text:
        errors.append("hk.pkl: missing `cargo build --quiet --bin xpd --example xtask`")
    return errors


def check_nextest_filters() -> list[str]:
    """Every test binary runs in every nextest profile, so CI never skips a slow test."""
    errors: list[str] = []
    rel = NEXTEST.relative_to(ROOT).as_posix()
    profiles = tomllib.loads(NEXTEST.read_text(encoding="utf-8")).get("profile", {})
    for name, profile in profiles.items():
        if "default-filter" in profile:
            errors.append(f"{rel}: [profile.{name}] sets default-filter, which leaves tests out")
    nextest_filter = re.compile(
        r"nextest\s+run\b[^\n]*(?:\s-E\b|--filterset|--filter-expr|--skip|--exclude|--ignore-default-filter)"
    )
    files = [ROOT / "hk.pkl", *sorted(WORKFLOWS.glob("*.yml")), *sorted(ACTIONS.rglob("*.yml"))]
    for path in files:
        if nextest_filter.search(path.read_text(encoding="utf-8")):
            rel_path = path.relative_to(ROOT).as_posix()
            errors.append(f"{rel_path}: `nextest run` must not filter out tests")
    return errors


def brace_body(text: str, open_index: int) -> str:
    """Return the text between the brace at `open_index` and its matching closing brace."""
    depth = 0
    for index in range(open_index, len(text)):
        if text[index] == "{":
            depth += 1
        elif text[index] == "}":
            depth -= 1
            if depth == 0:
                return text[open_index + 1 : index]
    return text[open_index + 1 :]


def hk_step_scopes(text: str) -> list[dict[str, str]]:
    """Split each `steps { ... }` block of hk.pkl into `{step name: step body}`."""
    header = re.compile(r'\["([\w-]+)"\][^{}\n]*\{|[{}]')
    scopes: list[dict[str, str]] = []
    for block in re.finditer(r"\bsteps\s*\{", text):
        body = brace_body(text, block.end() - 1)
        steps: dict[str, str] = {}
        depth = 0
        for match in header.finditer(body):
            if depth == 0 and (name := match.group(1)) is not None:
                steps[name] = brace_body(body, match.end() - 1)
            depth += -1 if match.group(0) == "}" else 1
        scopes.append(steps)
    return scopes


def hk_check_effect(body: str) -> str | None:
    check = re.search(r"\bcheck\s*=\s*new\s+CommandSpec\s*\{", body)
    if check is None:
        return None
    effect = re.search(r'\beffect\s*=\s*"(\w+)"', brace_body(body, check.end() - 1))
    return effect.group(1) if effect else None


def hk_depends(body: str) -> list[str]:
    match = re.search(r"\bdepends\s*=\s*(List\([^)]*\)|\"[^\"]*\")", body)
    return re.findall(r'"([^"]+)"', match.group(1)) if match else []


def check_hk_read_ordering() -> list[str]:
    """A read step that waits on another read step serializes checks instead of fixing them."""
    errors: list[str] = []
    for steps in hk_step_scopes((ROOT / "hk.pkl").read_text(encoding="utf-8")):
        effects = {name: hk_check_effect(body) for name, body in steps.items()}
        for name, body in steps.items():
            if effects[name] != "read" or name in HK_READ_AGGREGATORS:
                continue
            reads = (dep for dep in hk_depends(body) if effects.get(dep) == "read")
            prefix = f"hk.pkl: read step `{name}` depends on read step"
            errors.extend(f"{prefix} `{dep}`" for dep in reads)
    return errors


def exceeds_timeout(value: ast.expr | None, limit: float) -> TypeGuard[ast.Constant]:
    return (
        isinstance(value, ast.Constant)
        and isinstance(value.value, int | float)
        and value.value > limit
    )


def check_protocol_timeouts() -> list[str]:
    """Protocol clients fail fast instead of waiting out contention."""
    errors: list[str] = []
    rel = PROTOCOL_SURFACES.relative_to(ROOT).as_posix()
    tree = ast.parse(PROTOCOL_SURFACES.read_text(encoding="utf-8"))
    for node in ast.walk(tree):
        if isinstance(node, ast.FunctionDef | ast.AsyncFunctionDef):
            arguments = node.args
            positional = [*arguments.posonlyargs, *arguments.args]
            pairs = [
                *zip(
                    positional[len(positional) - len(arguments.defaults) :],
                    arguments.defaults,
                    strict=True,
                ),
                *zip(arguments.kwonlyargs, arguments.kw_defaults, strict=True),
            ]
            for argument, default in pairs:
                if argument.arg == "timeout" and exceeds_timeout(
                    default, MAX_PROTOCOL_DEFAULT_TIMEOUT
                ):
                    errors.append(
                        f"{rel}:{default.lineno}: `{node.name}` waits {default.value}s by default, "
                        f"over {MAX_PROTOCOL_DEFAULT_TIMEOUT:g}s"
                    )
        elif isinstance(node, ast.Call):
            for keyword in node.keywords:
                value = keyword.value
                if keyword.arg == "timeout" and exceeds_timeout(value, MAX_PROTOCOL_CALL_TIMEOUT):
                    errors.append(
                        f"{rel}:{value.lineno}: a call waits {value.value}s, "
                        f"over {MAX_PROTOCOL_CALL_TIMEOUT:g}s"
                    )
    return errors


def run_static() -> int:
    errors = [
        *check_banned_patterns(),
        *check_workflow_budgets(),
        *check_cache_isolation(),
        *check_cargo_profile(),
        *check_hk(),
        *check_nextest_filters(),
        *check_hk_read_ordering(),
        *check_protocol_timeouts(),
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
