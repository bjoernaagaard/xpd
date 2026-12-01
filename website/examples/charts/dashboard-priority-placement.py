import plotly.graph_objects as go
from plotly.subplots import make_subplots

WEEKS = list(range(1, 13))
NAMES = ("Cash on hand", "Site visits", "Newsletter signups", "Office supply spend")


def load_data():
    return [
        ("Cash on hand", [412, 398, 380, 371, 350, 322, 301, 276, 255, 231, 204, 180]),
        ("Site visits", [52, 55, 51, 58, 60, 57, 62, 64, 61, 66, 68, 70]),
        ("Newsletter signups", [14, 15, 13, 16, 18, 17, 16, 19, 21, 20, 22, 23]),
        ("Office supply spend", [3, 4, 3, 5, 4, 3, 4, 4, 5, 3, 4, 4]),
    ]


def value_table(data):
    return {
        "columns": ["Week", *NAMES],
        "rows": [[week, *(values[week - 1] for _, values in data)] for week in WEEKS],
    }


def _weekly_dashboard(data, *, specs, cells, heights) -> go.Figure:
    fig = make_subplots(
        rows=2,
        cols=3,
        specs=specs,
        row_heights=heights,
        subplot_titles=[f"<b>{data[index][0]}</b>" for index in sorted(cells, key=cells.get)],
        vertical_spacing=0.2,
        horizontal_spacing=0.08,
    )
    for index, (row, col) in cells.items():
        key = index == 0
        fig.add_trace(
            go.Scatter(
                x=WEEKS,
                y=data[index][1],
                mode="lines+markers",
                line={"color": "#246487" if key else "#7d8b95", "width": 3 if key else 2},
            ),
            row=row,
            col=col,
        )
    fig.update_xaxes(dtick=2, tickangle=0)
    fig.update_yaxes(rangemode="tozero")
    fig.update_layout(
        template="simple_white",
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        title={"text": "Weekly company measures, thousands", "x": 0.02},
        showlegend=False,
        height=560,
        margin={"l": 56, "r": 24, "t": 96, "b": 40},
    )
    return fig


def make_before(data) -> go.Figure:
    return _weekly_dashboard(
        data,
        specs=[[{}, {}, {}], [{}, None, None]],
        cells={3: (1, 1), 1: (1, 2), 2: (1, 3), 0: (2, 1)},
        heights=[0.5, 0.5],
    )


def make_after(data) -> go.Figure:
    return _weekly_dashboard(
        data,
        specs=[[{"colspan": 3}, None, None], [{}, {}, {}]],
        cells={0: (1, 1), 1: (2, 1), 2: (2, 2), 3: (2, 3)},
        heights=[0.6, 0.4],
    )


EXAMPLE = {
    "source": "Illustrative weekly measures for a small company over twelve weeks.",
    "question": "Which measure needs attention first?",
    "book": {"quote": "The most important data ought to be prominent.", "page": 56},
    "before": {
        "caption": "Office supply spend takes the top left and cash on hand sits in the "
        "bottom row at the same size as the rest.",
        "summary": "Cash on hand fell from 412 thousand to 180 thousand in twelve weeks.",
    },
    "after": {
        "caption": "Cash on hand spans the top row in a heavier line, and the three supporting "
        "measures sit smaller below it.",
        "summary": "Cash on hand fell from 412 thousand to 180 thousand in twelve weeks.",
    },
}
