import plotly.graph_objects as go


def load_data():
    """Return on-time and total delivery counts for five depots."""
    return [
        ("Central", 184, 200),
        ("North", 45, 50),
        ("Harbor", 25, 30),
        ("East", 9, 10),
        ("West", 7, 8),
    ]


def value_table(data):
    return {
        "columns": ["Depot", "On-time deliveries", "Total deliveries"],
        "rows": [list(row) for row in data],
    }


def _delivery_rate_figure(fig, depots, subtitle):
    fig.update_layout(
        template="simple_white",
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        title={"text": "On-time deliveries by depot", "subtitle": {"text": subtitle}},
        xaxis={
            "title": "Share delivered on time",
            "tickformat": ".0%",
            "range": [0, 1],
            "dtick": 0.25,
        },
        yaxis={
            "type": "category",
            "categoryorder": "array",
            "categoryarray": depots,
            "autorange": "reversed",
        },
        margin={"l": 140, "r": 24, "t": 78, "b": 60},
    )
    return fig


def make_before(data) -> go.Figure:
    depots = [depot for depot, _, _ in data]
    fig = go.Figure(
        go.Bar(
            x=[on_time / total for _, on_time, total in data],
            y=depots,
            orientation="h",
            marker_color="#347a9c",
            hovertemplate="%{y}<br>%{x:.0%} on time<extra></extra>",
        )
    )
    return _delivery_rate_figure(fig, depots, "Share of deliveries that arrived on time")


def make_after(data) -> go.Figure:
    minimum_deliveries = 20
    labels = [f"{depot} ({total} deliveries)" for depot, _, total in data]
    fig = go.Figure(
        go.Bar(
            x=[
                on_time / total if total >= minimum_deliveries else None
                for _, on_time, total in data
            ],
            y=labels,
            orientation="h",
            marker_color="#347a9c",
            hovertemplate="%{y}<br>%{x:.0%} on time<extra></extra>",
        )
    )
    for label, (_, _, total) in zip(labels, data, strict=True):
        if total < minimum_deliveries:
            fig.add_annotation(
                x=0.02, y=label, text="Rate withheld", xanchor="left", showarrow=False
            )
    return _delivery_rate_figure(
        fig,
        labels,
        f"Rates are shown for depots with at least {minimum_deliveries} deliveries.",
    )


EXAMPLE = {
    "source": "Illustrative delivery records for five depots.",
    "question": "Which depots have enough deliveries to report an on-time rate?",
    "book": {"quote": "a lower limit specified in the headnote", "page": 246},
    "before": {
        "caption": (
            "Showing rates alone gives a depot with 10 deliveries the same visual weight as a "
            "depot with 200."
        ),
        "summary": (
            "North and East both show 90 percent on-time delivery, and Central shows 92 percent."
        ),
    },
    "after": {
        "caption": (
            "The labels give the delivery counts, and the chart states the minimum and flags "
            "withheld rates."
        ),
        "summary": (
            "North reports 90 percent from 50 deliveries, while East's rate is withheld because "
            "it had 10 deliveries."
        ),
    },
}
