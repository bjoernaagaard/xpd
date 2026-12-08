"""Verify CLI, version SHA, MCP tools, website reference, and rule remediation parity."""

import json
import os
import pathlib
import re
import subprocess
import sys

from _gate_lib import drop_git_environment

ROOT = pathlib.Path(__file__).resolve().parents[2]
REMEDIATIONS = {"safe", "unsafe", "plan", "none"}


def package_check_ids() -> set[str]:
    """The `<pack>/<id>` of each package check in `rules/*/pack.yml`."""
    return {
        f"{manifest.parent.name}/{found}"
        for manifest in (ROOT / "rules").glob("*/pack.yml")
        for found in re.findall(r"^  - id: (\S+)$", manifest.read_text(), re.MULTILINE)
    }


def remediation_errors(binary: str) -> tuple[int, list[str]]:
    """Catalog rules whose `remediation` disagrees with `fix`, or that have no fix path at all.

    `remediation` is `safe` or `unsafe` when the rule has a direct fix and then equals `fix`,
    `plan` when it has only a fix plan, and `none` only for a package check, which no code edit
    fixes.
    """
    catalog = json.loads(
        subprocess.check_output([binary, "catalog", "--builtin", "--format", "json"], text=True)
    )
    package_checks = package_check_ids()
    errors = []
    for rule in catalog:
        rule_id = f"{rule['package']}/{rule['rule']}"
        remediation = rule.get("remediation")
        if remediation not in REMEDIATIONS:
            errors.append(f"`{rule_id}` has remediation {remediation!r}")
        elif rule["fix"] is not None and remediation != rule["fix"]:
            errors.append(f"`{rule_id}` has fix {rule['fix']} and remediation {remediation}")
        elif rule["fix"] is None and remediation not in {"plan", "none"}:
            errors.append(f"`{rule_id}` has no fix and remediation {remediation}")
        elif remediation == "none" and rule_id not in package_checks:
            errors.append(f"`{rule_id}` has neither a fix nor a fixPlan; add one")
    return len(catalog), errors


def main() -> int:
    drop_git_environment()
    default_xpd = (
        pathlib.Path(os.environ.get("CARGO_TARGET_DIR") or (ROOT / "target")) / "debug/xpd"
    )
    binary = sys.argv[1] if len(sys.argv) > 1 else str(default_xpd)
    errors: list[str] = []

    help_text = subprocess.check_output([binary, "--help"], text=True)
    cli_cmds = sorted(
        cmd
        for cmd in re.findall(r"^  ([a-z][a-z0-9-]+)\s+", help_text, re.MULTILINE)
        if cmd != "help"
    )
    ref_dir = ROOT / "website/reference/commands"
    ref_cmds = sorted(p.stem for p in ref_dir.glob("*.md") if p.stem != "README")
    missing_docs = sorted(set(cli_cmds) - set(ref_cmds))
    extra_docs = sorted(set(ref_cmds) - set(cli_cmds))
    if missing_docs:
        errors.append(f"CLI commands missing in website/reference/commands: {missing_docs}")
    if extra_docs:
        errors.append(f"website/reference/commands missing in CLI: {extra_docs}")

    version_out = subprocess.check_output([binary, "--version"], text=True).strip()
    if (ROOT / ".git").exists():
        head_sha = subprocess.check_output(
            ["git", "rev-parse", "--short=8", "HEAD"], cwd=ROOT, text=True
        ).strip()
        if head_sha not in version_out:
            errors.append(f"`xpd --version` (`{version_out}`) missing HEAD SHA `{head_sha}`")

    rule_count, rule_errors = remediation_errors(binary)
    errors.extend(rule_errors)

    mcp_tool_count = len(list((ROOT / "website/reference/mcp/tools").glob("*.md")))

    for error in errors:
        print(f"surface parity: {error}", file=sys.stderr)
    print(
        f"surface parity: {len(cli_cmds)} CLI commands, "
        f"{mcp_tool_count} MCP tools, {rule_count} rule remediations, {len(errors)} failures"
    )
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
