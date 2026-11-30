import plotly.graph_objects as go


FONT = {"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"}


def load_data():
    return [
        ("North", "Oak", 40),
        ("North", "Pine", 9),
        ("East", "Pine", 31),
        ("Central", "Cedar", 36),
        ("Central", "Elm", 7),
        ("South", "Elm", 28),
    ]


def value_table(data):
    return {
        "columns": ["Pickup hub", "Sorting depot", "Parcels"],
        "rows": [list(row) for row in data],
    }


def _parcel_routes(data, destination_order):
    origins = list(dict.fromkeys(origin for origin, _, _ in data))
    nodes = [*origins, *destination_order]
    levels = [0.12, 0.36, 0.61, 0.86]
    fig = go.Figure(
        go.Sankey(
            arrangement="fixed",
            node={
                "label": nodes,
                "x": [0.03] * len(origins) + [0.97] * len(destination_order),
                "y": levels + levels,
                "color": "#356983",
                "pad": 12,
                "thickness": 14,
            },
            link={
                "source": [nodes.index(origin) for origin, _, _ in data],
                "target": [nodes.index(depot) for _, depot, _ in data],
                "value": [parcels for _, _, parcels in data],
                "color": ["rgba(43,116,150,0.35)"] * len(data),
                "hovertemplate": "%{source.label} to %{target.label}: %{value} parcels<extra></extra>",
            },
        )
    )
    for heading, x, anchor in (("Pickup hubs", 0, "left"), ("Sorting depots", 1, "right")):
        fig.add_annotation(
            x=x,
            y=1.08,
            xref="paper",
            yref="paper",
            xanchor=anchor,
            text=heading,
            showarrow=False,
        )
    fig.update_layout(
        template="simple_white",
        font=FONT,
        title="Parcel transfers from hubs to depots",
        height=395,
        margin={"l": 28, "r": 28, "t": 96, "b": 34},
    )
    return fig


def make_before(data) -> go.Figure:
    return _parcel_routes(data, ["Elm", "Pine", "Oak", "Cedar"])


def make_after(data) -> go.Figure:
    return _parcel_routes(data, ["Oak", "Pine", "Cedar", "Elm"])


EXAMPLE = {
    "source": "Illustrative parcel transfers from four pickup hubs to four sorting depots.",
    "question": "Which depots receive parcels from North and Central?",
    "book": {"quote": "with minimal crossings, bend angles, and display space", "page": 263},
    "before": {
        "caption": "The depot order forces bands to cross in the middle. Small branches disappear into the crossing bands.",
        "summary": "North sent 40 parcels to Oak and 9 to Pine. Central sent 36 to Cedar and 7 to Elm.",
    },
    "after": {
        "caption": "Depots follow the order of their main pickup hubs. The smaller branches reach adjacent depots without crossings.",
        "summary": "North sent 40 parcels to Oak and 9 to Pine. Central sent 36 to Cedar and 7 to Elm.",
    },
}
