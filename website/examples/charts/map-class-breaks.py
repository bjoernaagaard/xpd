import plotly.express as px
import plotly.graph_objects as go

PALETTE = ("#edf3f7", "#c2d6e3", "#8fb3cb", "#4f86ab", "#0f3d5e")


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


def _quantile_breaks(values, classes):
    ordered = sorted(values)
    return [ordered[len(ordered) * step // classes] for step in range(1, classes)]


def _classed_map(data, breaks, title) -> go.Figure:
    colors = PALETTE if len(breaks) == 4 else (PALETTE[0], PALETTE[2], PALETTE[4])
    count = len(colors)
    classes = [sum(row[2] >= edge for edge in breaks) for row in data]
    edges = [min(row[2] for row in data), *breaks, max(row[2] for row in data)]
    scale = []
    for index, color in enumerate(colors):
        scale += [[index / count, color], [(index + 1) / count, color]]
    fig = go.Figure(
        go.Choropleth(
            locations=[row[0] for row in data],
            z=classes,
            zmin=-0.5,
            zmax=count - 0.5,
            text=[f"{row[1]}: {row[2]} years" for row in data],
            hovertemplate="%{text}<extra></extra>",
            colorscale=scale,
            colorbar={
                "title": "Years",
                "thickness": 12,
                "tickvals": list(range(count)),
                "ticktext": [f"{low:.1f} to {high:.1f}" for low, high in zip(edges, edges[1:])],
            },
            marker_line_color="#ffffff",
            marker_line_width=0.4,
        )
    )
    fig.update_layout(
        template="simple_white",
        title={"text": title, "x": 0.02},
        geo={
            "projection": {"type": "natural earth"},
            "showframe": False,
            "showcoastlines": False,
            "bgcolor": "rgba(0, 0, 0, 0)",
        },
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        margin={"l": 16, "r": 16, "t": 64, "b": 16},
    )
    return fig


def make_before(data) -> go.Figure:
    return _classed_map(data, [45.0, 80.0], "Life expectancy in 2007")


def make_after(data) -> go.Figure:
    breaks = _quantile_breaks([row[2] for row in data], 5)
    return _classed_map(data, breaks, "Life expectancy in 2007, five classes of equal count")


EXAMPLE = {
    "source": "Plotly Express Gapminder dataset, country life expectancy in 2007 across "
    "142 countries.",
    "question": "How does life expectancy differ between world regions?",
    "book": {
        "quote": "Arbitrary selection of breaks between categories might mask a clear, coherent trend",
        "page": 173,
    },
    "before": {
        "caption": "Round breaks at 45 and 80 years put nearly every country in the middle "
        "class, so the map shows almost one color.",
        "summary": "Life expectancy ranges from 39.6 years in Swaziland to 82.6 years in Japan.",
    },
    "after": {
        "caption": "Five classes of 28 or 29 countries each follow the data, and "
        "the title names the method.",
        "summary": "The lowest class covers most of sub-Saharan Africa, and the highest covers "
        "Western Europe, Japan and Australia.",
    },
}
