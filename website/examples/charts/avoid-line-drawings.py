import numpy as np
import plotly.express as px
import plotly.graph_objects as go


def load_data():
    frame = px.data.gapminder()
    latest = frame[frame["year"] == 2007]
    rows = []
    for continent, group in latest.groupby("continent"):
        rows.append((str(continent), round(float(np.mean(group["lifeExp"])), 1)))
    rows.sort(key=lambda item: item[1])
    return rows


def value_table(data):
    return {
        "columns": ["Continent", "Mean life expectancy in 2007 (years)"],
        "rows": [list(row) for row in reversed(data)],
    }


def make_before(data) -> go.Figure:
    continents = [row[0] for row in data]
    values = [row[1] for row in data]
    fig = go.Figure(
        go.Bar(
            x=values,
            y=continents,
            orientation="h",
            marker={"color": "rgba(255, 255, 255, 0)", "line": {"color": "#1f2937", "width": 1.5}},
        )
    )
    fig.update_layout(
        template="simple_white",
        xaxis_title="Mean life expectancy (years)",
        xaxis_range=[0, 90],
        margin={"l": 92, "r": 24, "t": 24, "b": 48},
    )
    return fig


def make_after(data) -> go.Figure:
    continents = [row[0] for row in data]
    values = [row[1] for row in data]
    fig = go.Figure(
        go.Bar(
            x=values,
            y=continents,
            orientation="h",
            marker={"color": "#0072B2"},
            text=[f"{val:.1f}" for val in values],
            textposition="outside",
        )
    )
    fig.update_layout(
        template="simple_white",
        xaxis_title="Mean life expectancy in 2007 (years)",
        xaxis_range=[0, 92],
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        margin={"l": 92, "r": 40, "t": 24, "b": 48},
    )
    return fig


EXAMPLE = {
    "source": "Plotly Express Gapminder dataset, 2007 mean country life expectancy across five continents.",
    "question": "Which continents separate cleanly at a glance without hollow wireframe visual noise?",
    "book": {
        "quote": "Avoid line drawings for bars, histograms, and areas because solid muted fills separate figure from ground far more cleanly",
        "page": 297,
    },
    "before": {
        "caption": "Hollow wireframe bar outlines create distracting parallel edge lines and fail to separate the bars visually from the white background.",
        "summary": "Mean life expectancy spans from 54.8 years in Africa to 80.7 years in Oceania.",
    },
    "after": {
        "caption": "Solid muted blue fills anchor every bar against the clean canvas while direct labels remove the need to trace down to axis ticks.",
        "summary": "Oceania (80.7) and Europe (77.6) lead, followed by the Americas (73.6), Asia (70.7), and Africa (54.8).",
    },
}
