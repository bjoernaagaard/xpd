import plotly.graph_objects as go


def load_data():
    return [
        (1, 118),
        (2, 122),
        (3, 120),
        (4, 129),
        (5, 125),
        (6, 121),
        (7, 119),
    ]


def value_table(data):
    return {
        "columns": ["Day", "Water use (m³)"],
        "rows": [list(row) for row in data],
    }


def _water_use_chart(data) -> go.Figure:
    periods, values = zip(*data, strict=True)
    fig = go.Figure(
        go.Scatter(x=periods, y=values, mode="lines+markers", line={"color": "#246487"})
    )
    fig.update_layout(
        template="simple_white",
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        title={"text": "Daily water use at the depot", "x": 0.08},
        xaxis={
            "title": "Day of the week",
            "tickmode": "array",
            "tickvals": list(periods),
            "tickangle": 0,
        },
        yaxis_title="Water use (m³)",
        margin={"l": 68, "r": 28, "t": 80, "b": 65},
    )
    return fig


def make_before(data) -> go.Figure:
    fig = _water_use_chart(data)
    fig.update_xaxes(autorange="reversed", ticks="inside", ticklen=14)
    fig.update_yaxes(tick0=0, dtick=1, ticks="inside", ticklen=14)
    return fig


def make_after(data) -> go.Figure:
    fig = _water_use_chart(data)
    fig.update_xaxes(ticks="outside", ticklen=5)
    fig.update_yaxes(tick0=0, dtick=5, ticks="outside", ticklen=5)
    return fig


EXAMPLE = {
    "source": "Illustrative water meter readings for one week at a maintenance depot.",
    "question": "On which day did the depot use the most water?",
    "book": {"quote": "the tick marks are outside of the rectangle", "page": 16},
    "before": {
        "caption": (
            "Days run from right to left and long ticks crowd the plot. The vertical scale labels "
            "each cubic meter."
        ),
        "summary": "Water use peaks at 129 cubic meters on day 4 and ends at 119 on day 7.",
    },
    "after": {
        "caption": (
            "Days run from left to right, ticks point outward, and vertical labels are five cubic "
            "meters apart."
        ),
        "summary": "Water use peaks at 129 cubic meters on day 4 and ends at 119 on day 7.",
    },
}
