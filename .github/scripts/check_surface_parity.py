"""Verify CLI, version SHA, plugin manifest, MCP tools, and website reference parity."""

import json
import os
import pathlib
import re
import subprocess
import sys

ROOT = pathlib.Path(__file__).resolve().parents[2]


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
    binary = sys.argv[1] if len(sys.argv) > 1 else str(default_xpd)
    errors: list[str] = []

    help_text = subprocess.check_output([binary, "--help"], text=True)
    cli_cmds = sorted(
        cmd for cmd in re.findall(r"^  ([a-z][a-z0-9-]+)\s+", help_text, re.M) if cmd != "help"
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

    registry = (ROOT / "src/ledger/workflow_registry.rs").read_text(encoding="utf-8")
    enum_match = re.search(r"pub\(crate\)\s+enum\s+WorkflowId\s*\{([^}]+)\}", registry, re.S)
    ledger_count = (
        len([line for line in enum_match.group(1).splitlines() if line.strip().endswith(",")])
        if enum_match
        else 0
    )
    mcp_tool_count = len(list((ROOT / "website/reference/mcp/tools").glob("*.md")))

    plugin = json.loads((ROOT / ".claude-plugin/plugin.json").read_text(encoding="utf-8"))
    desc = plugin.get("description", "")
    if f"{ledger_count} recorded review ledgers" not in desc:
        errors.append(
            f".claude-plugin/plugin.json description must state `{ledger_count} recorded review ledgers`"
        )
    if f"{mcp_tool_count} MCP tools" not in desc:
        errors.append(
            f".claude-plugin/plugin.json description must state `{mcp_tool_count} MCP tools`"
        )

    for error in errors:
        print(f"surface parity: {error}", file=sys.stderr)
    print(
        f"surface parity: {len(cli_cmds)} CLI commands, {ledger_count} ledgers, "
        f"{mcp_tool_count} MCP tools, {len(errors)} failures"
    )
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
