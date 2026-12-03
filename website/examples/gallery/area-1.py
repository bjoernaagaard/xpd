import plotly.graph_objects as go
import plotly.io as pio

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


def load_data():
    return [
        (2020, 34, 65, 18),
        (2021, 38, 70, 21),
        (2022, 29, 59, 16),
        (2023, 37, 68, 23),
        (2024, 41, 74, 26),
        (2025, 45, 80, 29),
    ]


def make_before(data):
    years, library, depot, pool = zip(*data[-2:], strict=True)
    fig = go.Figure()
    for name, values, axis, color in (
        ("Library", library, "y", "#356890"),
        ("Depot", depot, "y", "#B87549"),
        ("Pool", pool, "y2", "#42684B"),
    ):
        fig.add_scatter(
            x=years,
            y=values,
            yaxis=axis,
            name=name,
            mode="lines",
            fill="tozeroy",
            line={"width": 7, "color": color},
            opacity=0.65,
        )
    fig.update_layout(
        template="warm_editorial",
        title="Annual solar generation",
        xaxis_tickvals=years,
        yaxis={"title": "Generation (MWh)", "range": [30, 90]},
        yaxis2={"title": "Pool (MWh)", "overlaying": "y", "side": "right", "range": [24, 34]},
        legend={"orientation": "h"},
    )
    return fig


def make_after(data):
    years, library, depot, pool = zip(*data, strict=True)
    fig = go.Figure()
    for name, values, color in (
        ("Depot", depot, "#C7D9D4"),
        ("Library", library, "#98B7B0"),
        ("Pool", pool, "#568B83"),
    ):
        fig.add_scatter(
            x=years,
            y=values,
            name=name,
            mode="lines",
            fill="tozeroy",
            fillcolor=color,
            line={"width": 1.5, "color": INK},
        )
        fig.add_annotation(
            x=years[-1], y=values[-1], text=name, xanchor="left", xshift=4, showarrow=False
        )
    fig.update_layout(
        template="warm_editorial",
        title="Solar output recovered after the 2022 dip",
        xaxis_title="Year",
        xaxis_tickvals=years,
        yaxis_title="Generation (MWh)",
        yaxis_range=[0, 90],
        showlegend=False,
        margin={"r": 78},
    )
    return fig


EXAMPLE = {
    "kind": "area",
    "source": "Illustrative annual output records for three municipal solar arrays.",
    "before": {"summary": "The latest two years show output rising at all three sites."},
    "after": {
        "summary": "The six-year record shows a dip in 2022 followed by recovery at all three sites."
    },
    "principles": {
        "zero-baseline": {
            "question": "How large are the site totals?",
            "book": {"quote": "the case of the disappearing baseline", "page": 58, "line": 1391},
            "before": {"caption": "Truncated axes cut off the base of every filled region."},
            "after": {"caption": "All three areas extend to the same zero baseline."},
        },
        "legend-visual-order": {
            "question": "Which site generated the most electricity?",
            "book": {
                "quote": "If there is a visual ordering in your data, make sure to match it in the legend",
                "page": 248,
            },
            "before": {"caption": "Legend entries mix up the order of the area boundaries."},
            "after": {
                "caption": "Direct labels follow the depot, library and pool boundaries from top to bottom."
            },
        },
        "context": {
            "question": "Was the latest increase unusual?",
            "book": {
                "quote": "Graphics must not quote data out of context",
                "page": 78,
                "line": 2968,
            },
            "before": {"caption": "Only the last two years appear, hiding the earlier dip."},
            "after": {"caption": "Six annual readings show the dip and subsequent recovery."},
        },
        "design-variation": {
            "question": "Can the sites be compared on the same scale?",
            "book": {"quote": "Show data variation", "page": 65, "line": 1863},
            "before": {
                "caption": "The pool uses a separate right-hand scale that magnifies its change."
            },
            "after": {"caption": "One megawatt-hour scale applies to every site."},
        },
        "lines": {
            "question": "Where does each area end?",
            "book": {"quote": "Lines in data graphics should be thin", "page": 185, "line": 8068},
            "before": {"caption": "Thick outlines obscure the edges of the filled areas."},
            "after": {"caption": "Thin outlines distinguish the upper boundaries."},
        },
    },
}
