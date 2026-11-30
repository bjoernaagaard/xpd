"""Shared behavior of xpd's MCP tools."""

from collections.abc import Awaitable, Callable
from functools import wraps

from mcp.types import InputRequiredResult, ToolAnnotations

from xpd.mcp.root import RootsRequiredError


def rooted[**P, R](
    tool: Callable[P, Awaitable[R]],
) -> Callable[P, Awaitable[R | InputRequiredResult]]:
    """Return the roots request on protocols that resume tools in another round."""

    @wraps(tool)
    async def call(*args: P.args, **kwargs: P.kwargs) -> R | InputRequiredResult:
        try:
            return await tool(*args, **kwargs)
        except RootsRequiredError as error:
            return error.request

    return call


READS = ToolAnnotations(
    readOnlyHint=True, destructiveHint=False, idempotentHint=True, openWorldHint=False
)
RUNS_CODE = ToolAnnotations(
    readOnlyHint=False, destructiveHint=True, idempotentHint=False, openWorldHint=True
)
