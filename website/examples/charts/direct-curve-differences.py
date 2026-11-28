import plotly.express as px
import plotly.graph_objects as go


def load_data():
    frame = px.data.gapminder()
    us = frame[frame["country"] == "United States"].set_index("year")["gdpPercap"]
    ca = frame[frame["country"] == "Canada"].set_index("year")["gdpPercap"]
    years = sorted(int(y) for y in us.index)
    return [
        (year, round(float(us[year]), 0), round(float(ca[year]), 0), round(float(us[year] - ca[year]), 0))
        for year in years
    ]


def value_table(data):
    return {
        "columns": ["Year", "United States (constant USD)", "Canada (constant USD)", "Gap: US minus Canada (constant USD)"],
        "rows": [list(row) for row in data],
    }


def make_before(data) -> go.Figure:
    years = [row[0] for row in data]
    us_vals = [row[1] for row in data]
    ca_vals = [row[2] for row in data]
    fig = go.Figure()
    fig.add_trace(
        go.Scatter(
            x=years,
            y=us_vals,
            mode="lines",
            name="United States",
            line={"color": "#0072B2", "width": 2},
        )
    )
    fig.add_trace(
        go.Scatter(
            x=years,
            y=ca_vals,
            mode="lines",
            name="Canada",
            line={"color": "#E69F00", "width": 2, "dash": "dash"},
        )
    )
    fig.add_annotation(x=years[-1], y=us_vals[-1], text="US", showarrow=False, xanchor="left", xshift=6)
    fig.add_annotation(x=years[-1], y=ca_vals[-1], text="Canada", showarrow=False, xanchor="left", xshift=6)
    fig.update_layout(
        template="simple_white",
        showlegend=False,
        xaxis_title="Year",
        yaxis_title="GDP per capita (constant USD)",
        yaxis_range=[9000, 48000],
        margin={"l": 68, "r": 64, "t": 28, "b": 48},
    )
    return fig


def make_after(data) -> go.Figure:
    years = [row[0] for row in data]
    gaps = [row[3] for row in data]
    fig = go.Figure(
        go.Scatter(
            x=years,
            y=gaps,
            mode="lines+markers",
            name="US minus Canada",
            line={"color": "#0072B2", "width": 2.5},
            marker={"size": 6, "color": "#0072B2"},
        )
    )
    fig.add_annotation(
        x=years[0],
        y=gaps[0] + 450,
        text=f"+{int(gaps[0]):,} USD",
        showarrow=False,
        font={"size": 11, "color": "#334155"},
    )
    fig.add_annotation(
        x=years[-1],
        y=gaps[-1] + 450,
        text=f"+{int(gaps[-1]):,} USD",
        showarrow=False,
        xanchor="right",
        font={"size": 11, "color": "#0072B2"},
    )
    fig.update_layout(
        template="simple_white",
        showlegend=False,
        xaxis_title="Year",
        yaxis_title="US minus Canada GDP per capita (constant USD)",
        yaxis_range=[0, 8200],
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        margin={"l": 68, "r": 24, "t": 28, "b": 48},
    )
    return fig


EXAMPLE = {
    "source": "Plotly Express Gapminder dataset, United States and Canada GDP per capita (constant international dollars), 1952 to 2007.",
    "question": "Did the per-capita income gap between the United States and Canada narrow or widen after 1977?",
    "book": {
        "quote": "Judging vertical distances between two steep curves is systematically biased because the eye measures the shortest perpendicular distance instead",
        "page": 227,
    },
    "before": {
        "caption": "Two steeply rising lines force readers to subtract vertical heights mentally, making the gap look nearly constant over five decades.",
        "summary": "Both economies grew steeply from roughly 11,000 to 14,000 USD in 1952 to over 36,000 USD in 2007.",
    },
    "after": {
        "caption": "Plotting the US-minus-Canada difference directly exposes the 1972 to 1982 dip to 2,000 USD followed by a rapid widening to 6,632 USD.",
        "summary": "The gap narrowed from 2,623 USD in 1952 to 2,120 USD in 1982, then tripled to 6,632 USD by 2007.",
    },
}
