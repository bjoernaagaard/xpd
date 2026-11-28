import plotly.express as px
import plotly.graph_objects as go


def load_data():
    frame = px.data.gapminder()
    picks = ["Japan", "Switzerland", "Sweden", "Canada", "Germany", "United States"]
    latest = frame[(frame["year"] == 2007) & (frame["country"].isin(picks))]
    rows = [
        (str(country), round(float(life), 1))
        for country, life in latest[["country", "lifeExp"]].itertuples(index=False, name=None)
    ]
    rows.sort(key=lambda item: item[1])
    return rows


def value_table(data):
    return {
        "columns": ["Country", "Life expectancy in 2007 (years)"],
        "rows": [list(row) for row in reversed(data)],
    }


def make_before(data) -> go.Figure:
    countries = [row[0] for row in data]
    values = [row[1] for row in data]
    fig = go.Figure(
        go.Bar(x=values, y=countries, orientation="h", marker={"color": "#0072B2"})
    )
    fig.update_layout(
        template="simple_white",
        xaxis={
            "title": {"text": "Life expectancy (years)", "font": {"size": 7}},
            "tickfont": {"size": 7},
            "range": [0, 90],
        },
        yaxis={"tickfont": {"size": 7}},
        margin={"l": 72, "r": 24, "t": 24, "b": 40},
    )
    return fig


def make_after(data) -> go.Figure:
    countries = [row[0] for row in data]
    values = [row[1] for row in data]
    fig = go.Figure(
        go.Bar(
            x=values,
            y=countries,
            orientation="h",
            marker={"color": "#0072B2"},
            text=[f"{val:.1f}" for val in values],
            textposition="outside",
            textfont={"size": 12},
        )
    )
    fig.update_layout(
        template="simple_white",
        xaxis={
            "title": {"text": "Life expectancy in 2007 (years)", "font": {"size": 13}},
            "tickfont": {"size": 12},
            "range": [0, 92],
        },
        yaxis={"tickfont": {"size": 12}},
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        margin={"l": 112, "r": 40, "t": 24, "b": 48},
    )
    return fig


EXAMPLE = {
    "source": "Plotly Express Gapminder dataset, six high-income countries in 2007.",
    "question": "Can a reader still read country names and axis ticks when the chart shrinks to document width?",
    "book": {
        "quote": "The most common mistake in preparing figures for publication is making axis labels and tick text too small to read once scaled down",
        "page": 291,
    },
    "before": {
        "caption": "Setting axis titles and tick labels to 7 px makes the text nearly illegible once placed inside a report or slide deck.",
        "summary": "Life expectancy runs from 78.2 years in the United States to 82.6 years in Japan.",
    },
    "after": {
        "caption": "Using 12 px ticks, a 13 px axis title, and direct bar labels keeps every word crisp at full size and when scaled down.",
        "summary": "Japan (82.6) and Switzerland (81.7) lead the group, followed by Sweden (80.9), Canada (80.7), Germany (79.4), and the United States (78.2).",
    },
}
