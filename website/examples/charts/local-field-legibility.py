import plotly.graph_objects as go

Row = tuple[int, int, int]


def value_table(data: list[Row]) -> dict[str, list]:
    return {
        "columns": ["Easting (m)", "Northing (m)", "Temperature (°C)"],
        "rows": [list(row) for row in data],
    }


def _style_figure(fig: go.Figure, **layout: object) -> go.Figure:
    fig.update_layout(
        template="simple_white",
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        title={"text": "Water temperatures near an outlet", "x": 0.02, "xanchor": "left"},
        margin={"l": 72, "r": 32, "t": 84, "b": 64},
        showlegend=False,
        **layout,
    )
    return fig


def load_data() -> list[Row]:
    temperatures = [
        [18, 18, 19, 19, 19],
        [18, 19, 20, 23, 21],
        [18, 19, 22, 30, 24],
        [18, 19, 21, 26, 22],
        [18, 18, 19, 21, 20],
    ]
    return [
        (10 * column, 10 * row, temperature)
        for row, readings in enumerate(temperatures)
        for column, temperature in enumerate(readings)
    ]


def _temperature_contours(data: list[Row], step: float, coloring: str) -> go.Figure:
    eastings = sorted({east for east, _, _ in data})
    northings = sorted({north for _, north, _ in data})
    temperatures = {(east, north): value for east, north, value in data}
    fig = go.Figure(
        go.Contour(
            x=eastings,
            y=northings,
            z=[[temperatures[east, north] for east in eastings] for north in northings],
            contours={
                "start": 18,
                "end": 30,
                "size": step,
                "coloring": coloring,
                "showlabels": True,
                "labelfont": {"color": "#172b3b", "size": 11},
            },
            colorscale=[[0, "#f2f6f8"], [1, "#81accc"]],
            line={"color": "#345c79", "width": 1},
            colorbar={"title": "°C", "tickvals": [18, 20, 22, 24, 26, 28, 30]},
            showscale=coloring == "fill",
            hovertemplate="%{x} m east, %{y} m north: %{z} °C<extra></extra>",
        )
    )
    return _style_figure(
        fig,
        xaxis={"title": "Easting (m)", "constrain": "domain"},
        yaxis={"title": "Northing (m)", "scaleanchor": "x", "scaleratio": 1},
    )


def make_before(data: list[Row]) -> go.Figure:
    return _temperature_contours(data, 0.5, "lines")


def make_after(data: list[Row]) -> go.Figure:
    return _temperature_contours(data, 2, "fill")


EXAMPLE = {
    "source": "Illustrative data for a pond survey on a 10 meter sampling grid.",
    "question": "Where does water temperature rise above 24 degrees Celsius?",
    "book": {
        "quote": "noticeable boundaries will emerge where attribute values change",
        "page": 281,
    },
    "before": {
        "caption": (
            "Half degree contours pack into the small area by the outlet and their labels "
            "obscure the warm boundary."
        ),
        "summary": (
            "The warmest sample is 30 degrees Celsius at 30 meters east and 20 meters north."
        ),
    },
    "after": {
        "caption": (
            "Two degree contours with a soft temperature fill separate the warm pocket "
            "from the surrounding water."
        ),
        "summary": (
            "The warmest sample is 30 degrees Celsius at 30 meters east and 20 meters north."
        ),
    },
}
