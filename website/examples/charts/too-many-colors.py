import plotly.express as px
import plotly.graph_objects as go


def load_data():
    frame = px.data.gapminder()
    latest = frame[frame["year"] == 2007].nlargest(10, "gdpPercap")
    return [
        (str(country), str(continent), round(float(gdp), 0))
        for country, continent, gdp in latest[["country", "continent", "gdpPercap"]].itertuples(
            index=False, name=None
        )
    ]


def value_table(data):
    return {
        "columns": ["Country", "Continent", "GDP per capita (USD)"],
        "rows": [list(row) for row in data],
    }


def make_before(data) -> go.Figure:
    palette = [
        "#3366cc",
        "#dc3912",
        "#ff9900",
        "#109618",
        "#990099",
        "#0099c6",
        "#dd4477",
        "#66aa00",
        "#b82e2e",
        "#316395",
    ]
    countries, _, gdps = zip(*reversed(data), strict=True)
    fig = go.Figure(
        go.Bar(x=gdps, y=countries, orientation="h", marker={"color": palette})
    )
    fig.update_layout(
        template="simple_white",
        xaxis_title="GDP per capita (USD)",
        margin={"l": 110, "r": 24, "t": 24, "b": 48},
    )
    return fig


def make_after(data) -> go.Figure:
    continent_color = {
        "Europe": "#0072B2",
        "Asia": "#E69F00",
        "Americas": "#009E73",
        "Oceania": "#CC79A7",
    }
    ordered = list(reversed(data))
    countries = [row[0] for row in ordered]
    gdps = [row[2] for row in ordered]
    colors = [continent_color.get(row[1], "#78716c") for row in ordered]
    fig = go.Figure(
        go.Bar(
            x=gdps,
            y=countries,
            orientation="h",
            marker={"color": colors},
            text=[f"{int(v):,}" for v in gdps],
            textposition="outside",
        )
    )
    fig.update_layout(
        template="simple_white",
        xaxis_title="GDP per capita (USD)",
        xaxis_range=[0, 58000],
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        margin={"l": 110, "r": 48, "t": 24, "b": 48},
    )
    return fig


EXAMPLE = {
    "source": "Plotly Express Gapminder dataset, top 10 countries by GDP per capita in 2007.",
    "question": "Which continents dominate the top 10 countries by GDP per capita?",
    "book": {
        "quote": "Use direct labeling instead of colors when you need to distinguish between more than about eight categorical items",
        "page": 234,
    },
    "before": {
        "caption": "Ten separate colors assign a unique hue to every country bar and force repeated visual lookup without conveying continent grouping.",
        "summary": "Norway leads at 49,357 USD, followed by Kuwait at 47,307 USD and Singapore at 47,143 USD.",
    },
    "after": {
        "caption": "Three Okabe-Ito continent hues and direct bar values replace the 10-color palette so readers see European, Asian, and American leaders at once.",
        "summary": "Norway leads at 49,357 USD, followed by Kuwait at 47,307 USD and Singapore at 47,143 USD.",
    },
}
