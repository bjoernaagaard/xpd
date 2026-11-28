"""Trace insertion sort and mark the sorted prefix after each step."""

import manimgx as m
import numpy as np

m.config.background_color = "#0B1220"


class SortingTrace(m.Scene):
    def construct(self) -> None:
        title = m.Text("Insertion sort", font_size=43).to_edge(m.UP, buff=0.62)
        subtitle = m.Text("Insert the next item into the sorted prefix.", font_size=26).next_to(
            title, m.DOWN, buff=0.2
        )
        self.add(title, subtitle)
        values = [5, 2, 4, 1]
        cards = [self.card(value).move_to(self.slot(index)) for index, value in enumerate(values)]
        self.play(m.FadeIn(m.VGroup(*cards)), run_time=0.48)
        self.play(cards[0][0].animate.set_stroke("#75E4BD"), run_time=0.25)

        for index in range(1, len(values)):
            value = values[index]
            chosen = cards[index]
            larger_positions = (i for i in range(index) if values[i] > value)
            target = next(larger_positions, index)
            note = m.Text(
                f"Insert {value} at position {target + 1}", font_size=27, color="#FFC775"
            ).shift(m.DOWN * 1.8)
            self.play(m.FadeIn(note), chosen[0].animate.set_stroke("#FFC775"), run_time=0.27)
            if target != index:
                shifts = []
                for position, card in enumerate(cards[target:index], start=target):
                    shifts.append(card.animate.move_to(self.slot(position + 1)))
                self.play(chosen.animate.shift(m.UP * 0.9), run_time=0.28)
                self.play(
                    m.AnimationGroup(*shifts),
                    chosen.animate.move_to(self.slot(target) + m.UP * 0.9),
                    run_time=0.58,
                )
                self.play(chosen.animate.move_to(self.slot(target)), run_time=0.28)
                values.insert(target, values.pop(index))
                cards.insert(target, cards.pop(index))
            self.play(m.FadeOut(note), chosen[0].animate.set_stroke("#75E4BD"), run_time=0.26)
        result = m.Text("Sorted: 1, 2, 4, 5", font_size=27, color="#75E4BD").shift(m.DOWN * 1.8)
        self.play(m.FadeIn(result), run_time=0.35)
        self.wait(1.25)

    @staticmethod
    def card(value: int) -> m.VGroup:
        frame = m.RoundedRectangle(
            width=1.4,
            height=1.05,
            corner_radius=0.15,
            stroke_color="#4B6485",
            fill_color="#142238",
            fill_opacity=1,
        )
        return m.VGroup(frame, m.Text(str(value), font_size=42))

    @staticmethod
    def slot(index: int) -> np.ndarray:
        return m.RIGHT * ((index - 1.5) * 1.75) - m.UP * 0.25
