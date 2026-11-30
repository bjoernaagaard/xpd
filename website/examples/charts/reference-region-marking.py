import plotly.graph_objects as go


def load_data():
    return [
        ("Mon", 4.1),
        ("Tue", 4.7),
        ("Wed", 5.2),
        ("Thu", 5.8),
        ("Fri", 4.8),
        ("Sat", 3.9),
        ("Sun", 4.2),
    ]


def value_table(data):
    return {
        "columns": ["Day", "Storage temperature (°C)"],
        "rows": [list(row) for row in data],
    }


def _cold_room_temperature_chart(data) -> go.Figure:
    periods, values = zip(*data, strict=True)
    fig = go.Figure(
        go.Scatter(x=periods, y=values, mode="lines+markers", line={"color": "#246487"})
    )
    fig.update_layout(
        template="simple_white",
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        title={"text": "Daily cold room temperature", "x": 0.08},
        xaxis={"title": "Day", "tickmode": "array", "tickvals": list(periods), "tickangle": 0},
        yaxis_title="Storage temperature (°C)",
        margin={"l": 68, "r": 28, "t": 80, "b": 65},
    )
    fig.update_yaxes(range=[1.5, 6.5], dtick=1)
    fig.update_layout(title_subtitle_text="Operating range: 2 to 5 °C")
    return fig


def make_before(data) -> go.Figure:
    return _cold_room_temperature_chart(data)


def make_after(data) -> go.Figure:
    fig = _cold_room_temperature_chart(data)
    fig.add_hrect(
        y0=2,
        y1=5,
        fillcolor="#dcebe3",
        line_width=0,
        layer="below",
    )
    for limit in (2, 5):
        fig.add_hline(y=limit, line_color="#628675", line_width=1, layer="below")
    return fig


EXAMPLE = {
    "source": (
        "Illustrative daily cold room readings and a specified operating range of 2 to 5 degrees "
        "Celsius."
    ),
    "question": "Which days exceeded the upper operating limit?",
    "book": {"quote": "works even better to mark entire reference regions.", "page": 229},
    "before": {
        "caption": (
            "The subtitle gives the limits, leaving readers to carry them down to the scale and "
            "compare each point."
        ),
        "summary": (
            "Wednesday reached 5.2 degrees Celsius and Thursday reached 5.8, both above the 5 "
            "degree upper limit."
        ),
    },
    "after": {
        "caption": (
            "A shaded band shows the full operating range and its boundaries on the same scale as "
            "the readings."
        ),
        "summary": (
            "Wednesday reached 5.2 degrees Celsius and Thursday reached 5.8, both above the 5 "
            "degree upper limit."
        ),
    },
}
