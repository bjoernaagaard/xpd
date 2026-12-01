import plotly.graph_objects as go

TARGET = 99.5


def load_data():
    return [
        ("Checkout", 99.97),
        ("Search", 99.93),
        ("Login", 99.91),
        ("Catalog", 99.88),
        ("Recommendations", 99.74),
        ("Reviews", 99.71),
        ("Notifications", 99.62),
        ("Payments", 98.84),
        ("Image service", 99.95),
        ("Shipping quotes", 99.83),
    ]


def value_table(data):
    return {"columns": ["Service", "Uptime this month (%)"], "rows": [list(row) for row in data]}


def _uptime_bars(data, colors, notes) -> go.Figure:
    ordered = sorted(data, key=lambda row: row[1])
    fig = go.Figure(
        go.Bar(
            y=[row[0] for row in ordered],
            x=[round(100 - row[1], 2) for row in ordered],
            orientation="h",
            marker={"color": [colors(row[1]) for row in ordered]},
            width=0.6,
            hovertemplate="%{y}: %{x} percent downtime<extra></extra>",
        )
    )
    for service, uptime in ordered:
        note = notes(uptime)
        if note:
            fig.add_annotation(
                x=100 - uptime, y=service, text=note, xanchor="left", xshift=8, showarrow=False
            )
    fig.update_layout(
        template="simple_white",
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        title={"text": "Downtime by service this month", "x": 0.02},
        xaxis={"title": "Downtime (percent of the month)", "range": [0, 1.45]},
        yaxis={"automargin": True},
        showlegend=False,
        height=440,
        margin={"l": 72, "r": 32, "t": 84, "b": 56},
    )
    return fig


def _three_levels(uptime):
    if uptime >= 99.9:
        return "#0072b2"
    return "#e69f00" if uptime >= TARGET else "#cc79a7"


def _status_word(uptime):
    if uptime >= 99.9:
        return "OK"
    return "Watch" if uptime >= TARGET else "Critical"


def make_before(data) -> go.Figure:
    return _uptime_bars(data, _three_levels, _status_word)


def make_after(data) -> go.Figure:
    return _uptime_bars(
        data,
        lambda uptime: "#b8c2c9" if uptime >= TARGET else "#d55e00",
        lambda uptime: "" if uptime >= TARGET else "Below the 99.5 percent uptime target",
    )


EXAMPLE = {
    "source": "Illustrative monthly uptime for ten services of an online store.",
    "question": "Which service missed its uptime target this month?",
    "book": {
        "quote": "If everything's fine, you don't need to draw attention to the data.",
        "page": 132,
    },
    "before": {
        "caption": "Every bar carries one of three status colors and a status word, so the "
        "one failing service competes with nine marks that need no action.",
        "summary": "Payments was down 1.16 percent of the month and every other service was "
        "down less than 0.4 percent.",
    },
    "after": {
        "caption": "Services inside the target are gray, and one accent color and one note "
        "mark the service below it.",
        "summary": "Payments was down 1.16 percent of the month, more than the 0.5 percent "
        "the target allows.",
    },
}
