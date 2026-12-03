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


def load_data():
    return [
        (2020, 3600, 150),
        (2021, 3960, 165),
        (2022, 4500, 180),
        (2023, 5200, 200),
        (2024, 5400, 200),
        (2025, 6160, 220),
    ]


def make_before(data):
    fig = go.Figure(
        go.Scatter(
            x=[row[0] for row in data[-3:]],
            y=[row[1] for row in data[-3:]],
            mode="markers",
            marker_color=MUTED,
        )
    )
    fig.add_indicator(
        mode="gauge+number", value=data[-1][1], domain=dict(x=[0.6, 1], y=[0.13, 0.93])
    )
    fig.update_layout(
        template="simple_white", width=720, height=390, xaxis_domain=[0, 0.45], showlegend=False
    )
    return fig


def make_after(data):
    pio.templates["warm_editorial"] = go.layout.Template(
        layout=go.Layout(
            colorway=WARM_EDITORIAL_PALETTE,
            font={
                "family": "Inter, system-ui, -apple-system, sans-serif",
                "size": 13,
                "color": INK,
            },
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
    years, miles, gallons = zip(*data, strict=True)
    mpg = [m / g for m, g in zip(miles, gallons, strict=True)]
    fig = go.Figure(
        go.Scatter(
            x=years,
            y=mpg,
            mode="lines+markers",
            line_color=MUTED,
            marker=dict(size=[7] * 5 + [12], color=[MUTED] * 5 + [WARM_EDITORIAL_PALETTE[0]]),
        )
    )
    fig.add_table(
        domain=dict(x=[0.64, 1], y=[0.02, 0.97]),
        header=dict(values=["Year", "Miles", "Gal.", "MPG"], fill_color=RULE, height=27),
        cells=dict(
            values=[years, miles, gallons, mpg],
            format=[None, ",d", "d", ".0f"],
            fill_color=CANVAS,
            height=25,
        ),
    )
    fig.update_layout(
        template="warm_editorial",
        width=720,
        height=390,
        title="Fleet fuel economy reaches 28 mpg",
        xaxis=dict(domain=[0, 0.51], title="Year", dtick=2, tickformat="d"),
        yaxis_title="Miles per gallon",
        yaxis_range=[23, 29],
        margin=dict(l=65, r=12, t=70, b=108),
        showlegend=False,
    )
    for i, anchor in [(0, "left"), (-1, "right")]:
        fig.add_annotation(
            x=years[i],
            y=mpg[i],
            text=f"{years[i]}: {mpg[i]:.0f} mpg",
            showarrow=False,
            xanchor=anchor,
            yshift=16,
        )
    fig.add_annotation(
        text="Source: illustrative fleet fuel logs",
        xref="paper",
        yref="paper",
        x=0,
        y=-0.40,
        xanchor="left",
        showarrow=False,
    )
    return fig


EXAMPLE = {
    "kind": "scatter",
    "source": "Illustrative annual fleet fuel logs for 2020 through 2025.",
    "before": {"summary": "The fleet travels more miles in each of the last three years."},
    "after": {"summary": "Distance per gallon rises from 24 to 28 across six years."},
    "principles": {
        "many-numbers": {
            "question": "How much annual history fits alongside the latest result?",
            "book": {
                "quote": "have a high rather than low data density",
                "page": 168,
                "line": 6793,
            },
            "before": {
                "caption": "A dial repeats the latest mileage and three dots omit the earlier history."
            },
            "after": {
                "caption": "Six annual rates share a compact trend beside the underlying fuel records."
            },
        },
        "highlight-with-color": {
            "question": "Which year sets the efficiency record?",
            "book": {
                "quote": "Color can also be an effective tool to highlight specific elements in the data",
                "page": 33,
            },
            "before": {"caption": "All mileage dots have the same weight and color."},
            "after": {
                "caption": "A large teal dot singles out the latest and highest fuel economy."
            },
        },
        "labels": {
            "question": "What do the endpoints measure?",
            "book": {"quote": "Clear, detailed, and thorough labeling", "page": 60, "line": 1527},
            "before": {"caption": "The dots have no chart title, axis units or source."},
            "after": {
                "caption": "The axis names miles per gallon and both endpoint labels give the year and rate above the source."
            },
        },
        "comparable-measure-basis": {
            "question": "Did the fleet travel farther on each gallon?",
            "book": {
                "quote": "using the percent of counts in each interval rather than the counts",
                "page": 134,
            },
            "before": {"caption": "Total distance rises as fuel consumption changes."},
            "after": {
                "caption": "Dividing annual distance by gallons puts every year on the same basis."
            },
        },
        "small-data-table": {
            "question": "What were the exact recorded distances?",
            "book": {
                "quote": "small, noncomparative, highly labeled data sets usually belong in tables",
                "page": 37,
                "line": 653,
            },
            "before": {
                "caption": "Reading even three mileage totals requires estimating from a scale."
            },
            "after": {
                "caption": "The adjacent table prints the miles and gallons behind each annual rate."
            },
        },
    },
}
