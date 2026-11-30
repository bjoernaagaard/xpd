import plotly.graph_objects as go


FONT = {"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"}


def load_data():
    return [
        ("Canal", 4, 5, 8, 3, 4, 4),
        ("Cedar", 6, 7, 4, 6, 5, 5),
        ("Depot", 13, 3, 5, 4, 14, 3),
        ("Elm", 5, 5, 4, 4, 6, 5),
        ("Hill", 7, 4, 9, 5, 7, 8),
        ("Lake", 4, 6, 6, 6, 3, 6),
        ("Market", 7, 5, 5, 5, 8, 4),
        ("Park", 5, 4, 7, 5, 5, 6),
        ("Spruce", 6, 8, 5, 7, 6, 5),
        ("Union", 5, 6, 6, 4, 5, 7),
    ]


def value_table(data):
    return {
        "columns": [
            "Site",
            "Slow check-in",
            "Incorrect order",
            "Late pickup",
            "Missing receipt",
            "Queue delay",
            "Refund delay",
        ],
        "rows": [list(row) for row in data],
    }


def _site_profiles(data, *, ordered):
    attributes = value_table(data)["columns"]
    indices = (1, 5, 2, 4, 3, 6) if ordered else (1, 2, 3, 4, 5, 6)
    dimensions = [
        {
            "label": attributes[index],
            "values": [row[index] for row in data],
            "range": [0, 16],
            "tickvals": [0, 4, 8, 12, 16],
        }
        for index in indices
    ]
    line = {"color": "#64748b"}
    if ordered:
        line = {
            "color": [int(site == "Depot") for site, *_ in data],
            "cmin": 0,
            "cmax": 1,
            "colorscale": [[0, "#cbd5e1"], [1, "#1d608a"]],
        }
    fig = go.Figure(
        go.Parcoords(
            dimensions=dimensions, line=line, labelfont={"size": 12}, tickfont={"size": 11}
        )
    )
    title = {"text": "Service issues by site"}
    if ordered:
        title["subtitle"] = {"text": "Depot in blue. Counts per 100 orders on every axis."}
    fig.update_layout(
        template="simple_white",
        font=FONT,
        title=title,
        margin={"l": 56, "r": 56, "t": 98, "b": 42},
    )
    return fig


def make_before(data) -> go.Figure:
    return _site_profiles(data, ordered=False)


def make_after(data) -> go.Figure:
    return _site_profiles(data, ordered=True)


EXAMPLE = {
    "source": "Illustrative service issue counts per 100 orders at ten pickup sites.",
    "question": "Does Depot stand out for check-in and queue delays or across the whole profile?",
    "book": {"quote": "Effective use with 13 items and 7 attributes.", "page": 165},
    "before": {
        "caption": "All sites use the same line color and related measures sit several axes apart. The Depot line gets lost where paths cross.",
        "summary": "Depot logged 13 slow check-ins, 14 queue delays and 3 refund delays per 100 orders.",
    },
    "after": {
        "caption": "Adjacent axes pair related issues. A blue line follows Depot across all six measures on the same scale.",
        "summary": "Depot logged 13 slow check-ins, 14 queue delays and 3 refund delays per 100 orders.",
    },
}
