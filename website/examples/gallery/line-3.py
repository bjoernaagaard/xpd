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
        ("2026-05-01", 6, 8),
        ("2026-06-15", 7, 9),
        ("2026-07-01", 8, 10),
        ("2026-08-15", 7, 9),
        ("2026-09-01", 6, 8),
    ]


def admission_rates(data):
    dates, weekday, weekend = zip(*data, strict=True)
    fig = go.Figure()
    for name, rates, dash in (("Weekday", weekday, "solid"), ("Weekend", weekend, "dash")):
        fig.add_scatter(x=dates, y=rates, mode="lines", name=name, line_dash=dash)
    return fig


def make_before(data):
    fig = admission_rates(data)
    fig.update_layout(
        template="plotly",
        title="Pool admission",
        xaxis_title="Effective date",
        yaxis_title="Admission (dollars)",
        yaxis_range=[0, 45],
        showlegend=True,
        legend={"x": 0.1, "y": 0.24, "yanchor": "top"},
    )
    fig.update_xaxes(showline=True, mirror=True, linecolor="#59677C", tickfont_size=8)
    fig.update_yaxes(showline=True, mirror=True, linecolor="#59677C", tickfont_size=8)
    return fig


def make_after(data):
    fig = admission_rates(data)
    fig.update_traces(line_shape="hv")
    fig.update_layout(
        template="warm_editorial",
        title="Pool admission changes on posted dates",
        showlegend=False,
        xaxis_title="Effective date",
        yaxis_title="Admission (dollars)",
        yaxis_range=[5, 11],
        margin={"r": 90},
    )
    for trace in fig.data:
        fig.add_annotation(
            x=data[-1][0], y=trace.y[-1], text=trace.name, xanchor="left", xshift=5, showarrow=False
        )
    return fig


EXAMPLE = {
    "kind": "line",
    "source": "Illustrative weekday and weekend admission schedules for a municipal pool.",
    "before": {"summary": "Two admission schedules change during the swimming season."},
    "after": {
        "summary": "The weekday rate held at $6 until June 15 and the weekend rate held at $8."
    },
    "principles": {
        "data-ink": {
            "question": "Which features distinguish the two schedules?",
            "book": {"quote": "Maximize the data-ink ratio", "page": 98, "line": 3819},
            "before": {"caption": "A gray plot panel and boxed frame surround both lines."},
            "after": {
                "caption": "A warm paper background and light horizontal guides leave the steps prominent."
            },
        },
        "keep-plot-text-clear": {
            "question": "Which line shows the weekend fee?",
            "book": {
                "quote": "Avoid putting notes and keys inside the scale-line rectangle.",
                "page": 47,
            },
            "before": {"caption": "An inset legend covers part of the price history."},
            "after": {"caption": "Names sit beside their respective final prices."},
        },
        "tiny-axis-labels": {
            "question": "What do the dates and prices say?",
            "book": {
                "quote": "The most common mistake in preparing figures for publication is making axis labels and tick text too small to read once scaled down",
                "page": 291,
            },
            "before": {"caption": "Eight-pixel tick labels make prices and dates hard to read."},
            "after": {"caption": "Full-size horizontal labels identify dates and dollar amounts."},
        },
        "positional-scale-extent": {
            "question": "How much do the fees vary?",
            "book": {"quote": "employer les colonnes remplies (5).", "page": 169},
            "before": {
                "caption": "A scale reaching 45 dollars compresses changes of one or two dollars."
            },
            "after": {
                "caption": "The scale spans 5 to 11 dollars and separates the two schedules."
            },
        },
        "temporal-mark-choice": {
            "question": "What did a weekday swim cost on June 1?",
            "book": {"quote": "A step function plot is appropriate when", "page": 188},
            "before": {"caption": "Slopes suggest the fee rose gradually before June 15."},
            "after": {
                "caption": "Flat steps hold the six-dollar fee until its effective change date."
            },
        },
    },
}
