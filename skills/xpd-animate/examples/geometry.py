"""Keep a right angle visible as a triangle changes shape."""

import manimgx as m

m.config.background_color = "#0B1220"


class MovingGeometry(m.Scene):
    def construct(self) -> None:
        title = m.Text("A changing right triangle", font_size=40).to_edge(m.UP, buff=0.58)
        invariant = m.Text("The angle at the base stays at 90°.", font_size=25, color="#75E4BD")
        invariant.to_edge(m.DOWN, buff=0.55)
        self.add(title, invariant)

        origin = m.DOWN * 1.55
        base_end = origin + m.RIGHT * 3.1
        height = m.ValueTracker(1.25)
        triangle = m.always_redraw(
            lambda: m.Polygon(
                origin,
                base_end,
                origin + m.UP * height.get_value(),
                color="#7BC6FF",
                fill_color="#7BC6FF",
                fill_opacity=0.15,
            )
        )
        vertex = m.Dot(origin, color="#75E4BD")
        marker = m.RightAngle(
            m.Line(origin, base_end), m.Line(origin, origin + m.UP), length=0.26, color="#75E4BD"
        )
        self.play(m.Create(triangle), run_time=0.65)
        self.add(vertex, marker)
        self.play(height.animate.set_value(3.45), run_time=2)
        self.wait(0.45)
        self.play(height.animate.set_value(2.35), run_time=1.3)
        self.wait(1)
