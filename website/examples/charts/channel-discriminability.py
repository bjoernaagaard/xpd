import plotly.graph_objects as go

Row = tuple[str, int, int, str]


def value_table(data: list[Row]) -> dict[str, list]:
    return {
        "columns": ["Sample", "Dose (mg)", "Recovery (%)", "Method"],
        "rows": [list(row) for row in data],
    }


def _style_figure(fig: go.Figure, **layout: object) -> go.Figure:
    fig.update_layout(
        template="simple_white",
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        title={"text": "Sample recovery by extraction method", "x": 0.02, "xanchor": "left"},
        margin={"l": 72, "r": 32, "t": 68, "b": 60},
        showlegend=False,
        **layout,
    )
    return fig


def load_data() -> list[Row]:
    return [
        ("C1", 20, 66, "Cold"),
        ("C2", 40, 70, "Cold"),
        ("C3", 60, 75, "Cold"),
        ("W1", 20, 72, "Warm"),
        ("W2", 40, 78, "Warm"),
        ("W3", 60, 82, "Warm"),
        ("H1", 20, 81, "Heated"),
        ("H2", 40, 86, "Heated"),
        ("H3", 60, 90, "Heated"),
    ]


def _recovery_scatter(data: list[Row], symbols: tuple[str, ...], size: int) -> go.Figure:
    fig = go.Figure()
    for method, symbol in zip(("Cold", "Warm", "Heated"), symbols, strict=True):
        samples, doses, recoveries = zip(
            *(row[:3] for row in data if row[3] == method), strict=True
        )
        fig.add_scatter(
            x=doses,
            y=recoveries,
            text=samples,
            name=method,
            mode="markers",
            marker={"symbol": symbol, "size": size, "color": "#1d5d84"},
        )
    _style_figure(
        fig,
        xaxis={"title": "Dose (mg)", "range": [10, 70], "tickvals": [20, 40, 60]},
        yaxis={"title": "Recovery (%)", "range": [60, 95]},
    )
    return fig.update_layout(showlegend=True, legend={"title": "Method"})


def make_before(data: list[Row]) -> go.Figure:
    return _recovery_scatter(data, ("circle", "octagon", "hexagon"), 7)


def make_after(data: list[Row]) -> go.Figure:
    return _recovery_scatter(data, ("circle", "square", "diamond"), 14)


EXAMPLE = {
    "source": "Illustrative data for a laboratory recovery trial.",
    "question": "Which extraction method reached 90 percent recovery at 60 mg?",
    "book": {
        "quote": "which reduce well, maintaining legibility even with individual areas",
        "page": 142,
    },
    "before": {
        "caption": (
            "Small circle, octagon and hexagon symbols look nearly identical at the displayed size."
        ),
        "summary": "At 60 mg, Cold reached 75 percent, Warm 82 percent and Heated 90 percent.",
    },
    "after": {
        "caption": (
            "Larger circles, squares and diamonds have distinct silhouettes that are easy "
            "to match to the legend."
        ),
        "summary": "At 60 mg, Cold reached 75 percent, Warm 82 percent and Heated 90 percent.",
    },
}
