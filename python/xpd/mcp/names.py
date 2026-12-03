"""Public names shared by registration and MCP workflow instructions."""

from enum import StrEnum, auto


class ToolName(StrEnum):
    DISCOVERY_GATE = auto()
    ANIMATE_STATUS = auto()
    ANIMATE_RENDER = auto()
    ANIMATE_ARTIFACT = auto()
    FIX_PLAN = auto()
    FIX_APPLY_PLAN = auto()
