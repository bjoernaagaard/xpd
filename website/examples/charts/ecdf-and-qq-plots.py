import numpy as np
import plotly.express as px
import plotly.graph_objects as go


def load_data():
    bills = sorted(round(float(v), 2) for v in px.data.tips()["total_bill"].to_numpy())
    return bills


def value_table(data):
    arr = np.array(data, dtype=float)
    return {
        "columns": ["Percentile", "Bill (USD)"],
        "rows": [
            ["10th", round(float(np.quantile(arr, 0.10)), 2)],
            ["25th", round(float(np.quantile(arr, 0.25)), 2)],
            ["50th (median)", round(float(np.quantile(arr, 0.50)), 2)],
            ["75th", round(float(np.quantile(arr, 0.75)), 2)],
            ["90th", round(float(np.quantile(arr, 0.90)), 2)],
        ],
    }


def make_before(data) -> go.Figure:
    fig = go.Figure(
        go.Histogram(
            x=data,
            xbins={"start": 0, "end": 55, "size": 11},
            marker={"color": "#0072B2"},
        )
    )
    fig.update_layout(
        template="simple_white",
        xaxis_title="Restaurant bill (USD)",
        yaxis_title="Count",
        margin={"l": 56, "r": 24, "t": 28, "b": 48},
    )
    return fig


def make_after(data) -> go.Figure:
    arr = np.array(data, dtype=float)
    ecdf_y = np.arange(1, len(arr) + 1) / len(arr)
    med = float(np.median(arr))
    p90 = float(np.quantile(arr, 0.90))
    fig = go.Figure(
        go.Scatter(
            x=arr,
            y=ecdf_y,
            mode="lines",
            line={"color": "#0072B2", "width": 2.5, "shape": "hv"},
            name="Empirical CDF",
        )
    )
    fig.add_trace(
        go.Scatter(
            x=[med, p90],
            y=[0.50, 0.90],
            mode="markers",
            marker={"size": 8, "color": "#D55E00"},
            showlegend=False,
        )
    )
    fig.add_annotation(
        x=med + 1.2,
        y=0.50,
        text=f"Median: {med:.2f} USD",
        showarrow=False,
        xanchor="left",
        font={"size": 12, "color": "#D55E00"},
    )
    fig.add_annotation(
        x=p90 + 1.2,
        y=0.90,
        text=f"90th pct: {p90:.2f} USD",
        showarrow=False,
        xanchor="left",
        font={"size": 12, "color": "#D55E00"},
    )
    fig.update_layout(
        template="simple_white",
        showlegend=False,
        xaxis_title="Restaurant bill (USD)",
        yaxis_title="Cumulative proportion of checks",
        yaxis_range=[0, 1.04],
        xaxis_range=[0, 54],
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        margin={"l": 64, "r": 24, "t": 28, "b": 48},
    )
    return fig


EXAMPLE = {
    "source": "Plotly Express Tips dataset, 244 restaurant bills.",
    "question": "What share of checks fall below 20 USD or above the 90th percentile without choosing arbitrary bin widths?",
    "book": {
        "quote": "Empirical cumulative distribution functions display all data points directly without arbitrary bin width or bandwidth parameters",
        "page": 71,
    },
    "before": {
        "caption": "Five wide 11 USD histogram bins obscure the exact median, upper tail, and concentration between 12 and 20 USD.",
        "summary": "Most checks land in the 11 to 22 USD bin, with exact quantiles unreadable from the coarse bars.",
    },
    "after": {
        "caption": "An empirical cumulative distribution step curve displays all 244 bills with zero smoothing parameters and marks the 50th and 90th percentiles directly.",
        "summary": "Half of all checks fall below 17.80 USD and 90% fall below 32.23 USD.",
    },
}
