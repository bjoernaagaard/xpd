import plotly.graph_objects as go


def load_data():
    return [
        ("Jan", 1680, 120),
        ("Feb", 1824, 120),
        ("Mar", 2040, 120),
        ("Apr", 2380, 140),
        ("May", 2520, 140),
        ("Jun", 2660, 140),
    ]


def value_table(data):
    return {
        "columns": ["Month", "Passengers", "Bus departures"],
        "rows": [list(row) for row in data],
    }


def _passenger_load_chart(data) -> go.Figure:
    months, passengers, departures = zip(*data, strict=True)
    loads = [count / trips for count, trips in zip(passengers, departures, strict=True)]
    fig = go.Figure(go.Scatter(x=months, y=loads, mode="lines+markers", line={"color": "#246487"}))
    fig.update_layout(
        template="simple_white",
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        title={"text": "Route 8 passenger load", "x": 0.08},
        yaxis_title="Passengers per departure",
        margin={"l": 72, "r": 28, "t": 70, "b": 90},
    )
    return fig


def make_before(data) -> go.Figure:
    return _passenger_load_chart(data)


def make_after(data) -> go.Figure:
    fig = _passenger_load_chart(data)
    fig.add_annotation(
        x=0,
        y=-0.22,
        xref="paper",
        yref="paper",
        xanchor="left",
        yanchor="top",
        text="Method: Monthly farebox boardings divided by departures in the dispatch log.",
        showarrow=False,
        font={"size": 12, "color": "#475569"},
    )
    return fig


EXAMPLE = {
    "source": "Illustrative farebox counts and dispatch totals for one bus route.",
    "question": "How is the monthly number of passengers per departure calculated?",
    "book": {"quote": "report those transformations in a footnote and", "page": 129},
    "before": {
        "caption": (
            "The unit names the ratio but leaves readers guessing which records supplied it or how "
            "it was calculated."
        ),
        "summary": "Passenger load rose from 14 per departure in January to 19 in June.",
    },
    "after": {
        "caption": (
            "The note names the farebox and dispatch records and states how the monthly ratio was "
            "calculated."
        ),
        "summary": (
            "June's 19 passengers per departure came from 2,660 boardings across 140 departures."
        ),
    },
}
