"""First-party Manim plugin bundled with xpd."""

from manim_xpd.editorial import (
    EDITORIAL_PALETTE,
    EditorialPalette,
    EditorialScene,
    EditorialThreeDScene,
    LiveNumber,
    LiveReadoutCard,
    apply_editorial_background,
    build_editorial_chrome,
    math_tex,
    memoized_redraw,
    mono,
    sans,
    serif,
)
from manim_xpd.telemetry import PLUGIN_VERSION, TelemetryCollector, attach_telemetry

__all__ = [
    "EDITORIAL_PALETTE",
    "PLUGIN_VERSION",
    "EditorialPalette",
    "EditorialScene",
    "EditorialThreeDScene",
    "LiveNumber",
    "LiveReadoutCard",
    "TelemetryCollector",
    "apply_editorial_background",
    "attach_telemetry",
    "build_editorial_chrome",
    "math_tex",
    "memoized_redraw",
    "mono",
    "sans",
    "serif",
]
