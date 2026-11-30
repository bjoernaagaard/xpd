import plotly.graph_objects as go

Row = tuple[str, str, int]


def value_table(data: list[Row]) -> dict[str, list]:
    return {"columns": ["From", "To", "Parcels"], "rows": [list(row) for row in data]}


def _style_figure(fig: go.Figure, **layout: object) -> go.Figure:
    fig.update_layout(
        template="simple_white",
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        title={"text": "Parcel flow through sorting", "x": 0.02, "xanchor": "left"},
        margin={"l": 72, "r": 32, "t": 84, "b": 64},
        showlegend=False,
        **layout,
    )
    return fig


def load_data() -> list[Row]:
    return [
        ("Web orders", "Sorting", 60),
        ("Store orders", "Sorting", 40),
        ("Sorting", "City route", 65),
        ("Sorting", "Rural route", 25),
        ("Sorting", "Returns", 10),
    ]


def make_before(data: list[Row]) -> go.Figure:
    totals = {}
    for source, destination, count in data:
        if destination == "Sorting":
            totals[source] = count
            totals[destination] = totals.get(destination, 0) + count
        else:
            totals[destination] = count
    fig = go.Figure(
        go.Bar(
            x=list(totals.values()),
            y=list(totals),
            orientation="h",
            marker_color="#226391",
        )
    )
    return _style_figure(
        fig,
        xaxis={"title": "Parcels", "range": [0, 110]},
        yaxis={"autorange": "reversed", "automargin": True},
    )


def make_after(data: list[Row]) -> go.Figure:
    sources, destinations, counts = zip(*data, strict=True)
    labels = list(dict.fromkeys((*sources, *destinations)))
    indices = {label: index for index, label in enumerate(labels)}
    terminal_counts = {end: count for _, end, count in data if end not in sources}
    node_labels = [
        f"{label} ({terminal_counts[label]})" if label in terminal_counts else label
        for label in labels
    ]
    fig = go.Figure(
        go.Sankey(
            node={"label": node_labels, "color": "#226391", "pad": 24, "thickness": 18},
            link={
                "source": [indices[source] for source in sources],
                "target": [indices[destination] for destination in destinations],
                "value": counts,
                "color": "rgba(34, 99, 145, 0.32)",
                "hovertemplate": (
                    "%{source.label} to %{target.label}: %{value} parcels<extra></extra>"
                ),
            },
        )
    )
    return _style_figure(fig, height=360)


EXAMPLE = {
    "source": "Illustrative data for parcel counts at a distribution depot.",
    "question": "How many parcels went from sorting to the rural route?",
    "book": {"quote": "The horizontals indicate the paired comparisons", "page": 101},
    "before": {
        "caption": (
            "Separate bars show totals at each stage and leave the source and destination "
            "links invisible."
        ),
        "summary": (
            "Sorting sent 65 parcels to the city route, 25 to the rural route and 10 to returns."
        ),
    },
    "after": {
        "caption": (
            "Ribbons connect each source to its destination from left to right, and "
            "ribbon width shows parcel count."
        ),
        "summary": (
            "Sorting sent 65 parcels to the city route, 25 to the rural route and 10 to returns."
        ),
    },
}
