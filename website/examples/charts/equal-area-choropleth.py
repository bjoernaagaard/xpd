import plotly.express as px
import plotly.graph_objects as go


def load_data():
    frame = px.data.gapminder()
    latest = frame[frame["year"] == 2007]
    return [
        (str(iso), str(country), round(float(life), 1))
        for iso, country, life in latest[["iso_alpha", "country", "lifeExp"]].itertuples(
            index=False, name=None
        )
    ]


def value_table(data):
    ordered = sorted(data, key=lambda item: item[2], reverse=True)
    return {
        "columns": ["ISO", "Country", "Life expectancy in 2007 (years)"],
        "rows": [list(row) for row in ordered[:10]],
    }


def make_before(data) -> go.Figure:
    fig = go.Figure(
        go.Choropleth(
            locations=[row[0] for row in data],
            z=[row[2] for row in data],
            text=[row[1] for row in data],
            colorscale="Viridis",
            colorbar={"title": "Years"},
        )
    )
    fig.update_layout(
        template="simple_white",
        geo={"projection": {"type": "mercator"}, "showframe": False},
        margin={"l": 16, "r": 16, "t": 24, "b": 16},
    )
    return fig


def make_after(data) -> go.Figure:
    fig = go.Figure(
        go.Choropleth(
            locations=[row[0] for row in data],
            z=[row[2] for row in data],
            text=[row[1] for row in data],
            colorscale="Viridis",
            colorbar={"title": "Years"},
            marker_line_color="#ffffff",
            marker_line_width=0.4,
        )
    )
    fig.update_layout(
        template="simple_white",
        geo={
            "projection": {"type": "natural earth"},
            "showframe": False,
            "showcoastlines": False,
            "bgcolor": "rgba(0, 0, 0, 0)",
        },
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        margin={"l": 16, "r": 16, "t": 24, "b": 16},
    )
    return fig


EXAMPLE = {
    "source": "Plotly Express Gapminder dataset, country life expectancy in 2007 across 142 countries.",
    "question": "How does life expectancy vary across continents without high-latitude countries dominating the map?",
    "book": {
        "quote": "Choropleth maps should use area-preserving projections so visual area does not exaggerate high-latitude regions",
        "page": 164,
    },
    "before": {
        "caption": "A Mercator projection inflates Greenland, Canada, and Northern Europe dramatically relative to Africa and South Asia.",
        "summary": "Life expectancy ranges from 39.6 years in Swaziland to 82.6 years in Japan.",
    },
    "after": {
        "caption": "Switching to the Natural Earth projection keeps continental proportions balanced so equatorial Africa and South Asia carry realistic visual weight.",
        "summary": "Lower life expectancy across sub-Saharan Africa appears in true geographic scale alongside Europe and East Asia.",
    },
}
