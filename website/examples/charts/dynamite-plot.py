import numpy as np
import plotly.express as px
import plotly.graph_objects as go


def load_data():
    frame = px.data.gapminder()
    latest = frame[(frame["year"] == 2007) & (frame["continent"] != "Oceania")]
    points = []
    summaries = []
    for continent, group in latest.groupby("continent"):
        values = sorted(float(v) for v in group["lifeExp"].to_numpy())
        mean = float(np.mean(values))
        ci95 = float(1.96 * np.std(values, ddof=1) / np.sqrt(len(values)))
        summaries.append((str(continent), len(values), round(mean, 2), round(ci95, 2)))
        for val in values:
            points.append((str(continent), round(val, 2)))
    summaries.sort(key=lambda item: item[2])
    return {"summaries": summaries, "points": points}


def value_table(data):
    return {
        "columns": ["Continent", "Countries", "Mean life expectancy (years)", "95% CI half-width"],
        "rows": [list(row) for row in data["summaries"]],
    }


def make_before(data) -> go.Figure:
    summaries = data["summaries"]
    continents = [row[0] for row in summaries]
    means = [row[2] for row in summaries]
    ci95 = [row[3] for row in summaries]
    fig = go.Figure(
        go.Bar(
            x=continents,
            y=means,
            marker={"color": "#0072B2"},
            error_y={"type": "data", "array": ci95, "visible": True, "color": "#1f2937"},
        )
    )
    fig.update_layout(
        template="simple_white",
        yaxis_title="Mean life expectancy (years, 95% CI)",
        yaxis_range=[0, 90],
        margin={"l": 64, "r": 24, "t": 28, "b": 48},
    )
    return fig


def make_after(data) -> go.Figure:
    summaries = data["summaries"]
    order = [row[0] for row in summaries]
    rng = np.random.default_rng(42)
    fig = go.Figure()
    for idx, continent in enumerate(order):
        vals = [val for c, val in data["points"] if c == continent]
        jitter = rng.uniform(-0.18, 0.18, size=len(vals))
        fig.add_trace(
            go.Scatter(
                x=vals,
                y=[idx + offset for offset in jitter],
                mode="markers",
                name=f"{continent} countries",
                showlegend=False,
                marker={"size": 6, "color": "#94a3b8", "opacity": 0.65},
            )
        )
    fig.add_trace(
        go.Scatter(
            x=[row[2] for row in summaries],
            y=list(range(len(order))),
            mode="markers",
            name="Mean and 95% CI",
            marker={"size": 10, "color": "#0072B2"},
            error_x={
                "type": "data",
                "array": [row[3] for row in summaries],
                "visible": True,
                "color": "#0072B2",
                "thickness": 2.5,
            },
        )
    )
    fig.update_layout(
        template="simple_white",
        showlegend=False,
        title="Country life expectancy in 2007 (points and mean with 95% CI)",
        xaxis_title="Life expectancy (years, 95% CI)",
        yaxis={
            "tickmode": "array",
            "tickvals": list(range(len(order))),
            "ticktext": order,
        },
        xaxis_range=[36, 86],
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        margin={"l": 92, "r": 24, "t": 48, "b": 48},
    )
    return fig


EXAMPLE = {
    "source": "Plotly Express Gapminder dataset, country life expectancy across four continents in 2007.",
    "question": "How wide is the spread of individual countries behind each continent mean?",
    "book": {
        "quote": "Bar plots with error bars hide the underlying data distribution and give unequal visual weight to values above and below the mean",
        "page": 193,
    },
    "before": {
        "caption": "Solid bars with error whiskers conceal the wide spread of African and Asian countries and anchor attention at zero years.",
        "summary": "Continent means range from 54.8 years in Africa to 77.6 years in Europe.",
    },
    "after": {
        "caption": "Jittered country points sit behind each mean and 95% confidence interval so skewness, outliers, and group sizes stay visible.",
        "summary": "Africa spans 39.6 to 76.4 years around a 54.8 year mean, while Europe clusters tightly between 71.8 and 81.8 years.",
    },
}
