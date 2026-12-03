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


from statistics import mean


def load_data():
    return [
        (week, standard, express)
        for week, (standard, express) in enumerate(
            zip(
                [16, 18, 19, 20, 19, 21, 22, 21, 22, 20, 19, 20],
                [8, 9, 30, 10, 9, 10, 11, 42, 11, 10, 9, 10],
                strict=True,
            ),
            1,
        )
    ]


def make_before(data):
    fig = go.Figure()
    for col, name, color in [(1, "Standard", MUTED), (2, "Express", WARM_EDITORIAL_PALETTE[0])]:
        fig.add_scatter(
            x=[1, 2, 3],
            y=[mean(row[col] for row in data[start : start + 4]) for start in (0, 4, 8)],
            mode="markers",
            name=name,
            line_color=color,
        )
    fig.update_layout(
        template="warm_editorial",
        title="Mean delivery time by four-week period",
        xaxis_title="Four-week period",
        yaxis_title="Hours",
        xaxis_range=[1, 3],
    )
    return fig


def make_after(data):
    week, standard, express = zip(*data, strict=True)
    fig = go.Figure(
        go.Scatter(
            x=week,
            y=[e / s for e, s in zip(express, standard, strict=True)],
            mode="lines+markers",
            line_color=WARM_EDITORIAL_PALETTE[0],
        )
    )
    fig.add_hline(y=1, line_color=MUTED, line_dash="dot")
    fig.update_layout(
        template="warm_editorial",
        title="Express took longer in weeks 3 and 8",
        xaxis=dict(title="Week", range=[0.6, 12.4], dtick=1),
        yaxis=dict(
            type="log",
            title="Express / standard delivery time",
            tickvals=[0.5, 1, 2],
            ticktext=["Half", "Equal", "Double"],
            range=[-0.42, 0.42],
        ),
    )
    return fig


EXAMPLE = {
    "kind": "scatter",
    "source": "Illustrative weekly route trial comparing two delivery services.",
    "before": {"summary": "Four-week averages put express below standard in each period."},
    "after": {"summary": "Weekly ratios show two reversals that the four-week averages conceal."},
    "principles": {
        "direct-curve-differences": {
            "question": "When did express delivery take longer?",
            "book": {
                "quote": "Judging vertical distances between two steep curves is systematically biased because the eye measures the shortest perpendicular distance instead",
                "page": 227,
            },
            "before": {
                "caption": "Two series of dots require a separate comparison at each period."
            },
            "after": {"caption": "A single weekly ratio gives the relative difference directly."},
        },
        "reference-curves": {
            "question": "When were both services equally fast?",
            "book": {
                "quote": "The grid ticks compete with the essential information",
                "page": 105,
                "line": 3973,
            },
            "before": {"caption": "Neither series provides a stable equality reference."},
            "after": {"caption": "The dotted line at one marks equal delivery times."},
        },
        "data-on-axis-line": {
            "question": "Can the first and last observations be read in full?",
            "book": {
                "quote": "Do not let the data rectangle coincide with the scale-line rectangle, and inset the data slightly inside the frame",
                "page": 32,
            },
            "before": {"caption": "The horizontal scale cuts through both endpoint markers."},
            "after": {"caption": "Space beyond weeks 1 and 12 keeps the endpoint markers whole."},
        },
        "aggregation-preserves-pattern": {
            "question": "Did express stay faster throughout each four-week period?",
            "book": {"quote": "An overall index summarizing the damage is needed.", "page": 41},
            "before": {"caption": "Averaging four weeks hides the two reversals."},
            "after": {"caption": "Weekly points expose delays in weeks 3 and 8."},
        },
        "ratios-on-log-scale": {
            "question": "How large were the slowdowns relative to the speedups?",
            "book": {
                "quote": "On a logarithmic scale, multiplication by a fixed factor always corresponds to the same visual distance",
                "page": 17,
            },
            "before": {"caption": "Linear hour totals obscure proportional changes."},
            "after": {
                "caption": "A logarithmic axis puts half and double equally far from parity."
            },
        },
    },
}
