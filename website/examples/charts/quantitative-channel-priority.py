import plotly.graph_objects as go


FONT = {"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"}


def load_data():
    return [
        ("Central", 82),
        ("East", 86),
        ("Harbor", 88),
        ("North", 90),
        ("West", 92),
    ]


def value_table(data):
    return {
        "columns": ["Hub", "Parcels per hour"],
        "rows": [list(row) for row in data],
    }


def make_before(data) -> go.Figure:
    hubs, rates = zip(*data, strict=True)
    fig = go.Figure(
        go.Scatter(
            x=hubs,
            y=[0] * len(hubs),
            mode="markers",
            marker={"size": rates, "sizemode": "area", "sizeref": 0.06, "color": "#2877a0"},
            customdata=rates,
            hovertemplate="%{x}: %{customdata} parcels per hour<extra></extra>",
        )
    )
    fig.update_layout(
        template="simple_white",
        font=FONT,
        title="Parcel throughput by hub",
        xaxis={"tickangle": 0},
        yaxis={"visible": False, "range": [-1, 1]},
        margin={"l": 44, "r": 44, "t": 56, "b": 48},
    )
    return fig


def make_after(data) -> go.Figure:
    hubs, rates = zip(*sorted(data, key=lambda row: row[1]), strict=True)
    fig = go.Figure(
        go.Scatter(
            x=rates,
            y=hubs,
            mode="markers+text",
            marker={"size": 10, "color": "#2877a0"},
            text=rates,
            textposition="middle right",
            hovertemplate="%{y}: %{x} parcels per hour<extra></extra>",
        )
    )
    fig.update_layout(
        template="simple_white",
        font=FONT,
        title="Parcel throughput by hub",
        xaxis={"title": "Parcels per hour", "range": [80, 95], "dtick": 5},
        yaxis={"categoryorder": "array", "categoryarray": hubs},
        margin={"l": 80, "r": 24, "t": 56, "b": 64},
    )
    return fig


EXAMPLE = {
    "source": "Illustrative hourly throughput at five parcel hubs.",
    "question": "How close are the Harbor and North hubs in parcels processed per hour?",
    "book": {"quote": "better at judging position than symbol size, correlations", "page": 121},
    "before": {
        "caption": "Readers have to judge small differences in circle area to compare throughput.",
        "summary": "Harbor processes 88 parcels per hour and North processes 90.",
    },
    "after": {
        "caption": "Dots share one horizontal scale, and labels give the exact rates beside the dots.",
        "summary": "Harbor processes 88 parcels per hour and North processes 90.",
    },
}
