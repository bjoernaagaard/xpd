"""Public names shared by registration and MCP workflow instructions."""

from enum import StrEnum, auto


class ToolName(StrEnum):
    DISCOVERY_GATE = auto()
    FIX_PLAN = auto()
    FIX_APPLY_PLAN = auto()
