import plotly.express as px
import plotly.graph_objects as go


def load_data():
    stocks = px.data.stocks().iloc[:53]
    tickers = ("AAPL", "AMZN", "FB", "MSFT")
    return [
        (ticker, str(row.date), round(float(getattr(row, ticker)), 3))
        for ticker in tickers
        for row in stocks.itertuples(index=False)
    ]


def value_table(data):
    return {
        "columns": ["Ticker", "Week", "Indexed price (first week = 1)"],
        "rows": [list(row) for row in data],
    }


def make_before(data) -> go.Figure:
    colors = {"AAPL": "#0072B2", "AMZN": "#E69F00", "FB": "#CC79A7", "MSFT": "#000000"}
    fig = go.Figure()
    for ticker in ("AAPL", "AMZN", "FB", "MSFT"):
        dates, vals = zip(
            *((d, v) for name, d, v in data if name == ticker), strict=True
        )
        fig.add_trace(
            go.Scatter(
                x=dates,
                y=vals,
                name=ticker,
                mode="lines",
                line={"width": 2, "color": colors[ticker]},
            )
        )
    fig.update_layout(
        template="simple_white",
        showlegend=True,
        yaxis_title="Indexed price (first week = 1)",
    )
    return fig


def make_after(data) -> go.Figure:
    colors = {"AMZN": "#E69F00", "MSFT": "#0072B2", "AAPL": "#CC79A7", "FB": "#000000"}
    ranked = sorted(
        ("AAPL", "AMZN", "FB", "MSFT"),
        key=lambda t: [v for name, _, v in data if name == t][-1],
        reverse=True,
    )
    fig = go.Figure()
    for ticker in ranked:
        dates, vals = zip(
            *((d, v) for name, d, v in data if name == ticker), strict=True
        )
        fig.add_trace(
            go.Scatter(
                x=dates,
                y=vals,
                name=ticker,
                mode="lines",
                line={"width": 2, "color": colors[ticker]},
            )
        )
        fig.add_annotation(
            x=dates[-1],
            y=vals[-1],
            text=ticker,
            showarrow=False,
            xanchor="left",
            xshift=6,
            font={"color": colors[ticker], "size": 12},
        )
    fig.update_layout(
        template="simple_white",
        showlegend=False,
        yaxis_title="Indexed price (first week = 1)",
        yaxis_range=[0.65, 1.85],
        margin={"r": 64},
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
    )
    return fig


EXAMPLE = {
    "source": "Plotly Express Stocks dataset, first 53 weekly observations for four tech stocks.",
    "question": "Which stock finished highest and which finished lowest over 2018?",
    "book": {
        "quote": "If there is a visual ordering in your data, make sure to match it in the legend",
        "page": 248,
    },
    "before": {
        "caption": "Alphabetical legend order places Apple first and Facebook third even though Amazon finishes highest and Facebook finishes lowest.",
        "summary": "At year end Amazon stands near 1.24, Microsoft near 1.15, Apple near 0.85, and Facebook near 0.72.",
    },
    "after": {
        "caption": "Ordering traces by their final level and placing direct labels beside the line ends aligns text order with the curves.",
        "summary": "At year end Amazon stands near 1.24, Microsoft near 1.15, Apple near 0.85, and Facebook near 0.72.",
    },
}
