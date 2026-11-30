import plotly.graph_objects as go


def load_data():
    return [
        ("Jan", 2),
        ("Feb", 14),
        ("Mar", 2),
        ("Apr", 3),
        ("May", 12),
        ("Jun", 3),
        ("Jul", 2),
        ("Aug", 14),
        ("Sep", 2),
        ("Oct", 4),
        ("Nov", 10),
        ("Dec", 4),
    ]


def value_table(data):
    return {"columns": ["Month", "Missed collection routes"], "rows": [list(row) for row in data]}


def make_before(data) -> go.Figure:
    quarters = ["Jan to Mar", "Apr to Jun", "Jul to Sep", "Oct to Dec"]
    quarterly_means = [
        sum(misses for _, misses in data[start : start + 3]) / 3 for start in range(0, len(data), 3)
    ]
    fig = go.Figure(go.Bar(x=quarters, y=quarterly_means, marker_color="#356890"))
    fig.update_layout(
        template="simple_white",
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        title="Average monthly collection misses by quarter",
        yaxis={"title": "Missed routes per month", "range": [0, 16], "dtick": 4},
        margin={"l": 76, "r": 24, "t": 56, "b": 52},
    )
    return fig


def make_after(data) -> go.Figure:
    months, misses = zip(*data, strict=True)
    fig = go.Figure(go.Scatter(x=months, y=misses, mode="lines+markers", line_color="#356890"))
    fig.update_layout(
        template="simple_white",
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        title="Missed collection routes by month",
        yaxis={"title": "Missed routes", "range": [0, 16], "dtick": 4},
        xaxis_tickangle=0,
        margin={"l": 76, "r": 24, "t": 56, "b": 52},
    )
    return fig


EXAMPLE = {
    "source": "Illustrative monthly records from a municipal waste collection service.",
    "question": "In which months were missed collection routes most frequent?",
    "book": {"quote": "An overall index summarizing the damage is needed.", "page": 41},
    "before": {
        "caption": "Quarterly averages flatten recurring peaks in the monthly records.",
        "summary": "All four quarters averaged six missed routes per month.",
    },
    "after": {
        "caption": "Monthly values expose the peaks within each quarter.",
        "summary": (
            "February and August each had 14 missed routes, and their neighboring months each had "
            "two."
        ),
    },
}
