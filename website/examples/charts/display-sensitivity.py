import plotly.graph_objects as go


def load_data():
    return [
        (12, -1800),
        (15, -900),
        (18, 0),
        (21, 900),
        (24, 1800),
    ]


def value_table(data):
    return {
        "columns": ["Electricity price (cents per kWh)", "Annual net savings (dollars)"],
        "rows": [list(row) for row in data],
    }


def make_before(data) -> go.Figure:
    _, savings = data[-1]
    fig = go.Figure(go.Bar(x=["Heat pump"], y=[savings], marker_color="#356890"))
    fig.update_layout(
        template="simple_white",
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        title="Estimated heat pump savings",
        yaxis={"title": "Annual net savings (dollars)", "range": [0, 2100]},
        margin={"l": 88, "r": 24, "t": 56, "b": 52},
    )
    return fig


def make_after(data) -> go.Figure:
    prices, savings = zip(*data, strict=True)
    fig = go.Figure(
        go.Scatter(
            x=prices,
            y=savings,
            mode="lines+markers",
            line_color="#356890",
            hovertemplate="%{x} cents per kWh: $%{y:,}<extra></extra>",
        )
    )
    fig.update_layout(
        template="simple_white",
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        title="Heat pump savings depend on the electricity price",
        xaxis={"title": "Electricity price (cents per kWh)", "tickvals": prices},
        yaxis={
            "title": "Annual net savings (dollars)",
            "range": [-2100, 2100],
            "zeroline": True,
            "zerolinecolor": "#9ca3af",
            "tickformat": ",d",
        },
        margin={"l": 88, "r": 24, "t": 56, "b": 60},
    )
    return fig


EXAMPLE = {
    "source": (
        "Illustrative heat pump with 30,000 kWh of annual electricity savings and 5,400 dollars "
        "in annualized costs."
    ),
    "question": "At what electricity price would the new heat pump pay for itself?",
    "book": {"quote": "Showing the sensitivity of results to alternative", "page": 113},
    "before": {
        "caption": "The single savings estimate hides the electricity price used to calculate it.",
        "summary": (
            "Estimated annual savings are 1,800 dollars at the undisclosed price of 24 cents per "
            "kWh."
        ),
    },
    "after": {
        "caption": (
            "The line shows savings for five electricity prices and crosses zero at the break "
            "even price."
        ),
        "summary": (
            "At 12 cents per kWh the estimate is a loss of 1,800 dollars, and at 18 cents it "
            "breaks even."
        ),
    },
}
