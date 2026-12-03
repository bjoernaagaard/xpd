"""MCP tools for extracting and atomically applying parameterized xpd fix plans."""

import json

from fastmcp import Context, FastMCP
from mcp.types import InputRequiredResult

from xpd.mcp.base import READS, RUNS_CODE, rooted
from xpd.mcp.binary import FIX_APPLY_PLAN, FIX_PLAN, Xpd
from xpd.mcp.models import ApplyPlanReport, PlanAnswer, PlanBundle
from xpd.mcp.names import ToolName
from xpd.mcp.root import Project


def register_fix_plan(mcp: FastMCP, xpd: Xpd, project: Project) -> None:
    @mcp.tool(name=ToolName.FIX_PLAN, tags={"fix", "plan"}, annotations=READS)
    @rooted
    async def fix_plan(
        ctx: Context,
        paths: list[str] | None = None,
        rules: list[str] | None = None,
    ) -> PlanBundle | InputRequiredResult:
        """Extract typed-hole fix plans with static AST and workspace evidence.

        Args:
            paths: Python files or directories inside the project root (defaults to `.`).
            rules: Optional rule or package selectors passed via `--rule`.
        """
        root = await project.required_root(ctx)
        resolved = root.all_inside(paths or ["."])
        flags: list[str] = []
        for rule in rules or []:
            flags.extend(["--rule", rule])
        return await xpd.run(FIX_PLAN, root.path, resolved, *flags)

    @mcp.tool(name=ToolName.FIX_APPLY_PLAN, tags={"fix", "plan"}, annotations=RUNS_CODE)
    @rooted
    async def fix_apply_plan(
        ctx: Context,
        answers: list[PlanAnswer],
        paths: list[str] | None = None,
        rules: list[str] | None = None,
    ) -> ApplyPlanReport | InputRequiredResult:
        """Apply answered fix plans atomically through xpd's libcst validator and rollback journal.

        Args:
            answers: List of `PlanAnswer` entries filling holes returned by `fix_plan`.
            paths: Python files or directories inside the project root (defaults to `.`).
            rules: Optional rule or package selectors passed via `--rule`.
        """
        root = await project.required_root(ctx)
        resolved = root.all_inside(paths or ["."])
        flags: list[str] = []
        for rule in rules or []:
            flags.extend(["--rule", rule])
        payload = json.dumps({"answers": [answer.model_dump() for answer in answers]}).encode(
            "utf-8"
        )
        return await xpd.run(FIX_APPLY_PLAN, root.path, resolved, *flags, stdin=payload)
