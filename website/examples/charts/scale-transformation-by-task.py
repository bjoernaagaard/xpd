import plotly.graph_objects as go


FONT = {"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"}


def load_data():
    return [
        (0, 50),
        (1, 100),
        (2, 200),
        (3, 400),
        (4, 800),
        (5, 1600),
        (6, 3200),
    ]


def value_table(data):
    return {
        "columns": ["Day", "Active cultures"],
        "rows": [list(row) for row in data],
    }


def _culture_growth(data):
    days, counts = zip(*data, strict=True)
    fig = go.Figure(
        go.Scatter(
            x=days,
            y=counts,
            mode="lines+markers",
            line={"color": "#24688c"},
            hovertemplate="Day %{x}: %{y:,} active cultures<extra></extra>",
        )
    )
    fig.update_layout(
        template="simple_white",
        font=FONT,
        title="Active cultures by day",
        xaxis={"title": "Day", "dtick": 1},
        yaxis_title="Active cultures",
        margin={"l": 96, "r": 24, "t": 60, "b": 60},
    )
    return fig


def make_before(data) -> go.Figure:
    fig = _culture_growth(data)
    fig.update_yaxes(rangemode="tozero")
    return fig


def make_after(data) -> go.Figure:
    fig = _culture_growth(data)
    counts = [count for _, count in data]
    fig.update_yaxes(
        type="log",
        title="Active cultures (log scale)",
        tickvals=counts,
        ticktext=[f"{count:,}" for count in counts],
    )
    return fig


EXAMPLE = {
    "source": "Illustrative culture counts at daily checkpoints in a lab growth experiment.",
    "question": "Did the culture count double at a steady daily rate?",
    "book": {"quote": "y axis is logarithmic and the x axis", "page": 155},
    "before": {
        "caption": "The linear axis compresses the early counts. Later increases look faster because each doubling adds more cultures.",
        "summary": "The count rises from 50 on day 0 to 3,200 on day 6, doubling each day.",
    },
    "after": {
        "caption": "The logarithmic axis spaces successive doublings equally. The straight line makes the steady proportional growth visible.",
        "summary": "The count rises from 50 on day 0 to 3,200 on day 6, doubling each day.",
    },
}
