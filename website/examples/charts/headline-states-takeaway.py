import plotly.graph_objects as go


def load_data():
    return [
        (2020, 61),
        (2021, 65),
        (2022, 70),
        (2023, 76),
        (2024, 81),
        (2025, 87),
    ]


def value_table(data):
    return {
        "columns": ["Year", "Homes connected (%)"],
        "rows": [list(row) for row in data],
    }


def _broadband_coverage_chart(data) -> go.Figure:
    periods, values = zip(*data, strict=True)
    fig = go.Figure(
        go.Scatter(x=periods, y=values, mode="lines+markers", line={"color": "#246487"})
    )
    fig.update_layout(
        template="simple_white",
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        title={"text": "Home broadband connections", "x": 0.08},
        xaxis={"title": "Year", "tickmode": "array", "tickvals": list(periods), "tickangle": 0},
        yaxis_title="Homes connected (%)",
        margin={"l": 68, "r": 28, "t": 80, "b": 65},
    )
    return fig


def make_before(data) -> go.Figure:
    return _broadband_coverage_chart(data)


def make_after(data) -> go.Figure:
    fig = _broadband_coverage_chart(data)
    fig.update_layout(title_text="Broadband coverage rose from 61% to 87%")
    return fig


EXAMPLE = {
    "source": "Illustrative year-end figures for home broadband connections in one county.",
    "question": "How much did broadband coverage grow from 2020 to 2025?",
    "book": {"quote": "use this space for an action title.", "page": 139},
    "before": {
        "caption": "The headline names the subject and leaves the reader to find the change.",
        "summary": (
            "Broadband coverage rose from 61 percent in 2020 to 87 percent in 2025, a gain of 26 "
            "percentage points."
        ),
    },
    "after": {
        "caption": (
            "The headline states the starting and ending coverage so the trend is clear on first "
            "reading."
        ),
        "summary": (
            "Broadband coverage rose from 61 percent in 2020 to 87 percent in 2025, a gain of 26 "
            "percentage points."
        ),
    },
}
