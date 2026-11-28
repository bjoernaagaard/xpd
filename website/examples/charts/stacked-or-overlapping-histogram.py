import numpy as np
import plotly.express as px
import plotly.graph_objects as go


def load_data():
    tips = px.data.tips()
    lunch = [round(float(v), 2) for v in tips[tips["time"] == "Lunch"]["total_bill"]]
    dinner = [round(float(v), 2) for v in tips[tips["time"] == "Dinner"]["total_bill"]]
    return {"lunch": lunch, "dinner": dinner}


def value_table(data):
    return {
        "columns": ["Service", "Checks", "Median bill (USD)", "Mean bill (USD)"],
        "rows": [
            [
                "Lunch",
                len(data["lunch"]),
                round(float(np.median(data["lunch"])), 2),
                round(float(np.mean(data["lunch"])), 2),
            ],
            [
                "Dinner",
                len(data["dinner"]),
                round(float(np.median(data["dinner"])), 2),
                round(float(np.mean(data["dinner"])), 2),
            ],
        ],
    }


def make_before(data) -> go.Figure:
    fig = go.Figure()
    fig.add_trace(
        go.Histogram(x=data["dinner"], name="Dinner", marker={"color": "#0072B2"}, nbinsx=16)
    )
    fig.add_trace(
        go.Histogram(x=data["lunch"], name="Lunch", marker={"color": "#E69F00"}, nbinsx=16)
    )
    fig.update_layout(
        template="simple_white",
        barmode="stack",
        xaxis_title="Restaurant bill (USD)",
        yaxis_title="Count",
        margin={"l": 56, "r": 24, "t": 28, "b": 48},
    )
    return fig


def make_after(data) -> go.Figure:
    grid = np.linspace(0.0, 52.0, 180)
    bw = 3.2
    fig = go.Figure()
    specs = [
        ("Lunch", data["lunch"], "#E69F00", "rgba(230, 159, 0, 0.30)", 13.5),
        ("Dinner", data["dinner"], "#0072B2", "rgba(0, 114, 178, 0.25)", 24.0),
    ]
    for label, values, stroke, fill, anchor_x in specs:
        arr = np.array(values, dtype=float)
        density = np.mean(
            np.exp(-0.5 * ((grid[:, None] - arr[None, :]) / bw) ** 2)
            + np.exp(-0.5 * ((grid[:, None] + arr[None, :]) / bw) ** 2),
            axis=1,
        ) / (bw * np.sqrt(2 * np.pi))
        fig.add_trace(
            go.Scatter(
                x=grid,
                y=density,
                mode="lines",
                name=label,
                fill="tozeroy",
                line={"color": stroke, "width": 2.5},
                fillcolor=fill,
            )
        )
        idx = int(np.argmin(np.abs(grid - anchor_x)))
        fig.add_annotation(
            x=float(grid[idx]),
            y=float(density[idx]) + 0.008,
            text=label,
            showarrow=False,
            font={"size": 12, "color": stroke},
        )
    fig.update_layout(
        template="simple_white",
        showlegend=False,
        xaxis_title="Restaurant bill (USD)",
        yaxis_title="Density",
        xaxis_range=[0, 52],
        yaxis_range=[0, 0.11],
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        margin={"l": 56, "r": 24, "t": 28, "b": 48},
    )
    return fig


EXAMPLE = {
    "source": "Plotly Express Tips dataset, lunch (n=68) and dinner (n=176) restaurant bills.",
    "question": "How does the shape of lunch bills compare with dinner bills?",
    "book": {
        "quote": "Stacked histograms are confusing because the upper bars no longer share a common baseline",
        "page": 64,
    },
    "before": {
        "caption": "Stacking lunch bars on top of dinner bars gives lunch a jagged moving baseline so readers cannot judge its peak or spread.",
        "summary": "Lunch checks center around a 15.96 USD median while dinner checks center around 18.39 USD.",
    },
    "after": {
        "caption": "Reflected semi-transparent density curves share the zero baseline and separate lunch and dinner shapes cleanly.",
        "summary": "Lunch bills concentrate sharply around 13 to 17 USD while dinner bills extend into a wider right tail.",
    },
}
