import numpy as np
import plotly.express as px
import plotly.graph_objects as go


def load_data():
    bills = np.sort(px.data.tips()["total_bill"].to_numpy(dtype=float))
    quantiles = np.linspace(0.025, 0.975, 20)
    dots = [round(float(np.quantile(bills, q)), 2) for q in quantiles]
    return {"bills": [round(float(v), 2) for v in bills], "dots": dots}


def value_table(data):
    return {
        "columns": ["Quantile index (1 to 20)", "Representative bill (USD)"],
        "rows": [[idx + 1, val] for idx, val in enumerate(data["dots"])],
    }


def make_before(data) -> go.Figure:
    bills = np.array(data["bills"], dtype=float)
    grid = np.linspace(0.0, 52.0, 200)
    bw = 3.2
    density = np.mean(
        np.exp(-0.5 * ((grid[:, None] - bills[None, :]) / bw) ** 2)
        + np.exp(-0.5 * ((grid[:, None] + bills[None, :]) / bw) ** 2),
        axis=1,
    ) / (bw * np.sqrt(2 * np.pi))
    fig = go.Figure(
        go.Scatter(
            x=grid,
            y=density,
            mode="lines",
            fill="tozeroy",
            line={"color": "#0072B2", "width": 2},
            fillcolor="rgba(0, 114, 178, 0.35)",
        )
    )
    fig.add_vline(x=30, line_dash="dash", line_color="#64748b")
    fig.update_layout(
        template="simple_white",
        xaxis_title="Restaurant bill (USD)",
        yaxis_title="Probability density",
        margin={"l": 64, "r": 24, "t": 28, "b": 48},
    )
    return fig


def make_after(data) -> go.Figure:
    dots = data["dots"]
    bins = {}
    below_x, below_y = [], []
    above_x, above_y = [], []
    for val in dots:
        bucket = round(val / 3.0) * 3.0
        level = bins.get(bucket, 0) + 1
        bins[bucket] = level
        if val >= 30.0:
            above_x.append(bucket)
            above_y.append(level)
        else:
            below_x.append(bucket)
            below_y.append(level)
    fig = go.Figure()
    fig.add_trace(
        go.Scatter(
            x=below_x,
            y=below_y,
            mode="markers",
            name="Under 30 USD (17 of 20)",
            marker={"size": 16, "color": "#0072B2"},
        )
    )
    fig.add_trace(
        go.Scatter(
            x=above_x,
            y=above_y,
            mode="markers",
            name="30 USD or more (3 of 20)",
            marker={"size": 16, "color": "#D55E00"},
        )
    )
    fig.add_vline(x=28.5, line_dash="dash", line_color="#64748b")
    fig.add_annotation(
        x=30.0,
        y=4.2,
        text="3 in 20 bills (15%) reach 30 USD or more",
        showarrow=False,
        xanchor="left",
        font={"size": 12, "color": "#D55E00"},
    )
    fig.update_layout(
        template="simple_white",
        showlegend=False,
        xaxis_title="Restaurant bill (USD, each dot = 5% of checks)",
        yaxis={"visible": False, "range": [0.2, 5.2]},
        xaxis_range=[4, 48],
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        margin={"l": 24, "r": 24, "t": 32, "b": 48},
    )
    return fig


EXAMPLE = {
    "source": "Plotly Express Tips dataset, 20 equal-probability quantiles of 244 restaurant bills.",
    "question": "How likely is a restaurant check to reach 30 USD or more?",
    "book": {
        "quote": "Discretizing a probability distribution into countable outcomes lets readers judge tail risk by counting dots",
        "page": 184,
    },
    "before": {
        "caption": "A continuous probability density curve requires readers to integrate shaded tail area visually past the 30 USD line.",
        "summary": "Bills peak near 16 USD and extend past 45 USD, with an unlabelled tail beyond 30 USD.",
    },
    "after": {
        "caption": "Twenty countable quantile dots turn tail probability into frequency framing where each orange dot equals 5% of checks.",
        "summary": "Three of the 20 quantile dots fall at or above 30 USD (15% of checks).",
    },
}
