import plotly.express as px
import plotly.graph_objects as go


def load_data():
    iris = px.data.iris()
    setosa = iris[iris["species"] == "setosa"]
    return [
        (round(float(sl), 2), round(float(sw), 2))
        for sl, sw in setosa[["sepal_length", "sepal_width"]].itertuples(index=False, name=None)
    ]


def value_table(data):
    xs = [row[0] for row in data]
    ys = [row[1] for row in data]
    return {
        "columns": ["Measurement", "Min (cm)", "Max (cm)", "Count"],
        "rows": [
            ["Sepal length", min(xs), max(xs), len(xs)],
            ["Sepal width", min(ys), max(ys), len(ys)],
        ],
    }


def make_before(data) -> go.Figure:
    xs = [row[0] for row in data]
    ys = [row[1] for row in data]
    fig = go.Figure(
        go.Scatter(
            x=xs,
            y=ys,
            mode="markers",
            marker={"size": 9, "color": "#0072B2", "opacity": 0.75},
        )
    )
    fig.update_layout(
        template="simple_white",
        xaxis_title="Sepal length (cm)",
        yaxis_title="Sepal width (cm)",
        xaxis_range=[min(xs), max(xs)],
        yaxis_range=[min(ys), max(ys)],
        margin={"l": 60, "r": 24, "t": 28, "b": 48},
    )
    return fig


def make_after(data) -> go.Figure:
    xs = [row[0] for row in data]
    ys = [row[1] for row in data]
    fig = go.Figure(
        go.Scatter(
            x=xs,
            y=ys,
            mode="markers",
            marker={"size": 9, "color": "#0072B2", "opacity": 0.75},
        )
    )
    fig.update_layout(
        template="simple_white",
        xaxis_title="Sepal length (cm)",
        yaxis_title="Sepal width (cm)",
        xaxis_range=[min(xs) - 0.12, max(xs) + 0.12],
        yaxis_range=[min(ys) - 0.18, max(ys) + 0.18],
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        margin={"l": 60, "r": 24, "t": 28, "b": 48},
    )
    return fig


EXAMPLE = {
    "source": "Plotly Express Iris dataset, 50 Iris setosa observations.",
    "question": "Are the extreme minimum and maximum flowers clearly visible or clipped by the axis lines?",
    "book": {
        "quote": "Do not let the data rectangle coincide with the scale-line rectangle, and inset the data slightly inside the frame",
        "page": 32,
    },
    "before": {
        "caption": "Setting axis limits exactly to the data minimum and maximum slices the extreme markers (4.3 cm length and 2.3 cm width) in half along the frame lines.",
        "summary": "Setosa sepals span 4.3 to 5.8 cm in length and 2.3 to 4.4 cm in width.",
    },
    "after": {
        "caption": "Expanding both axis ranges by roughly 6% insets every observation cleanly inside the plotting frame.",
        "summary": "All 50 setosa observations, including the smallest at (4.5, 2.3) cm and largest at (5.7, 4.4) cm, appear whole.",
    },
}
