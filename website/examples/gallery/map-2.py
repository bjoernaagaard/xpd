import plotly.graph_objects as go
import plotly.io as pio
from plotly.subplots import make_subplots

INK = "#1C1917"
MUTED = "#57534E"
WARM_EDITORIAL_PALETTE = [
    "#0F766E",
    "#C2410C",
    "#1D4ED8",
    "#A16207",
    "#7E22CE",
    "#475569",
    "#0369A1",
    "#1C1917",
]
CANVAS = "#FFF7ED"
RULE = "#E7DDD2"

pio.templates["warm_editorial"] = go.layout.Template(
    layout=go.Layout(
        colorway=WARM_EDITORIAL_PALETTE,
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "size": 13, "color": INK},
        title={
            "x": 0,
            "xanchor": "left",
            "font": {"family": "Georgia, 'Times New Roman', serif", "size": 18, "color": INK},
        },
        paper_bgcolor=CANVAS,
        plot_bgcolor=CANVAS,
        xaxis={
            "showgrid": False,
            "showline": True,
            "linecolor": "#A8A29E",
            "tickcolor": "#A8A29E",
            "tickfont": {"color": MUTED},
            "automargin": True,
        },
        yaxis={
            "showgrid": True,
            "gridcolor": RULE,
            "gridwidth": 1,
            "showline": False,
            "tickcolor": "#A8A29E",
            "tickfont": {"color": MUTED},
            "zeroline": False,
            "automargin": True,
        },
    )
)


COUNTRIES = ["Norway", "Sweden", "Denmark", "Finland"]
ISO = ["NOR", "SWE", "DNK", "FIN"]


def load_data():
    return [
        [0, 40, 30, 10],
        [60, 0, 50, 30],
        [10, 30, 0, 20],
        [20, 10, 30, 0],
    ]


def value_table(data):
    return {
        "columns": ["Dispatch office", *COUNTRIES],
        "rows": [[country, *row] for country, row in zip(COUNTRIES, data, strict=True)],
    }


def shipment_map(values, title):
    return go.Choropleth(
        locations=ISO,
        z=values,
        text=COUNTRIES,
        colorscale=[[0, "#E4EFEA"], [1, WARM_EDITORIAL_PALETTE[0]]],
        colorbar={"title": title, "len": 0.72},
    )


def nordic_view(fig, projection, context):
    fig.update_geos(
        scope="europe",
        projection_type=projection,
        lonaxis_range=[3, 34],
        lataxis_range=[54, 72],
        showland=context,
        landcolor="#E7DDD2",
        showcountries=context,
        showcoastlines=context,
        bgcolor=CANVAS,
    )


def make_before(data):
    totals = [sum(row) for row in data]
    fig = make_subplots(
        rows=1,
        cols=2,
        specs=[[{"type": "geo"}, {"type": "xy"}]],
        subplot_titles=("Outbound volume", "Route counts"),
    )
    trace = shipment_map([int(v >= 100) for v in totals], "Class")
    trace.update(showscale=False)
    fig.add_trace(trace, row=1, col=1)
    fig.add_heatmap(
        x=list("ABCD"),
        y=list("ABCD"),
        z=list(zip(*data)),
        texttemplate="%{z}",
        colorscale=[[0, "#FAF1E5"], [1, "#70AE9D"]],
        showscale=False,
        row=1,
        col=2,
    )
    nordic_view(fig, "mercator", True)
    fig.update_layout(title_text="Nordic parcel flows", margin={"t": 85, "l": 35, "r": 15, "b": 35})
    return fig


def make_after(data):
    totals = [sum(row) for row in data]
    fig = make_subplots(
        rows=1,
        cols=2,
        specs=[[{"type": "geo"}, {"type": "xy"}]],
        subplot_titles=("Outbound parcels per shift", "Origin rows · destination columns"),
    )
    classes = [int(total >= 80) + int(total >= 120) for total in totals]
    trace = shipment_map(classes, "Parcels")
    trace.update(
        zmin=-0.5,
        zmax=2.5,
        colorscale=[
            [0, "#D3E5DD"],
            [1 / 3, "#D3E5DD"],
            [1 / 3, "#76AB9B"],
            [2 / 3, "#76AB9B"],
            [2 / 3, "#176D60"],
            [1, "#176D60"],
        ],
        showscale=False,
    )
    fig.add_trace(trace, row=1, col=1)
    fig.add_scattergeo(
        lon=[7, 15, 9, 26],
        lat=[62, 61, 56, 64],
        textfont={"color": [INK, CANVAS, INK, INK]},
        text=ISO,
        mode="text",
        row=1,
        col=1,
    )
    fig.add_heatmap(
        x=ISO,
        y=ISO,
        z=data,
        texttemplate="%{z}",
        colorscale=[[0, "#FAF1E5"], [1, "#70AE9D"]],
        showscale=False,
        row=1,
        col=2,
    )
    fig.update_yaxes(autorange="reversed")
    nordic_view(fig, "equal earth", True)
    fig.update_layout(
        template="warm_editorial",
        title_text="Sweden sends 60 parcels to Norway and receives 40",
        showlegend=False,
        margin={"t": 85, "l": 15, "r": 15, "b": 55},
    )
    fig.add_annotation(
        text="Outbound classes, light to dark: under 80 · 80–119 · 120 or more",
        x=0,
        y=-0.12,
        xref="paper",
        yref="paper",
        xanchor="left",
        showarrow=False,
    )
    return fig


EXAMPLE = {
    "kind": "map",
    "source": "Illustrative Nordic parcel dispatch register for one shift.",
    "before": {"summary": "The four offices sent 340 parcels."},
    "after": {"summary": "Sweden sent 60 parcels to Norway and received 40 in return."},
    "principles": {
        "preserve-matrix-key-semantics": {
            "question": "Which way did the sixty parcels travel?",
            "book": {
                "quote": "arranged in a two-dimensional matrix alignment where one key",
                "page": 157,
            },
            "before": {
                "caption": "The transposed grid uses letter keys without identifying origins."
            },
            "after": {"caption": "Origin rows and destination columns place sixty at SWE to NOR."},
        },
        "trace-entities-across-views": {
            "question": "Which matrix row belongs to the darkest country?",
            "book": {
                "quote": "The quantitative history of a single observation can be traced",
                "page": 135,
            },
            "before": {"caption": "The map and lettered grid share no visible identifiers."},
            "after": {"caption": "The same country codes label map locations and matrix rows."},
        },
        "equal-area-choropleth": {
            "question": "How much space do northern offices occupy?",
            "book": {
                "quote": "Choropleth maps should use area-preserving "
                "projections so visual area does not exaggerate "
                "high-latitude regions",
                "page": 164,
            },
            "before": {"caption": "Mercator enlarges land at the northern end of the network."},
            "after": {"caption": "Equal Earth preserves the relative areas of the countries."},
        },
        "map-class-breaks": {
            "question": "Which outbound volumes fall in each shade?",
            "book": {
                "quote": "Arbitrary selection of breaks between categories "
                "might mask a clear, coherent trend",
                "page": 173,
            },
            "before": {"caption": "Two shades divide offices at an undisclosed cutoff."},
            "after": {
                "caption": "Three named volume bands distinguish offices "
                "sending sixty, eighty and 140 parcels."
            },
        },
        "validate-display-reading": {
            "question": "Can a reader verify the Sweden to Norway flow?",
            "book": {
                "quote": "Graphing data should be an iterative, experimental process.",
                "page": 112,
            },
            "before": {
                "caption": "Unexplained letters leave the direction of the route uncertain."
            },
            "after": {
                "caption": "The headline gives both directions and "
                "the grid lets readers check each "
                "count."
            },
        },
    },
}
