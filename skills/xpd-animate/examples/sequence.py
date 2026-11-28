"""Show a cache miss, database lookup, cache fill, and subsequent hit."""

import manimgx as m

CACHE_MISS_HOLD_SECONDS = 1.0
BACKGROUND = "#0B1220"
PANEL = "#142238"
BORDER = "#2F4664"
FOREGROUND = "#F1F5FB"
MUTED = "#BACBE0"
REQUEST = "#7BC6FF"
MISS = "#FFC775"
RETURN = "#75E4BD"
FONT = "Noto Sans"

m.config.background_color = BACKGROUND


class CacheMiss(m.Scene):
    def construct(self) -> None:
        title = m.Text("What happens on a cache miss?", font=FONT, font_size=40, color=FOREGROUND)
        title.to_edge(m.LEFT, buff=0.8).set_y(3.28)
        self.add(title)

        participants = ((-4.5, "Client"), (0.0, "Cache"), (4.5, "Database"))
        actors = m.VGroup(
            *(self.actor(name).move_to(m.RIGHT * x + m.UP * 2.17) for x, name in participants)
        )
        lifelines = m.VGroup()
        for x, _ in participants:
            lifeline = m.DashedLine(
                m.RIGHT * x + m.UP * 1.76,
                m.RIGHT * x + m.DOWN * 2.83,
                dash_length=0.08,
                color=BORDER,
                stroke_width=2,
            )
            lifelines.add(lifeline)
        self.add(lifelines, actors)

        status_box = m.RoundedRectangle(
            width=12.6,
            height=0.63,
            corner_radius=0.15,
            stroke_color=BORDER,
            stroke_width=1.5,
            fill_color=PANEL,
            fill_opacity=1,
        ).set_y(-3.28)
        self.add(status_box)
        status = self.status("The client asks for the user record.")
        self.play(m.FadeIn(status), run_time=0.35)

        self.message(-4.5, 0.0, 1.22, "GET /users/42", REQUEST)
        self.wait(0.45)

        status = self.change_status(status, "Cache miss. The cache asks the database.")
        self.message(0.0, 4.5, 0.52, "SELECT user 42", MISS)
        self.wait(CACHE_MISS_HOLD_SECONDS)

        status = self.change_status(status, "The database returns the record. The cache saves it.")
        self.message(4.5, 0.0, -0.18, "User record", RETURN)
        self.message(0.0, -4.5, -0.88, "200 OK", RETURN)
        self.wait(0.6)

        status = self.change_status(status, "The client asks again. The record is already cached.")
        self.message(-4.5, 0.0, -1.58, "GET /users/42", REQUEST)
        self.message(0.0, -4.5, -2.28, "200 OK · cache hit", RETURN)
        self.change_status(status, "The second request skips the database.")
        self.wait(1.4)

    @staticmethod
    def actor(name: str) -> m.VGroup:
        card = m.RoundedRectangle(
            width=3.12,
            height=0.65,
            corner_radius=0.16,
            stroke_color=BORDER,
            stroke_width=1.5,
            fill_color=PANEL,
            fill_opacity=1,
        )
        label = m.Text(name, font=FONT, color=FOREGROUND, font_size=26)
        return m.VGroup(card, label)

    @staticmethod
    def status(text: str) -> m.Text:
        return m.Text(text, font=FONT, color=MUTED, font_size=23).set_y(-3.28)

    def change_status(self, current: m.Text, text: str) -> m.Text:
        replacement = self.status(text)
        self.play(m.FadeOut(current), m.FadeIn(replacement), run_time=0.26)
        return replacement

    def message(self, start: float, end: float, y: float, text: str, color: str) -> None:
        arrow = m.Arrow(
            m.RIGHT * start + m.UP * y,
            m.RIGHT * end + m.UP * y,
            buff=0.09,
            color=color,
            stroke_width=4,
            tip_length=0.18,
        )
        label = m.Text(text, font=FONT, font_size=22, color=color).next_to(arrow, m.UP, buff=0.09)
        self.play(m.GrowArrow(arrow), m.FadeIn(label), run_time=0.6)
