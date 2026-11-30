import plotly.graph_objects as go


def load_data():
    return [
        ("08:00", 147),
        ("09:00", 151),
        ("10:00", 155),
        ("11:00", 159),
        ("12:00", 161),
        ("13:00", 158),
    ]


def value_table(data):
    return {
        "columns": ["Time", "Reservoir level (cm)"],
        "rows": [list(row) for row in data],
    }


def _reservoir_display(data, *, text_size, marker_size, line_width) -> go.Figure:
    times, levels = zip(*data, strict=True)
    fig = go.Figure(
        go.Scatter(
            x=times,
            y=levels,
            mode="lines+markers",
            marker={"size": marker_size},
            line={"color": "#246487", "width": line_width},
        )
    )
    fig.update_layout(
        width=380,
        height=245,
        template="simple_white",
        font={
            "family": "Inter, system-ui, -apple-system, sans-serif",
            "size": text_size,
            "color": "#1f2937",
        },
        title={"text": "Reservoir level (cm)", "x": 0.12, "font": {"size": text_size + 2}},
        xaxis={"tickmode": "array", "tickvals": list(times), "tickangle": 0},
        yaxis={"dtick": 5},
        margin={"l": 48, "r": 22, "t": 48, "b": 38},
    )
    return fig


def make_before(data) -> go.Figure:
    return _reservoir_display(data, text_size=8, marker_size=2, line_width=0.5)


def make_after(data) -> go.Figure:
    return _reservoir_display(data, text_size=13, marker_size=7, line_width=2.5)


EXAMPLE = {
    "source": "Illustrative hourly measurements for a 380 pixel wide reservoir status card.",
    "question": "Around what time did the reservoir reach its highest level?",
    "book": {
        "quote": "Visual clarity must be preserved under reduction and reproduction.",
        "page": 53,
    },
    "before": {
        "caption": (
            "At card size, the tiny time labels and hairline marks are hard to read at a glance."
        ),
        "summary": (
            "The level peaked at 161 centimeters at noon and fell to 158 centimeters by 13:00."
        ),
    },
    "after": {
        "caption": (
            "Larger type, larger dots and a heavier line stay readable at the same card size."
        ),
        "summary": (
            "The level peaked at 161 centimeters at noon and fell to 158 centimeters by 13:00."
        ),
    },
}
