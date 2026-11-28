import numpy as np
import plotly.express as px
import plotly.graph_objects as go


def load_data():
    frame = px.data.gapminder()
    latest = frame[frame["year"] == 2007]
    rows = []
    for continent, group in latest.groupby("continent"):
        values = group["lifeExp"].to_numpy(dtype=float)
        mean = float(np.mean(values))
        se = float(np.std(values, ddof=1) / np.sqrt(len(values))) if len(values) > 1 else 0.0
        ci95 = 1.96 * se
        rows.append((str(continent), len(values), round(mean, 2), round(ci95, 2)))
    rows.sort(key=lambda item: item[2])
    return rows


def value_table(data):
    return {
        "columns": ["Continent", "Countries", "Mean life expectancy (years)", "95% CI half-width"],
        "rows": [list(row) for row in data],
    }


def make_before(data) -> go.Figure:
    continents = [row[0] for row in data]
    means = [row[2] for row in data]
    half_widths = [row[3] for row in data]
    fig = go.Figure(
        go.Scatter(
            x=means,
            y=continents,
            mode="markers",
            marker={"size": 9, "color": "#0072B2"},
            error_x={"type": "data", "array": half_widths, "visible": True, "color": "#0072B2"},
        )
    )
    fig.update_layout(
        template="simple_white",
        xaxis_title="Life expectancy (years)",
        xaxis_range=[48, 86],
        margin={"l": 96, "r": 24, "t": 28, "b": 48},
    )
    return fig


def make_after(data) -> go.Figure:
    continents = [row[0] for row in data]
    means = [row[2] for row in data]
    half_widths = [row[3] for row in data]
    fig = go.Figure(
        go.Scatter(
            x=means,
            y=continents,
            mode="markers",
            name="Mean with 95% CI",
            marker={"size": 9, "color": "#0072B2"},
            error_x={
                "type": "data",
                "array": half_widths,
                "visible": True,
                "color": "#0072B2",
                "thickness": 2,
            },
        )
    )
    for continent, count, mean, half_width in data:
        fig.add_annotation(
            x=mean + half_width + 0.8,
            y=continent,
            text=f"{mean:.1f} +/- {half_width:.1f} (n={count})",
            showarrow=False,
            xanchor="left",
            font={"size": 11, "color": "#334155"},
        )
    fig.update_layout(
        template="simple_white",
        showlegend=False,
        title="Mean country life expectancy in 2007 (error bars show 95% CI)",
        xaxis_title="Life expectancy (years, 95% confidence interval)",
        xaxis_range=[48, 95],
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        margin={"l": 96, "r": 24, "t": 48, "b": 48},
    )
    return fig


EXAMPLE = {
    "source": "Plotly Express Gapminder dataset, country life expectancy by continent in 2007.",
    "question": "What kind of uncertainty interval do the horizontal whiskers represent?",
    "book": {
        "quote": "Always state explicitly what error bars represent, whether standard deviation, standard error, or a confidence interval",
        "page": 188,
    },
    "before": {
        "caption": "Horizontal whiskers surround each continent mean without stating whether they represent standard deviation, standard error, or a confidence interval.",
        "summary": "Africa averages 54.8 years while Europe averages 77.6 years and Oceania averages 80.7 years.",
    },
    "after": {
        "caption": "The title, axis label, and direct annotations state the 95% confidence interval half-width and country count for every continent.",
        "summary": "Africa averages 54.8 years (+/- 2.6, n=52) while Europe averages 77.6 years (+/- 1.1, n=30).",
    },
}
