import numpy as np
import plotly.graph_objects as go


def load_data():
    return {
        "Control": [11.2, 12.0, 12.4, 12.9, 13.5, 14.1, 14.8, 15.6],
        "Dose A": [13.1, 14.4, 15.0, 15.8, 16.2, 16.9, 17.4, 21.5],
        "Dose B": [15.2, 16.0, 16.8, 17.5, 18.1, 18.7, 19.2, 20.1],
    }


def value_table(data):
    return {
        "columns": ["Group", "n", "Median response", "Min", "Max"],
        "rows": [
            [
                group,
                len(vals),
                round(float(np.median(vals)), 2),
                round(min(vals), 2),
                round(max(vals), 2),
            ]
            for group, vals in data.items()
        ],
    }


def make_before(data) -> go.Figure:
    fig = go.Figure()
    palette = ["#0072B2", "#E69F00", "#009E73"]
    for (group, vals), color in zip(data.items(), palette, strict=True):
        fig.add_trace(
            go.Violin(
                y=vals,
                name=group,
                box_visible=True,
                meanline_visible=True,
                fillcolor=color,
                line={"color": "#1f2937"},
                opacity=0.6,
            )
        )
    fig.update_layout(
        template="simple_white",
        showlegend=False,
        yaxis_title="Response (units)",
        margin={"l": 56, "r": 24, "t": 28, "b": 48},
    )
    return fig


def make_after(data) -> go.Figure:
    fig = go.Figure()
    groups = list(data.keys())
    palette = ["#0072B2", "#E69F00", "#009E73"]
    offsets = [-0.14, -0.10, -0.06, -0.02, 0.02, 0.06, 0.10, 0.14]
    for idx, (group, color) in enumerate(zip(groups, palette, strict=True)):
        vals = data[group]
        med = float(np.median(vals))
        fig.add_trace(
            go.Scatter(
                x=[idx + offset for offset in offsets],
                y=vals,
                mode="markers",
                name=group,
                marker={"size": 9, "color": color, "opacity": 0.85},
            )
        )
        fig.add_trace(
            go.Scatter(
                x=[idx - 0.22, idx + 0.22],
                y=[med, med],
                mode="lines",
                line={"color": "#1f2937", "width": 3},
                showlegend=False,
            )
        )
        fig.add_annotation(
            x=idx,
            y=max(vals) + 0.8,
            text=f"n = {len(vals)}",
            showarrow=False,
            font={"size": 11, "color": "#475569"},
        )
    fig.update_layout(
        template="simple_white",
        showlegend=False,
        xaxis={
            "tickmode": "array",
            "tickvals": list(range(len(groups))),
            "ticktext": groups,
        },
        yaxis_title="Response (units, bars show median)",
        yaxis_range=[10, 23.5],
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        margin={"l": 56, "r": 24, "t": 28, "b": 48},
    )
    return fig


EXAMPLE = {
    "source": "Synthetic small-sample experiment (n = 8 observations per group) for illustrating sparse violin density artifacts.",
    "question": "How many observations support each treatment group, and is there an outlier in Dose A?",
    "book": {
        "quote": "Violin plots can give the impression of dense, smooth distributions even when drawn from only a handful of points",
        "page": 84,
    },
    "before": {
        "caption": "Smooth violin shapes constructed from 8 observations per group imply continuous density and obscure the single high outlier in Dose A.",
        "summary": "Medians rise from 13.2 (Control) to 16.0 (Dose A) and 17.8 (Dose B), with one Dose A point at 21.5.",
    },
    "after": {
        "caption": "Plotting all 8 individual points with horizontal median bars exposes the sample size and shows the single 21.5 outlier directly.",
        "summary": "Each group contains 8 measurements, and Dose A carries one clear high value at 21.5.",
    },
}
