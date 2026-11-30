import plotly.graph_objects as go


def load_data():
    return [
        (10, 44),
        (15, 54),
        (20, 64),
        (25, 70),
        (30, 73),
        (35, 70),
        (40, 64),
    ]


def value_table(data):
    return {
        "columns": ["Reactor temperature (°C)", "Product yield (%)"],
        "rows": [list(row) for row in data],
    }


def yield_points(data):
    temperatures, yields = zip(*data, strict=True)
    return go.Scatter(
        x=temperatures,
        y=yields,
        mode="markers",
        marker={"color": "#1f2937", "size": 8},
        hovertemplate="%{x} °C: %{y}% measured<extra></extra>",
    )


def yield_layout(fig):
    fig.update_layout(
        template="simple_white",
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        title="Product yield by reactor temperature",
        xaxis={"title": "Reactor temperature (°C)", "range": [7, 68]},
        yaxis={"title": "Product yield (%)", "range": [38, 90]},
        showlegend=False,
        margin={"l": 78, "r": 24, "t": 56, "b": 60},
    )
    return fig


def make_before(data) -> go.Figure:
    temperatures, yields = zip(*data, strict=True)
    mean_temperature = sum(temperatures) / len(data)
    mean_yield = sum(yields) / len(data)
    slope = sum(
        (temperature - mean_temperature) * (value - mean_yield) for temperature, value in data
    ) / sum((temperature - mean_temperature) ** 2 for temperature in temperatures)
    fit_extent = [temperatures[0], 65]
    fig = go.Figure(
        go.Scatter(
            x=fit_extent,
            y=[mean_yield + slope * (temperature - mean_temperature) for temperature in fit_extent],
            mode="lines",
            line_color="#356890",
            hovertemplate="%{x} °C: %{y:.1f}% fitted<extra></extra>",
        )
    )
    fig.add_trace(yield_points(data))
    return yield_layout(fig)


def make_after(data) -> go.Figure:
    temperatures, yields = zip(*data, strict=True)
    fig = go.Figure(
        go.Scatter(
            x=temperatures,
            y=yields,
            mode="lines",
            line={"color": "#356890", "width": 2},
            hoverinfo="skip",
        )
    )
    fig.add_trace(yield_points(data))
    yield_layout(fig)
    fig.add_vrect(
        x0=temperatures[-1],
        x1=68,
        fillcolor="#e8edf2",
        line_width=0,
        layer="below",
    )
    fig.add_annotation(x=54, y=83, text="No measurements", showarrow=False)
    return fig


EXAMPLE = {
    "source": "Illustrative yield measurements from seven reactor temperature trials.",
    "question": "Where does the measured yield peak, and how far do the trials extend?",
    "book": {
        "quote": "visually expressing the stupendous extrapolation beyond all previous experience",
        "page": 45,
    },
    "before": {
        "caption": (
            "A straight fit hides the downturn and extends into temperatures that were never "
            "tested."
        ),
        "summary": (
            "Measured yield fell from 73 percent at 30 degrees to 64 percent at 40 degrees, while "
            "the fit rises through 65 degrees."
        ),
    },
    "after": {
        "caption": (
            "Connected observations show the downturn, and shading marks temperatures above the "
            "last trial."
        ),
        "summary": (
            "Measured yield peaked at 73 percent at 30 degrees, and the trials ended at 40 degrees."
        ),
    },
}
