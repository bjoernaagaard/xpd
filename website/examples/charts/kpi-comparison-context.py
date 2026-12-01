import plotly.graph_objects as go
from plotly.subplots import make_subplots

FONT = {"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"}


def load_data():
    return [
        ("North", 736, 800),
        ("South", 612, 560),
        ("East", 498, 520),
        ("West", 455, 410),
        ("Central", 389, 450),
        ("Islands", 142, 130),
        ("Export", 301, 300),
        ("Online", 874, 780),
    ]


def value_table(data):
    return {
        "columns": ["Region", "Sales (thousand dollars)", "Target (thousand dollars)"],
        "rows": [list(row) for row in data],
    }


def make_before(data) -> go.Figure:
    fig = make_subplots(rows=2, cols=4, specs=[[{"type": "indicator"}] * 4] * 2)
    for index, (region, sales, _) in enumerate(data):
        fig.add_trace(
            go.Indicator(mode="number", value=sales, title={"text": region}),
            row=index // 4 + 1,
            col=index % 4 + 1,
        )
    fig.update_layout(
        template="simple_white",
        font=FONT,
        title={"text": "Quarter-to-date sales by region, thousand dollars", "x": 0.02},
        height=420,
        margin={"l": 24, "r": 24, "t": 84, "b": 24},
    )
    return fig


def make_after(data) -> go.Figure:
    ordered = sorted(data, key=lambda row: row[1] - row[2], reverse=True)
    regions = [row[0] for row in ordered]
    fig = go.Figure()
    fig.add_bar(
        y=regions,
        x=[row[1] for row in ordered],
        orientation="h",
        marker={"color": "#9fb6c6"},
        width=0.55,
        hovertemplate="%{y}: %{x} thousand dollars<extra></extra>",
    )
    fig.add_scatter(
        y=regions,
        x=[row[2] for row in ordered],
        mode="markers",
        marker={"symbol": "line-ns", "size": 22, "line": {"color": "#1f2937", "width": 3}},
        hovertemplate="%{y} target: %{x} thousand dollars<extra></extra>",
    )
    for region, sales, target in ordered:
        fig.add_annotation(
            x=max(sales, target),
            y=region,
            text=f"{sales - target:+d}",
            xanchor="left",
            xshift=10,
            showarrow=False,
        )
    fig.add_annotation(
        x=ordered[-1][2],
        y=regions[-1],
        text="Target",
        yshift=22,
        showarrow=False,
    )
    fig.update_layout(
        template="simple_white",
        font=FONT,
        title={"text": "Quarter-to-date sales against target, thousand dollars", "x": 0.02},
        xaxis={"title": "Sales (thousand dollars)", "rangemode": "tozero"},
        yaxis={"automargin": True},
        showlegend=False,
        height=420,
        margin={"l": 72, "r": 48, "t": 84, "b": 56},
    )
    return fig


EXAMPLE = {
    "source": "Illustrative quarter-to-date sales and targets for eight sales regions.",
    "question": "Which regions are behind their sales target?",
    "book": {
        "quote": "Supplying the right context for key measures makes the difference between numbers that just sit there",
        "page": 43,
    },
    "before": {
        "caption": "Eight big numbers give sales for each region with no target, so the reader "
        "cannot tell good from bad.",
        "summary": "North sold 736 thousand dollars and Central sold 389 thousand dollars.",
    },
    "after": {
        "caption": "Each bar carries a target mark and the gap to target, sorted from the "
        "largest shortfall to the largest surplus.",
        "summary": "North is 64 thousand dollars behind target and Central is 61 behind, while "
        "Online is 94 ahead.",
    },
}
