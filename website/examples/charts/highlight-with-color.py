import plotly.express as px
import plotly.graph_objects as go


def load_data():
    frame = px.data.gapminder()
    nordics = ["Denmark", "Finland", "Iceland", "Norway", "Sweden"]
    latest = frame[(frame["year"] == 2007) & (frame["country"].isin(nordics))].sort_values(
        "lifeExp"
    )
    return [
        (str(country), round(float(life), 2))
        for country, life in latest[["country", "lifeExp"]].itertuples(index=False, name=None)
    ]


def value_table(data):
    return {"columns": ["Country", "Life expectancy (years)"], "rows": [list(row) for row in data]}


def make_before(data) -> go.Figure:
    countries, values = zip(*data, strict=True)
    palette = ["#0072B2", "#E69F00", "#009E73", "#CC79A7", "#D55E00"]
    fig = go.Figure(go.Bar(x=values, y=countries, orientation="h", marker={"color": palette}))
    fig.update_layout(template="simple_white", xaxis_title="Life expectancy (years)")
    return fig


def make_after(data) -> go.Figure:
    countries, values = zip(*data, strict=True)
    colors = ["#0072B2" if c == "Iceland" else "#cbd5e1" for c in countries]
    fig = go.Figure(
        go.Bar(
            x=values,
            y=countries,
            orientation="h",
            marker={"color": colors},
            text=[f"{v:.1f}" for v in values],
            textposition="outside",
        )
    )
    fig.update_layout(
        template="simple_white",
        xaxis_title="Life expectancy (years)",
        xaxis_range=[0, 92],
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
    )
    return fig


EXAMPLE = {
    "source": "Plotly Express Gapminder dataset, Nordic countries in 2007.",
    "question": "How does Iceland compare with the other Nordic countries in 2007 life expectancy?",
    "book": {
        "quote": "Color can also be an effective tool to highlight specific elements in the data",
        "page": 33,
    },
    "before": {
        "caption": "Five distinct colors give every country equal visual weight and pull attention away from the focal comparison.",
        "summary": "Iceland leads the Nordic group at 81.8 years, ahead of Sweden at 80.9 and Norway at 80.2.",
    },
    "after": {
        "caption": "One Okabe-Ito blue accent isolates Iceland while muted gray holds the peer countries as calm context.",
        "summary": "Iceland leads the Nordic group at 81.8 years, ahead of Sweden at 80.9 and Norway at 80.2.",
    },
}
