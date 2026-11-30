import plotly.graph_objects as go


def load_data():
    return [
        ("Jan", 42, "Observed"),
        ("Feb", 44, "Observed"),
        ("Mar", 43, "Observed"),
        ("Apr", 48, "Observed"),
        ("May", 51, "Observed"),
        ("Jun", 54, "Forecast"),
        ("Jul", 58, "Forecast"),
        ("Aug", 60, "Forecast"),
    ]


def value_table(data):
    return {"columns": ["Month", "Demand (MWh)", "Status"], "rows": [list(row) for row in data]}


def demand_figure():
    fig = go.Figure()
    fig.update_layout(
        template="simple_white",
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        title="Monthly electricity demand",
        yaxis={"title": "Demand (MWh)", "range": [38, 66]},
        xaxis_tickangle=0,
        margin={"l": 76, "r": 36, "t": 56, "b": 52},
        showlegend=False,
    )
    return fig


def make_before(data) -> go.Figure:
    months, demand, _ = zip(*data, strict=True)
    fig = demand_figure()
    fig.add_scatter(x=months, y=demand, mode="lines+markers", line_color="#356890")
    return fig


def make_after(data) -> go.Figure:
    observed = [row for row in data if row[2] == "Observed"]
    forecast = [row for row in data if row[2] == "Forecast"]
    fig = demand_figure()
    for label, rows, dash, symbol in (
        ("Observed", observed, "solid", "circle"),
        ("Forecast", [observed[-1], *forecast], "dash", "circle-open"),
    ):
        months, demand, _ = zip(*rows, strict=True)
        fig.add_scatter(
            x=months,
            y=demand,
            mode="lines+markers",
            line={"color": "#356890", "dash": dash},
            marker={"symbol": symbol},
            customdata=[row[2] for row in rows],
            hovertemplate="%{x}: %{y} MWh (%{customdata})<extra></extra>",
        )
        fig.add_annotation(
            x=months[-1],
            y=demand[-1],
            text=label,
            showarrow=False,
            yshift=10,
            yanchor="bottom",
        )
    return fig


EXAMPLE = {
    "source": "Illustrative utility demand records with a three month forecast.",
    "question": "Where do the meter readings end and the forecast begin?",
    "book": {"quote": "resolve this dilemma by pointing it out in the figure caption", "page": 133},
    "before": {
        "caption": (
            "A single solid line and identical markers make forecast values look like meter "
            "readings."
        ),
        "summary": "The line rises from 42 MWh in January to 60 MWh in August.",
    },
    "after": {
        "caption": (
            "A labeled dashed segment begins at the last reading and continues through the "
            "forecast months."
        ),
        "summary": "May was the last observed month at 51 MWh, and the August forecast is 60 MWh.",
    },
}
