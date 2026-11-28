import numpy as np
import plotly.express as px
import plotly.graph_objects as go
from plotly.subplots import make_subplots


def load_data():
    frame = px.data.gapminder()
    latest = frame[(frame["year"] == 2007) & (frame["continent"] != "Oceania")]
    rows = []
    for continent in ("Africa", "Asia", "Americas", "Europe"):
        group = latest[latest["continent"] == continent]
        rows.append(
            (
                continent,
                round(float(np.median(group["gdpPercap"])), 0),
                round(float(np.median(group["lifeExp"])), 1),
            )
        )
    return rows


def value_table(data):
    return {
        "columns": ["Continent", "Median GDP per capita (USD)", "Median life expectancy (years)"],
        "rows": [list(row) for row in data],
    }


def make_before(data) -> go.Figure:
    fig = make_subplots(
        rows=1,
        cols=2,
        subplot_titles=("A. Median GDP per capita (USD)", "B. Median life expectancy (years)"),
        horizontal_spacing=0.18,
    )
    left_colors = ["#0072B2", "#E69F00", "#009E73", "#CC79A7"]
    right_colors = ["#CC79A7", "#009E73", "#E69F00", "#0072B2"]
    for idx, (continent, gdp, life) in enumerate(data):
        fig.add_trace(
            go.Bar(
                x=[continent],
                y=[gdp],
                name=continent,
                marker={"color": left_colors[idx]},
                showlegend=False,
            ),
            row=1,
            col=1,
        )
        fig.add_trace(
            go.Bar(
                x=[continent],
                y=[life],
                name=continent,
                marker={"color": right_colors[idx]},
                showlegend=False,
            ),
            row=1,
            col=2,
        )
    fig.update_layout(
        template="simple_white",
        yaxis_range=[0, 32000],
        yaxis2_range=[0, 90],
        margin={"l": 60, "r": 24, "t": 48, "b": 48},
    )
    return fig


def make_after(data) -> go.Figure:
    fig = make_subplots(
        rows=1,
        cols=2,
        subplot_titles=("A. Median GDP per capita (USD)", "B. Median life expectancy (years)"),
        horizontal_spacing=0.18,
    )
    palette = {
        "Africa": "#CC79A7",
        "Asia": "#E69F00",
        "Americas": "#009E73",
        "Europe": "#0072B2",
    }
    for continent, gdp, life in data:
        hue = palette[continent]
        fig.add_trace(
            go.Bar(
                x=[continent],
                y=[gdp],
                name=continent,
                marker={"color": hue},
                text=[f"{int(gdp):,}"],
                textposition="outside",
                showlegend=False,
            ),
            row=1,
            col=1,
        )
        fig.add_trace(
            go.Bar(
                x=[continent],
                y=[life],
                name=continent,
                marker={"color": hue},
                text=[f"{life:.1f}"],
                textposition="outside",
                showlegend=False,
            ),
            row=1,
            col=2,
        )
    fig.update_layout(
        template="simple_white",
        yaxis_range=[0, 34000],
        yaxis2_range=[0, 92],
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        margin={"l": 60, "r": 24, "t": 48, "b": 48},
    )
    return fig


EXAMPLE = {
    "source": "Plotly Express Gapminder dataset, 2007 continent medians for GDP per capita and life expectancy.",
    "question": "Does each continent keep the same visual color identity across both panels of the compound figure?",
    "book": {
        "quote": "Every panel in a multi-panel figure must use a consistent visual language and identical color mapping for shared categories",
        "page": 262,
    },
    "before": {
        "caption": "Panel A draws Europe in purple and Africa in blue, while Panel B reverses the palette so readers misread which bar belongs to which continent.",
        "summary": "Europe leads both metrics (28,054 USD and 78.6 years) while Africa trails (1,452 USD and 52.9 years).",
    },
    "after": {
        "caption": "Assigning one fixed Okabe-Ito color to each continent across both panels lets readers link income and longevity immediately.",
        "summary": "Blue marks Europe (28,054 USD, 78.6 years), green marks the Americas (8,948 USD, 72.9 years), orange marks Asia (4,471 USD, 72.4 years), and purple marks Africa (1,452 USD, 52.9 years).",
    },
}
