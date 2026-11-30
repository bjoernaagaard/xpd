import plotly.graph_objects as go

Row = tuple[int, int]


def value_table(data: list[Row]) -> dict[str, list]:
    return {
        "columns": ["Irrigation (mm)", "Yield (kg per plot)"],
        "rows": [list(row) for row in data],
    }


def _style_figure(fig: go.Figure, **layout: object) -> go.Figure:
    fig.update_layout(
        template="simple_white",
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        title={
            "text": "Lettuce yield under different irrigation levels",
            "x": 0.02,
            "xanchor": "left",
        },
        margin={"l": 72, "r": 32, "t": 68, "b": 60},
        showlegend=False,
        **layout,
    )
    return fig


def load_data() -> list[Row]:
    return [(20, 12), (35, 17), (45, 21), (60, 24), (80, 23), (95, 22)]


def _yield_scatter(x: tuple[int, ...], y: tuple[int, ...], x_title: str, y_title: str) -> go.Figure:
    fig = go.Figure(go.Scatter(x=x, y=y, mode="markers", marker={"color": "#1d5d84", "size": 11}))
    return _style_figure(fig, xaxis_title=x_title, yaxis_title=y_title)


def make_before(data: list[Row]) -> go.Figure:
    irrigation, yield_kg = zip(*data, strict=True)
    return _yield_scatter(yield_kg, irrigation, "Yield (kg per plot)", "Irrigation (mm)")


def make_after(data: list[Row]) -> go.Figure:
    irrigation, yield_kg = zip(*data, strict=True)
    return _yield_scatter(irrigation, yield_kg, "Irrigation (mm)", "Yield (kg per plot)")


EXAMPLE = {
    "source": "Illustrative data for a lettuce irrigation trial.",
    "question": "How does lettuce yield change as irrigation increases?",
    "book": {"quote": "is now on the horizontal scale with earlier times on the left", "page": 41},
    "before": {
        "caption": (
            "Irrigation is on the vertical axis, so following the predictor from low to "
            "high means reading up the plot."
        ),
        "summary": (
            "Yield rises from 12 kg at 20 mm to 24 kg at 60 mm, then slips to 23 kg at 80 mm."
        ),
    },
    "after": {
        "caption": "Irrigation runs from left to right and yield is read vertically at each dose.",
        "summary": (
            "Yield rises from 12 kg at 20 mm to 24 kg at 60 mm, then slips to 23 kg at 80 mm."
        ),
    },
}
