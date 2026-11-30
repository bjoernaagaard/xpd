import plotly.graph_objects as go


def load_data():
    return [
        ("Harbor", 400, 24),
        ("Hill", 100, 17),
        ("Market", 300, 21),
        ("Park", 180, 18),
        ("Station", 500, 25),
    ]


def value_table(data):
    return {
        "columns": ["Outlet", "Orders", "Late orders"],
        "rows": [list(row) for row in data],
    }


def _late_order_chart(outlets, values, axis_title, axis_range, tickformat) -> go.Figure:
    fig = go.Figure(go.Bar(x=values, y=outlets, orientation="h", marker_color="#246487"))
    fig.update_layout(
        template="simple_white",
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        title={"text": "Late orders by outlet", "x": 0.08},
        xaxis={"title": axis_title, "range": axis_range, "tickformat": tickformat},
        yaxis={"autorange": "reversed"},
        margin={"l": 82, "r": 28, "t": 72, "b": 64},
    )
    return fig


def make_before(data) -> go.Figure:
    outlets, _, late_orders = zip(*data, strict=True)
    return _late_order_chart(outlets, late_orders, "Number of late orders", [0, 30], "d")


def make_after(data) -> go.Figure:
    ranked_rates = sorted(
        ((outlet, late / orders) for outlet, orders, late in data),
        key=lambda row: row[1],
        reverse=True,
    )
    outlets, rates = zip(*ranked_rates, strict=True)
    fig = _late_order_chart(
        outlets, rates, "Share of each outlet's orders that were late", [0, 0.2], ".0%"
    )
    fig.update_layout(title_text="Where was an order most likely to be late?")
    return fig


EXAMPLE = {
    "source": (
        "Illustrative order totals from five outlets and an example task walk-through using the "
        "same data."
    ),
    "question": "At which outlet was an individual order most likely to be late?",
    "book": {"quote": "Graphing data should be an iterative, experimental process.", "page": 112},
    "before": {
        "caption": (
            "Try answering the reader's question from the counts. Station looks like the answer "
            "because its bar is longest, even though it has the lowest late order rate."
        ),
        "summary": "Station had the most late orders at 25, while Hill had 17.",
    },
    "after": {
        "caption": (
            "Repeat the question with rates calculated per outlet. The longest bar now answers the "
            "question about an individual order."
        ),
        "summary": (
            "Hill was highest at 17 of 100 orders, or 17 percent, while Station was lowest at 25 "
            "of 500, or 5 percent."
        ),
    },
}
