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


WEEKS = ["W1", "W2", "W3", "W4"]


def load_data():
    return {
        "Harbor": [[12, 14, 15, 16], [15, 17, 20, 24]],
        "Hill": [[12, 13, 12, 14], [13, 13, 14, 15]],
    }


def make_before(data):
    fig = make_subplots(rows=1, cols=2, subplot_titles=("Hill", "Harbor"))
    for panel, depot in enumerate(["Hill", "Harbor"], 1):
        fig.add_bar(x=WEEKS, y=data[depot][0], name=depot, marker_color="#D0B99F", row=1, col=panel)
        fig.update_yaxes(range=[10, 16] if panel == 1 else [0, 30], row=1, col=panel)
    fig.frames = [
        go.Frame(name=month, data=[go.Bar(y=data[depot][index]) for depot in ["Hill", "Harbor"]])
        for index, month in enumerate(["May", "June"])
    ]
    fig.update_layout(
        title_text="DEPOT LOAD REPORT",
        showlegend=False,
        paper_bgcolor="#FCE4C1",
        plot_bgcolor="#F3D0AB",
        updatemenus=[
            {
                "type": "buttons",
                "buttons": [
                    {"label": month, "method": "animate", "args": [[month], {"mode": "immediate"}]}
                    for month in ["May", "June"]
                ],
            }
        ],
        margin={"t": 85, "b": 50, "l": 95, "r": 20},
    )
    return fig


def make_after(data):
    fig = make_subplots(
        rows=2,
        cols=1,
        shared_xaxes=True,
        vertical_spacing=0.17,
        subplot_titles=("Harbor depot", "Hill depot"),
    )
    for row, (depot, months) in enumerate(data.items(), 1):
        for index, (month, values) in enumerate(zip(["May", "June"], months, strict=True)):
            fig.add_scatter(
                x=WEEKS,
                y=values,
                mode="lines+markers",
                name=month,
                legendgroup=month,
                showlegend=False,
                line={"color": WARM_EDITORIAL_PALETTE[index], "dash": "solid" if index else "dot"},
                row=row,
                col=1,
            )
            fig.add_annotation(
                x="W4",
                y=values[-1],
                text=month,
                xanchor="left",
                yshift=7 if index else -7,
                showarrow=False,
                row=row,
                col=1,
            )
    fig.update_xaxes(range=[-0.1, 3.5])
    fig.update_yaxes(range=[9, 26], title_text="Riders per bus")
    fig.update_layout(
        template="warm_editorial",
        height=480,
        title_text="Harbor load rose to 24 riders per bus",
        margin={"t": 90, "b": 75, "l": 70, "r": 20},
        legend={"orientation": "h", "y": 1.20, "x": 0.65},
    )
    fig.add_annotation(
        x=0,
        y=-0.16,
        xref="paper",
        yref="paper",
        xanchor="left",
        showarrow=False,
        text="Source: illustrative farebox boardings divided by logged departures each week.",
        font={"size": 12, "color": MUTED},
    )
    return fig


EXAMPLE = {
    "kind": "panels",
    "source": "Illustrative weekly farebox boardings per logged departure at two depots.",
    "before": {"summary": "The two depots report four weeks per month."},
    "after": {
        "summary": "Harbor rose from 15 to 24 riders per bus over June while Hill rose from 13 to 15."
    },
    "principles": {
        "dashboard-priority-placement": {
            "question": "Which depot needs capacity attention?",
            "book": {"quote": "The most important data ought to be prominent.", "page": 56},
            "before": {
                "caption": "Hill appears first while Harbor's "
                "heavier June loads sit in a later "
                "frame."
            },
            "after": {"caption": "Harbor leads both the headline and the top panel."},
        },
        "display-provenance-and-method": {
            "question": "How is weekly load calculated?",
            "book": {"quote": "report those transformations in a footnote and", "page": 129},
            "before": {"caption": "The bare numbers give no source or calculation."},
            "after": {
                "caption": "A note names the boarding and departure records and explains the ratio."
            },
        },
        "substance": {
            "question": "What helps the reader assess pressure on capacity?",
            "book": {
                "quote": "induce the viewer to think about the substance",
                "page": 13,
                "line": 109,
            },
            "before": {
                "caption": "Tinted panels and a generic masthead occupy space while "
                "the later month is hidden."
            },
            "after": {
                "caption": "A plain field puts both months of measured loads beside the headline."
            },
        },
        "lines-of-sight": {
            "question": "Can the same week be compared at both depots?",
            "book": {
                "quote": "Each separate line of sight should remain unchanging",
                "page": 156,
                "line": 5960,
            },
            "before": {
                "caption": "Side-by-side panels separate equivalent weeks and "
                "use different vertical ranges."
            },
            "after": {
                "caption": "Aligned week positions and identical load scales "
                "allow a vertical comparison."
            },
        },
        "small-multiples": {
            "question": "How does June compare with May?",
            "book": {
                "quote": "Small multiples resemble the frames of a movie",
                "page": 170,
                "line": 6842,
            },
            "before": {"caption": "Month buttons replace one set of bars with another."},
            "after": {"caption": "Both month histories remain visible in each depot panel."},
        },
    },
}
