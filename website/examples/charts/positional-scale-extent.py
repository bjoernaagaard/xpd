import plotly.graph_objects as go


def load_data():
    return [
        (1, 98),
        (2, 97),
        (3, 96),
        (4, 95),
        (5, 94),
        (6, 93),
        (7, 92),
    ]


def value_table(data):
    return {"columns": ["Day", "Tank level (cm)"], "rows": [list(row) for row in data]}


def tank_level_figure(data, level_range):
    days, levels = zip(*data, strict=True)
    fig = go.Figure(go.Scatter(x=days, y=levels, mode="lines+markers", line_color="#356890"))
    fig.update_layout(
        template="simple_white",
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        title="Tank level relative to the refill threshold",
        xaxis={"title": "Day", "tickvals": days, "range": [0.75, 7.25]},
        yaxis={"title": "Tank level (cm)", "range": level_range},
        margin={"l": 78, "r": 24, "t": 56, "b": 60},
    )
    fig.add_hline(y=93, line_color="#64748b", line_width=1, line_dash="dash")
    fig.add_annotation(
        x=1,
        y=93,
        text="Refill threshold (93 cm)",
        showarrow=False,
        xanchor="left",
        yanchor="top",
        yshift=-8,
    )
    return fig


def make_before(data) -> go.Figure:
    return tank_level_figure(data, [0, 350])


def make_after(data) -> go.Figure:
    fig = tank_level_figure(data, [88, 101])
    fig.update_yaxes(dtick=2)
    return fig


EXAMPLE = {
    "source": (
        "Illustrative daily readings from a water tank with a refill threshold of 93 centimeters."
    ),
    "question": "When did the water level reach the refill threshold?",
    "book": {"quote": "employer les colonnes remplies (5).", "page": 169},
    "before": {
        "caption": (
            "A range extending to 350 centimeters compresses the week of readings and makes the "
            "threshold crossing hard to see."
        ),
        "summary": "The level fell from 98 centimeters on day one to 92 centimeters on day seven.",
    },
    "after": {
        "caption": (
            "A closer vertical range leaves room around the observations and keeps the threshold "
            "in view."
        ),
        "summary": "The level reached 93 centimeters on day six and fell to 92 on day seven.",
    },
}
