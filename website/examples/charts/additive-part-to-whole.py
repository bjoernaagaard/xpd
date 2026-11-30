import plotly.graph_objects as go


def load_data():
    return [
        ("Car", 42),
        ("Bus", 31),
        ("Walking", 26),
        ("Bicycle", 19),
        ("Train", 14),
    ]


def value_table(data):
    return {"columns": ["Commute mode", "Respondents (%)"], "rows": [list(row) for row in data]}


def make_before(data) -> go.Figure:
    modes, percentages = zip(*data, strict=True)
    fig = go.Figure(
        go.Pie(
            labels=modes,
            values=percentages,
            texttemplate="%{label}<br>%{value}%",
            textposition="outside",
            hovertemplate="%{label}: %{value}%<extra></extra>",
            marker_colors=["#356890", "#5583a5", "#76a0ba", "#97b7c9", "#bfd3df"],
        )
    )
    fig.update_layout(
        template="simple_white",
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        title="Share of commuters by mode",
        showlegend=False,
        margin={"l": 48, "r": 48, "t": 56, "b": 40},
    )
    return fig


def make_after(data) -> go.Figure:
    modes, percentages = zip(*sorted(data, key=lambda row: -row[1]), strict=True)
    fig = go.Figure(
        go.Bar(
            x=percentages,
            y=modes,
            orientation="h",
            marker_color="#356890",
            text=[f"{value}%" for value in percentages],
            textposition="outside",
            hovertemplate="%{y}: %{x}%<extra></extra>",
        )
    )
    fig.update_layout(
        template="simple_white",
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        title={
            "text": "Commute modes selected",
            "subtitle": {"text": "Respondents could select multiple categories."},
        },
        xaxis={"title": "Respondents (%)", "range": [0, 55], "dtick": 10},
        yaxis_autorange="reversed",
        margin={"l": 80, "r": 28, "t": 78, "b": 60},
    )
    return fig


EXAMPLE = {
    "source": "Illustrative survey of 100 commuters who could select all modes used in a week.",
    "question": "Which commute modes did respondents use most often?",
    "book": {"quote": "to show amounts, we can group or stack", "page": 38},
    "before": {
        "caption": "A pie treats overlapping responses as exclusive slices of one whole.",
        "summary": "The five slice labels add up to 132 percent.",
    },
    "after": {
        "caption": (
            "Sorted bars show each mode as a share of respondents, with the multiple response "
            "rule stated above the plot."
        ),
        "summary": "Car led at 42 percent, followed by bus at 31 percent.",
    },
}
