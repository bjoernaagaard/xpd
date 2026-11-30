import plotly.graph_objects as go


def load_data():
    return [
        (0, 0),
        (2, 2),
        (4, 4),
        (6, 6),
        (8, 8),
        (10, 10),
    ]


def value_table(data):
    return {"columns": ["East offset (m)", "North offset (m)"], "rows": [list(row) for row in data]}


def ramp_alignment(data):
    east, north = zip(*data, strict=True)
    fig = go.Figure(go.Scatter(x=east, y=north, mode="lines+markers", line_color="#356890"))
    fig.update_layout(
        template="simple_white",
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        title="Ramp alignment in plan view",
        height=370,
        xaxis={"title": "East offset (m)", "range": [-1, 11], "dtick": 2},
        yaxis={"title": "North offset (m)", "range": [-1, 11], "dtick": 2},
        margin={"l": 72, "r": 24, "t": 56, "b": 60},
    )
    return fig


def make_before(data) -> go.Figure:
    return ramp_alignment(data)


def make_after(data) -> go.Figure:
    fig = ramp_alignment(data)
    fig.update_layout(
        xaxis={"constrain": "domain"},
        yaxis={"scaleanchor": "x", "scaleratio": 1, "constrain": "domain"},
    )
    return fig


EXAMPLE = {
    "source": "Illustrative survey points along the centerline of an access ramp in plan view.",
    "question": "At what angle does the ramp run relative to east?",
    "book": {"quote": "the grid spacings for the two axes should be equal", "page": 15},
    "before": {
        "caption": (
            "The wide plot stretches the east direction and makes the ramp appear to turn less "
            "than 45 degrees."
        ),
        "summary": "The ramp runs 10 meters east and 10 meters north.",
    },
    "after": {
        "caption": (
            "Both axes assign the same physical length to each meter, preserving the angle in "
            "plan view."
        ),
        "summary": "Equal 10 meter offsets put the ramp at 45 degrees to east.",
    },
}
