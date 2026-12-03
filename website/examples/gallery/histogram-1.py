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


import numpy as np
from plotly.subplots import make_subplots


def load_data():
    rng = np.random.default_rng(42)
    return {
        shift: list(np.round(rng.gamma(2.2, scale, 110), 1))
        for shift, scale in [("Morning", 1.3), ("Evening", 2.5)]
    }


def make_before(data):
    fig = go.Figure()
    for (shift, values), color in zip(
        data.items(), (MUTED, WARM_EDITORIAL_PALETTE[0]), strict=True
    ):
        fig.add_histogram(
            x=values,
            xbins=dict(start=0, end=25, size=7),
            histnorm="probability density",
            name=shift,
            marker_color=color,
        )
    grid = np.linspace(-4, 24, 160)
    values = np.array(data["Morning"] + data["Evening"])
    bw = 2
    density = np.exp(-0.5 * ((grid[:, None] - values) / bw) ** 2).mean(axis=1) / (
        bw * np.sqrt(2 * np.pi)
    )
    fig.add_scatter(
        x=grid.tolist(),
        y=density.tolist(),
        mode="lines",
        fill="tozeroy",
        name="Pooled density",
        line_color=INK,
        fillcolor="rgba(87,83,78,0.12)",
    )
    fig.update_layout(
        template="warm_editorial",
        title="Waiting time by shift",
        barmode="overlay",
        xaxis_title="Wait (minutes)",
        yaxis_title="Density per minute",
    )
    fig.update_xaxes(showline=True, mirror=True)
    fig.update_yaxes(showline=True, mirror=True)
    return fig


def make_after(data):
    fig = make_subplots(
        rows=2,
        cols=1,
        shared_xaxes=True,
        vertical_spacing=0.15,
        subplot_titles=("Morning", "Evening"),
    )
    for row, (shift, values) in enumerate(data.items(), 1):
        counts, edges = np.histogram(values, bins=np.arange(0, 27, 2))
        fig.add_bar(
            x=(edges[:-1] + 1).tolist(),
            y=counts.tolist(),
            width=2,
            name=shift,
            row=row,
            col=1,
            marker=dict(color=WARM_EDITORIAL_PALETTE[0], line=dict(color=CANVAS, width=1)),
        )
    fig.update_yaxes(title_text="Waits", range=[0, 60])
    fig.update_xaxes(title_text="Wait (minutes)", row=2, col=1)
    fig.update_layout(
        template="warm_editorial", title="Evening waits extend farther", showlegend=False
    )
    return fig


EXAMPLE = {
    "kind": "histogram",
    "source": "Illustrative check-in logs with 110 arrival waits per shift.",
    "before": {"summary": "Two coarse histograms and a pooled density summarize arrival waits."},
    "after": {"summary": "Two-minute bins show a longer right tail in the evening shift."},
    "principles": {
        "bar-erase": {
            "question": "Which lines are needed to read the wait counts?",
            "book": {"quote": "The box can be erased", "page": 129, "line": 4954},
            "before": {"caption": "Mirrored axes box in the bars on all four sides."},
            "after": {
                "caption": "Open panels retain only the scales needed to read minutes and counts."
            },
        },
        "distribution-form-by-reading-task": {
            "question": "Which shift has the longer tail?",
            "book": {"quote": "special emphasis should be given to the middle half", "page": 124},
            "before": {"caption": "The pooled density hides the shift responsible for long waits."},
            "after": {"caption": "Separate count distributions identify the shift in each tail."},
        },
        "histogram-bin-design": {
            "question": "Which wait intervals are most common?",
            "book": {
                "quote": "It should be remembered that a histogram reduces the information in the",
                "page": 135,
            },
            "before": {"caption": "Seven-minute bins collect most observations in a single bar."},
            "after": {
                "caption": "Adjacent two-minute bins resolve the concentration of short waits."
            },
        },
        "kde-boundary-leak": {
            "question": "Can a customer wait less than zero minutes?",
            "book": {
                "quote": "Kernel density estimates have a tendency to produce the appearance of data where none exists, such as negative ages or prices",
                "page": 63,
            },
            "before": {"caption": "The pooled smooth curve assigns density to negative waits."},
            "after": {
                "caption": "The first interval starts at zero and the bars count only recorded waits."
            },
        },
        "stacked-or-overlapping-histogram": {
            "question": "How do the shift distributions compare?",
            "book": {
                "quote": "Stacked histograms are confusing because the upper bars no longer share a common baseline",
                "page": 64,
            },
            "before": {"caption": "Opaque histograms drawn on top of each other hide counts."},
            "after": {
                "caption": "Aligned panels give both distributions the same bins and count scale."
            },
        },
    },
}
