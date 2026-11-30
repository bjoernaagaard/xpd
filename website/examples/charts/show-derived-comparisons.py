import plotly.graph_objects as go


def load_data():
    return [
        ("Ash", 120, 108),
        ("Birch", 180, 172),
        ("Cedar", 150, 128),
        ("Elm", 160, 154),
        ("Pine", 200, 190),
    ]


def value_table(data):
    return {
        "columns": ["Plant", "Target output (units)", "Actual output (units)"],
        "rows": [list(row) for row in data],
    }


def _output_chart_layout(fig, title: str, axis_title: str, upper_limit: int) -> go.Figure:
    fig.update_layout(
        template="simple_white",
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        title={"text": title, "x": 0.08},
        xaxis={"title": axis_title, "range": [0, upper_limit]},
        yaxis={"autorange": "reversed"},
        margin={"l": 78, "r": 30, "t": 90, "b": 62},
    )
    return fig


def make_before(data) -> go.Figure:
    plants, targets, actuals = zip(*data, strict=True)
    fig = go.Figure(
        [
            go.Bar(x=targets, y=plants, orientation="h", name="Target", marker_color="#919faa"),
            go.Bar(x=actuals, y=plants, orientation="h", name="Actual", marker_color="#246487"),
        ]
    )
    fig.update_layout(barmode="group", legend={"orientation": "h", "x": 0, "y": 1.02})
    return _output_chart_layout(fig, "Production targets and actual output", "Units", 220)


def make_after(data) -> go.Figure:
    shortfalls = sorted(
        ((plant, target - actual) for plant, target, actual in data),
        key=lambda row: row[1],
        reverse=True,
    )
    plants, gaps = zip(*shortfalls, strict=True)
    fig = go.Figure(
        go.Bar(
            x=gaps,
            y=plants,
            orientation="h",
            marker_color="#246487",
            texttemplate="%{x}",
            textposition="outside",
        )
    )
    return _output_chart_layout(fig, "Production shortfall by plant", "Units below target", 26)


EXAMPLE = {
    "source": "Illustrative production targets and actual output for five plants.",
    "question": "Which plant missed its target by the most units?",
    "book": {"quote": "accompany such judgments with appropriate numerical measures.", "page": 257},
    "before": {
        "caption": (
            "Paired bars show the target and actual output, leaving readers to subtract one from "
            "the other for each plant."
        ),
        "summary": (
            "Cedar produced 128 units against a target of 150, while Ash produced 108 against a "
            "target of 120."
        ),
    },
    "after": {
        "caption": (
            "One bar per plant shows the shortfall in units, sorted from largest to smallest."
        ),
        "summary": "Cedar had the largest shortfall at 22 units, followed by Ash at 12.",
    },
}
