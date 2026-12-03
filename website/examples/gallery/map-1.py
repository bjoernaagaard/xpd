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


CLERKS = [8, 20, 5, 6]


def load_data():
    return [
        [0, 40, 30, 10],
        [60, 0, 50, 30],
        [10, 30, 0, 20],
        [20, 10, 30, 0],
    ]


def value_table(data):
    return {
        "columns": ["Dispatch office", "Clerks", *COUNTRIES],
        "rows": [
            [country, staff, *row]
            for country, staff, row in zip(COUNTRIES, CLERKS, data, strict=True)
        ],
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
    fig = go.Figure(shipment_map(totals, "Parcels"))
    labels = [" / ".join(str(v) for v in row) for row in data]
    fig.add_scattergeo(
        lon=[7, 15, 9, 26],
        lat=[62, 61, 56, 64],
        text=labels,
        mode="text",
        textfont={"size": 12, "color": [INK, CANVAS, INK, INK]},
    )
    nordic_view(fig, "equal earth", False)
    fig.update_layout(
        title_text="Outbound parcels by office and destination",
        margin={"t": 55, "b": 10, "l": 10, "r": 30},
    )
    return fig


def make_after(data):
    rates = [sum(row) / count for row, count in zip(data, CLERKS, strict=True)]
    fig = make_subplots(
        rows=2,
        cols=2,
        specs=[[{"type": "geo"}, {}], [{"colspan": 2}, None]],
        vertical_spacing=0.2,
        horizontal_spacing=0.16,
        subplot_titles=(
            "Nordic dispatch offices",
            "Parcels per clerk",
            "Parcels by origin and destination",
        ),
    )
    trace = shipment_map(rates, "Parcels per clerk")
    trace.update(showscale=False, colorscale=[[0, "#E4EFEA"], [1, "#70AE9D"]])
    fig.add_trace(trace, row=1, col=1)
    fig.add_scattergeo(
        lon=[7, 15, 9, 26],
        lat=[62, 61, 56, 64],
        text=COUNTRIES,
        mode="text",
        textfont={"size": 13, "color": INK},
        row=1,
        col=1,
    )
    nordic_view(fig, "equal earth", True)
    fig.add_heatmap(
        x=COUNTRIES,
        y=COUNTRIES,
        z=data,
        texttemplate="%{z}",
        colorscale=[[0, "#FAF1E5"], [1, "#70AE9D"]],
        showscale=False,
        row=2,
        col=1,
    )
    fig.add_bar(
        x=rates,
        y=COUNTRIES,
        orientation="h",
        marker_color=WARM_EDITORIAL_PALETTE[0],
        text=rates,
        textposition="inside",
        row=1,
        col=2,
    )
    fig.update_xaxes(title_text="Destination", row=2, col=1)
    fig.update_yaxes(autorange="reversed")
    fig.update_layout(
        template="warm_editorial",
        title_text="Denmark dispatches 12 parcels per clerk",
        height=600,
        showlegend=False,
        margin={"l": 75, "r": 20, "b": 65, "t": 85},
    )
    return fig


EXAMPLE = {
    "kind": "map",
    "source": "Illustrative Nordic parcel dispatch log and staffing roster for one shift.",
    "before": {"summary": "Sweden dispatched 140 parcels during the shift."},
    "after": {"summary": "Denmark led with 12 parcels per clerk."},
    "principles": {
        "matrix-form-for-pairwise-data": {
            "question": "Where did each office send its parcels?",
            "book": {"quote": "The labels of the variables are inside the boxes", "page": 195},
            "before": {"caption": "Slash-separated counts lack destination headings."},
            "after": {"caption": "Rows name dispatch offices and columns name destinations."},
        },
        "split-overloaded-views": {
            "question": "Which office handled the highest workload per clerk?",
            "book": {"quote": "what can be more effectively presented in several.", "page": 195},
            "before": {"caption": "Route labels sit on top of the shaded totals."},
            "after": {"caption": "A route matrix and a workload panel answer separate questions."},
        },
        "choropleth-rates-not-counts": {
            "question": "Which office shipped the most per clerk?",
            "book": {
                "quote": "Choropleth maps of raw totals tend to "
                "portray large areas as having high values "
                "of a mapped attribute",
                "page": 9,
            },
            "before": {"caption": "Land is shaded by total shipments regardless of staff size."},
            "after": {"caption": "Shading and bar lengths both show parcels per clerk."},
        },
        "map-area": {
            "question": "How much higher was Danish workload than Swedish workload?",
            "book": {
                "quote": "visual importance of each county with its geographic area",
                "page": 24,
                "line": 427,
            },
            "before": {"caption": "Large countries occupy more space regardless of workload."},
            "after": {
                "caption": "Bar lengths compare twelve parcels per Danish clerk with "
                "seven per Swedish clerk."
            },
        },
        "thematic-map-context": {
            "question": "Which offices do the route counts describe?",
            "book": {"quote": "so that it is suitable for the intended task", "page": 180},
            "before": {"caption": "Unlabelled land shapes carry strings of numbers."},
            "after": {
                "caption": "Country labels, neighboring land and coastlines locate the dispatch offices."
            },
        },
    },
}
