"""Editorial scene base classes, Noto typography, and cached-glyph live readouts."""

from __future__ import annotations

from typing import TYPE_CHECKING, NamedTuple

import numpy as np
from manim import (
    BOLD,
    DOWN,
    LEFT,
    RIGHT,
    UP,
    FadeIn,
    FadeOut,
    Line,
    MathTex,
    RoundedRectangle,
    Scene,
    Text,
    TexTemplate,
    ThreeDScene,
    VGroup,
    VMobject,
)

if TYPE_CHECKING:
    from collections.abc import Callable, Sequence

__all__ = [
    "EDITORIAL_PALETTE",
    "EditorialPalette",
    "EditorialScene",
    "EditorialThreeDScene",
    "LiveNumber",
    "LiveReadoutCard",
    "apply_editorial_background",
    "build_editorial_chrome",
    "math_tex",
    "memoized_redraw",
    "mono",
    "sans",
    "serif",
]

DEFAULT_GLYPH_ALPHABET = "0123456789.,-+€$£%/:=()[]<>| "
SAFE_X_LIMIT = 6.4
TOP_KICKER_Y = 3.60
TOP_RULE_Y = 3.34
HEADING_Y = 2.86
CAPTION_Y = -2.92
BOTTOM_RULE_Y = -3.36
FOOTER_Y = -3.65


class EditorialPalette(NamedTuple):
    """Warm editorial palette tuned for legible light-ground explanatory films."""

    paper: str = "#F6F3EB"
    card_bg: str = "#EDE8DC"
    ink: str = "#13262F"
    muted: str = "#4B616A"
    grid: str = "#C9D0C9"
    teal: str = "#007A70"
    teal_light: str = "#46ABA2"
    rust: str = "#B84727"
    rust_light: str = "#D98166"
    gold: str = "#9A6B12"
    blue: str = "#2E5894"
    idle: str = "#9AA5A8"


EDITORIAL_PALETTE = EditorialPalette()


class GlyphMetrics(NamedTuple):
    """Pre-rendered glyph Bezier points with typographic baseline and bearing offsets."""

    points: np.ndarray
    bearing_x: float
    baseline_y: float
    advance: float


def fit_width(mobject: VMobject, max_width: float | None) -> VMobject:
    if max_width is not None and mobject.width > max_width:
        mobject.scale_to_fit_width(max_width)
    return mobject


def sans(
    text: str,
    size: float = 24,
    color: str = EDITORIAL_PALETTE.ink,
    *,
    weight: str = "NORMAL",
    max_width: float | None = None,
) -> Text:
    mob = Text(text, font="Noto Sans", font_size=size, color=color, weight=weight)
    fit_width(mob, max_width)
    return mob


def serif(
    text: str,
    size: float = 40,
    color: str = EDITORIAL_PALETTE.ink,
    *,
    max_width: float | None = None,
) -> Text:
    mob = Text(text, font="Noto Serif", font_size=size, color=color)
    fit_width(mob, max_width)
    return mob


def mono(
    text: str,
    size: float = 18,
    color: str = EDITORIAL_PALETTE.muted,
    *,
    max_width: float | None = None,
) -> Text:
    mob = Text(text, font="Noto Mono", font_size=size, color=color)
    fit_width(mob, max_width)
    return mob


def math_tex(
    *parts: str,
    color: str = EDITORIAL_PALETTE.ink,
    scale: float = 0.85,
    template: TexTemplate | None = None,
) -> MathTex:
    mob = MathTex(*parts, tex_template=template or TexTemplate(), color=color)
    mob.scale(scale)
    return mob


def apply_editorial_background(
    scene: Scene,
    color: str = EDITORIAL_PALETTE.paper,
) -> None:
    """Apply background color across both CairoCamera and OpenGLRenderer."""
    scene.camera.background_color = color
    if hasattr(scene.renderer, "background_color"):
        scene.renderer.background_color = color


def build_editorial_chrome(
    kicker_text: str,
    title_text: str,
    footer_text: str,
    *,
    counter_text: str | None = None,
    palette: EditorialPalette = EDITORIAL_PALETTE,
) -> VGroup:
    """Build standard header, rules, and footer chrome within safe stage margins."""
    max_span = SAFE_X_LIMIT * 2 - 0.2
    kicker = sans(kicker_text, 16, palette.teal, weight=BOLD)
    kicker.move_to(np.array([-SAFE_X_LIMIT + kicker.width / 2, TOP_KICKER_Y, 0.0]))
    top_rule = Line(
        np.array([-SAFE_X_LIMIT, TOP_RULE_Y, 0.0]),
        np.array([SAFE_X_LIMIT, TOP_RULE_Y, 0.0]),
        color=palette.grid,
        stroke_width=1.6,
    )
    heading = serif(title_text, 38, palette.ink, max_width=max_span)
    heading.move_to(np.array([-SAFE_X_LIMIT + heading.width / 2, HEADING_Y, 0.0]))
    bot_rule = Line(
        np.array([-SAFE_X_LIMIT, BOTTOM_RULE_Y, 0.0]),
        np.array([SAFE_X_LIMIT, BOTTOM_RULE_Y, 0.0]),
        color=palette.grid,
        stroke_width=1.6,
    )
    footer = sans(footer_text, 14.5, palette.muted, max_width=max_span)
    footer.move_to(np.array([-SAFE_X_LIMIT + footer.width / 2, FOOTER_Y, 0.0]))
    items: list[VMobject] = [kicker, top_rule, heading, bot_rule, footer]
    if counter_text is not None:
        counter = mono(counter_text, 16, palette.muted)
        counter.move_to(np.array([SAFE_X_LIMIT - counter.width / 2, TOP_KICKER_Y, 0.0]))
        items.insert(1, counter)
    return VGroup(*items)


def make_editorial_caption(
    text: str,
    *,
    palette: EditorialPalette = EDITORIAL_PALETTE,
) -> Text:
    mob = sans(text, 22, palette.ink, max_width=SAFE_X_LIMIT * 2 - 0.2)
    mob.move_to(np.array([-SAFE_X_LIMIT + mob.width / 2, CAPTION_Y, 0.0]))
    return mob


class EditorialScene(Scene):
    """2D scene with renderer-neutral paper background, safe chrome, and captions."""

    palette: EditorialPalette = EDITORIAL_PALETTE

    def setup(self) -> None:
        super().setup()
        apply_editorial_background(self, self.palette.paper)
        self._editorial_caption: Text | None = None

    def add_editorial_chrome(
        self,
        kicker: str,
        title: str,
        footer: str,
        *,
        counter: str | None = None,
    ) -> VGroup:
        chrome = build_editorial_chrome(
            kicker,
            title,
            footer,
            counter_text=counter,
            palette=self.palette,
        )
        self.add(chrome)
        return chrome

    def swap_caption(self, text: str, *, run_time: float = 0.45) -> Text:
        caption = make_editorial_caption(text, palette=self.palette)
        if self._editorial_caption is None:
            self.play(FadeIn(caption, shift=UP * 0.12), run_time=run_time)
        else:
            self.play(
                FadeOut(self._editorial_caption, shift=UP * 0.08),
                FadeIn(caption, shift=UP * 0.12),
                run_time=run_time,
            )
        self._editorial_caption = caption
        return caption


class EditorialThreeDScene(ThreeDScene):
    """3D scene with fixed-in-frame editorial chrome and Cairo/OpenGL background parity."""

    palette: EditorialPalette = EDITORIAL_PALETTE

    def setup(self) -> None:
        super().setup()
        apply_editorial_background(self, self.palette.paper)
        self._editorial_caption: Text | None = None

    def add_editorial_chrome(
        self,
        kicker: str,
        title: str,
        footer: str,
        *,
        counter: str | None = None,
    ) -> VGroup:
        chrome = build_editorial_chrome(
            kicker,
            title,
            footer,
            counter_text=counter,
            palette=self.palette,
        )
        self.add_fixed_in_frame_mobjects(chrome)
        return chrome

    def set_caption(self, text: str) -> Text:
        if self._editorial_caption is not None:
            self.remove_fixed_in_frame_mobjects(self._editorial_caption)
            self.remove(self._editorial_caption)
        caption = make_editorial_caption(text, palette=self.palette)
        self.add_fixed_in_frame_mobjects(caption)
        self._editorial_caption = caption
        return caption


def measure_glyph_pool(
    alphabet: str,
    *,
    font: str,
    font_size: float,
    color: str,
) -> tuple[dict[str, GlyphMetrics], float]:
    anchor = "H"
    pair = Text(anchor + anchor, font=font, font_size=font_size, color=color)
    anchor_advance = pair[1].get_left()[0] - pair[0].get_left()[0]
    anchor_height = pair[0].height
    empty_points = np.empty((0, 3), dtype=float)
    pool: dict[str, GlyphMetrics] = {}
    for ch in dict.fromkeys(alphabet):
        if ch == " ":
            spaced = Text(f"{anchor} {anchor}", font=font, font_size=font_size, color=color)
            advance = spaced[-1].get_left()[0] - spaced[0].get_left()[0] - anchor_advance
            pool[ch] = GlyphMetrics(empty_points, 0.0, 0.0, max(advance, anchor_advance * 0.35))
            continue
        sample = Text(f"{anchor}{ch}{anchor}", font=font, font_size=font_size, color=color)
        left_anchor = sample[0]
        right_anchor = sample[-1]
        middle = VGroup(*sample[1:-1])
        advance = right_anchor.get_left()[0] - left_anchor.get_left()[0] - anchor_advance
        point_chunks = [part.points for part in middle.family_members_with_points()]
        if not point_chunks:
            pool[ch] = GlyphMetrics(empty_points, 0.0, 0.0, max(advance, anchor_advance * 0.35))
            continue
        merged = np.vstack(point_chunks)
        min_x = merged[:, 0].min()
        min_y = merged[:, 1].min()
        normalized = merged - np.array([min_x, min_y, 0.0])
        bearing_x = middle.get_left()[0] - left_anchor.get_left()[0] - anchor_advance
        baseline_y = middle.get_bottom()[1] - left_anchor.get_bottom()[1]
        pool[ch] = GlyphMetrics(normalized, bearing_x, baseline_y, max(advance, middle.width))
    return pool, anchor_height


class LiveNumber(VMobject):
    """Dynamic text display built from cached Noto Bezier points without per-frame SVG parsing."""

    def __init__(
        self,
        initial: str = "0",
        *,
        font: str = "Noto Mono",
        font_size: float = 17,
        color: str = EDITORIAL_PALETTE.ink,
        alphabet: str = DEFAULT_GLYPH_ALPHABET,
    ) -> None:
        super().__init__(
            fill_color=color,
            fill_opacity=1.0,
            stroke_color=color,
            stroke_width=0.0,
            stroke_opacity=1.0,
        )
        self.font_name = font
        self.font_size = font_size
        self.color_hex = color
        self._pool, self._anchor_height = measure_glyph_pool(
            alphabet + initial,
            font=font,
            font_size=font_size,
            color=color,
        )
        self._current_text: str | None = None
        self._min_x_offset = 0.0
        self._min_y_offset = 0.0
        self.set_text(initial)

    def _metrics_for(self, ch: str) -> GlyphMetrics:
        cached = self._pool.get(ch)
        if cached is not None:
            return cached
        extra, _ = measure_glyph_pool(
            ch,
            font=self.font_name,
            font_size=self.font_size,
            color=self.color_hex,
        )
        metrics = extra[ch]
        self._pool[ch] = metrics
        return metrics

    def set_text(self, text: str) -> LiveNumber:
        if text == self._current_text:
            return self
        has_anchor = self._current_text is not None and len(self.points) > 0
        origin_x = self.get_left()[0] - self._min_x_offset if has_anchor else 0.0
        baseline_y = self.get_bottom()[1] - self._min_y_offset if has_anchor else 0.0
        cursor_x = 0.0
        chunks: list[np.ndarray] = []
        for ch in text:
            metrics = self._metrics_for(ch)
            if len(metrics.points) > 0:
                offset = np.array([cursor_x + metrics.bearing_x, metrics.baseline_y, 0.0])
                chunks.append(metrics.points + offset)
            cursor_x += metrics.advance
        if chunks:
            combined = np.vstack(chunks)
            self._min_x_offset = combined[:, 0].min()
            self._min_y_offset = combined[:, 1].min()
            if has_anchor:
                combined = combined + np.array([origin_x, baseline_y, 0.0])
            self.set_points(combined)
        else:
            self._min_x_offset = 0.0
            self._min_y_offset = 0.0
            self.clear_points()
        self._current_text = text
        return self

    def bind(self, value_fn: Callable[[], str]) -> LiveNumber:
        """Attach an updater that refreshes glyphs only when value_fn() changes."""

        def refresh(mob: VMobject) -> None:
            if isinstance(mob, LiveNumber):
                mob.set_text(value_fn())

        self.add_updater(refresh)
        return self


class LiveReadoutCard(VGroup):
    """Static card chrome with pre-cached LiveNumber dynamic value cells."""

    def __init__(
        self,
        title: str,
        rows: Sequence[tuple[str, LiveNumber]],
        *,
        width: float = 4.2,
        height: float = 2.35,
        palette: EditorialPalette = EDITORIAL_PALETTE,
    ) -> None:
        super().__init__()
        background = RoundedRectangle(
            corner_radius=0.16,
            width=width,
            height=height,
            fill_color=palette.card_bg,
            fill_opacity=0.95,
            stroke_color=palette.grid,
            stroke_width=2,
        )
        heading = sans(title, 13.5, palette.muted, weight=BOLD)
        row_groups: list[VMobject] = [heading]
        for label_text, cell in rows:
            if label_text:
                label = mono(label_text, cell.font_size, cell.color_hex)
                row = VGroup(label, cell).arrange(RIGHT, buff=0.14, aligned_edge=DOWN)
            else:
                row = cell
            row_groups.append(row)
        stack = VGroup(*row_groups).arrange(DOWN, aligned_edge=LEFT, buff=0.16)
        stack.move_to(background.get_center())
        self.add(background, stack)


def memoized_redraw[K](
    key_fn: Callable[[], K],
    build_fn: Callable[[], VMobject],
) -> VMobject:
    """Rebuild a mobject only when key_fn() changes, avoiding redundant per-frame redraws."""
    initial_key = key_fn()
    mob = build_fn()
    state: list[K] = [initial_key]

    def refresh(target: VMobject) -> None:
        current_key = key_fn()
        if current_key == state[0]:
            return
        state[0] = current_key
        target.become(build_fn())

    mob.add_updater(refresh)
    return mob
