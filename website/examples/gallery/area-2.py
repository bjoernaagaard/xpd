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
        (2019, 385, 98),
        (2020, 400, 100),
        (2021, 416, 103),
        (2022, 440, 108),
        (2023, 460, 112),
        (2024, 495, 116),
        (2025, 522, 120),
    ]


def make_before(data):
    years, spending, _ = zip(*data, strict=True)
    fig = go.Figure(
        go.Scatter(
            x=years,
            y=spending,
            mode="lines",
            fill="tozeroy",
            fillcolor="#FF00FF",
            fillpattern={"shape": "/", "solidity": 0.25},
            line={"color": "#FF00FF", "width": 3},
        )
    )
    fig.update_layout(
        template="warm_editorial",
        title="Library budget",
        width=370,
        height=550,
        xaxis_title="Year",
        xaxis_tickvals=years,
        yaxis_title="Spending (thousand USD)",
        yaxis_range=[0, 1600],
    )
    return fig


def make_after(data):
    years = [year for year, _, _ in data]
    spending = [amount * 100 / index for _, amount, index in data]
    fig = go.Figure(
        go.Scatter(
            x=years, y=spending, mode="lines+markers", line={"color": WARM_EDITORIAL_PALETTE[0]}
        )
    )
    fig.update_layout(
        template="warm_editorial",
        title="Library spending rose after inflation",
        width=680,
        height=380,
        xaxis_title="Fiscal year",
        xaxis_tickvals=years,
        yaxis_title="Thousands of constant 2020 dollars",
        yaxis_range=[390, 440],
    )
    return fig


EXAMPLE = {
    "kind": "area",
    "source": "Illustrative library operating budgets and local price index, with 2020 equal to 100.",
    "before": {"summary": "The reported budget rises from $385,000 to $522,000."},
    "after": {
        "summary": "After adjusting for prices, the 2025 budget is $435,000 in 2020 dollars."
    },
    "principles": {
        "avoid-line-drawings": {
            "question": "Can the reader see the spending series clearly?",
            "book": {
                "quote": "Avoid line drawings for bars, histograms, and areas because solid muted fills separate figure from ground far more cleanly",
                "page": 297,
            },
            "before": {"caption": "Closely spaced diagonal strokes fill the budget outline."},
            "after": {"caption": "A single solid line and markers trace the annual amounts."},
        },
        "oversaturated-fills": {
            "question": "Which feature draws the eye?",
            "book": {"quote": "Avoid large filled areas of overly saturated colors", "page": 236},
            "before": {"caption": "Bright magenta hatching dominates the chart."},
            "after": {"caption": "Muted teal draws attention to the annual values."},
        },
        "deflate-money": {
            "question": "How much did spending grow after inflation?",
            "book": {
                "quote": "deflated and standardized units of monetary measurement",
                "page": 72,
                "line": 2635,
            },
            "before": {
                "caption": "The dollar series combines price increases with changes in purchasing power."
            },
            "after": {
                "caption": "Each amount is divided by the price index and expressed in constant 2020 dollars."
            },
        },
        "horizontal-shape": {
            "question": "How easily can the years be followed?",
            "book": {
                "quote": "Graphics should tend toward the horizontal",
                "page": 186,
                "line": 8090,
            },
            "before": {"caption": "A narrow portrait plot crowds the seven year labels."},
            "after": {"caption": "A wide plot gives each year room on the horizontal axis."},
        },
        "scale-choice": {
            "question": "How quickly did purchasing power change?",
            "book": {"quote": "échelle logarithmique", "page": 169, "line": 6825},
            "before": {"caption": "The tall monetary scale flattens the apparent trend."},
            "after": {
                "caption": "The line scale spans the observed range and exposes the year-to-year changes."
            },
        },
    },
}
