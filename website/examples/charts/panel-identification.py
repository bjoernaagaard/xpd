import plotly.graph_objects as go


def load_data():
    return [
        ("Jan", 38, 50),
        ("Feb", 40, 48),
        ("Mar", 35, 52),
        ("Apr", 43, 55),
        ("May", 45, 58),
        ("Jun", 42, 63),
    ]


def value_table(data):
    return {
        "columns": ["Month", "Walk-in repairs", "Scheduled repairs"],
        "rows": [list(row) for row in data],
    }


def _repair_panels(data, panel_titles) -> go.Figure:
    months, walk_in, scheduled = zip(*data, strict=True)
    fig = go.Figure()
    for index, (counts, title) in enumerate(zip((walk_in, scheduled), panel_titles, strict=True)):
        axis_suffix = "" if index == 0 else "2"
        fig.add_trace(
            go.Scatter(
                x=months,
                y=counts,
                mode="lines+markers",
                line={"color": "#246487"},
                xaxis=f"x{axis_suffix}",
                yaxis=f"y{axis_suffix}",
            )
        )
        fig.add_annotation(
            x=0 if index == 0 else 0.57,
            y=1.04,
            xref="paper",
            yref="paper",
            xanchor="left",
            yanchor="bottom",
            text=title,
            showarrow=False,
            font={"size": 15},
        )
    fig.update_layout(
        template="simple_white",
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        title={"text": "Monthly bicycle repairs", "x": 0.08},
        xaxis={"domain": [0, 0.43], "anchor": "y", "tickangle": 0},
        xaxis2={"domain": [0.57, 1], "anchor": "y2", "matches": "x", "tickangle": 0},
        yaxis={"title": "Repairs", "range": [30, 70], "dtick": 10},
        yaxis2={"anchor": "x2", "matches": "y", "dtick": 10},
        showlegend=False,
        margin={"l": 65, "r": 30, "t": 108, "b": 52},
    )
    return fig


def make_before(data) -> go.Figure:
    return _repair_panels(data, ("Repairs", "Repairs"))


def make_after(data) -> go.Figure:
    return _repair_panels(data, ("<b>A. Walk-in repairs</b>", "<b>B. Scheduled repairs</b>"))


EXAMPLE = {
    "source": "Illustrative monthly repair counts from a bicycle shop.",
    "question": "Which panel shows the 63 scheduled repairs in June?",
    "book": {
        "quote": "create individualized titles to differentiate them from one another",
        "page": 78,
    },
    "before": {
        "caption": (
            "Both panels have the same heading, so the reader cannot tell which repair group each "
            "represents."
        ),
        "summary": "June shows 42 walk-in repairs and 63 scheduled repairs.",
    },
    "after": {
        "caption": "Each heading gives the panel a letter and names its repair group.",
        "summary": "June shows 42 walk-in repairs and 63 scheduled repairs.",
    },
}
