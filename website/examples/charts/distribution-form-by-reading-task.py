import plotly.graph_objects as go


def load_data():
    """Return individual fulfillment times in minutes."""
    return [11, 12, 12, 13, 13, 14, 14, 15, 15, 16, 35, 36, 36, 37, 37, 38, 38, 39, 39, 40]


def value_table(data):
    return {
        "columns": ["Order", "Fulfillment time (minutes)"],
        "rows": [[index, minutes] for index, minutes in enumerate(data, start=1)],
    }


def _style_fulfillment_figure(fig, subtitle):
    fig.update_layout(
        template="simple_white",
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        title={"text": "Order fulfillment times", "subtitle": {"text": subtitle}},
        xaxis={"title": "Fulfillment time (minutes)", "range": [8, 43], "dtick": 5},
        margin={"l": 35, "r": 24, "t": 74, "b": 62},
    )
    return fig


def make_before(data) -> go.Figure:
    fig = go.Figure(
        go.Box(
            x=data,
            boxpoints=False,
            orientation="h",
            marker_color="#22628a",
            name="Orders",
        )
    )
    fig.update_yaxes(showticklabels=False, showline=False, ticks="")
    return _style_fulfillment_figure(fig, "Median and quartiles")


def make_after(data) -> go.Figure:
    stack = {}
    for minutes in data:
        stack[minutes] = stack.get(minutes, 0) + 1
    dots = [
        (minutes, level)
        for minutes, count in sorted(stack.items())
        for level in range(1, count + 1)
    ]
    minutes, levels = zip(*dots, strict=True)
    fig = go.Figure(
        go.Scatter(
            x=minutes,
            y=levels,
            mode="markers",
            marker={"color": "#22628a", "size": 9},
            hovertemplate="Order completed in %{x} minutes<extra></extra>",
        )
    )
    fig.update_yaxes(visible=False, range=[0.3, 3.1])
    return _style_fulfillment_figure(fig, "One dot per order")


EXAMPLE = {
    "source": "Illustrative fulfillment times for 20 orders.",
    "question": "Do completion times cluster around one duration or two?",
    "book": {"quote": "special emphasis should be given to the middle half", "page": 124},
    "before": {
        "caption": (
            "The box spans the gap between the two clusters and hides the gap within the middle "
            "half."
        ),
        "summary": (
            "The median is 25.5 minutes, between the shortest time of 11 minutes and the "
            "longest of 40."
        ),
    },
    "after": {
        "caption": "Stacking dots at each observed time makes the clusters and the gap visible.",
        "summary": "Ten orders took 11 to 16 minutes and ten took 35 to 40 minutes.",
    },
}
