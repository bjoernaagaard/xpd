import plotly.express as px
import plotly.graph_objects as go


def load_data():
    tips = px.data.tips()
    totals = tips.groupby("day", as_index=False)["total_bill"].mean()
    order = {"Thur": 0, "Fri": 1, "Sat": 2, "Sun": 3}
    totals["rank"] = totals["day"].map(order)
    totals = totals.sort_values("total_bill")
    return [
        (str(day), round(float(avg), 2))
        for day, avg in totals[["day", "total_bill"]].itertuples(index=False, name=None)
    ]


def value_table(data):
    return {"columns": ["Day", "Mean bill (USD)"], "rows": [list(row) for row in data]}


def make_before(data) -> go.Figure:
    days, bills = zip(*data, strict=True)
    fig = go.Figure(
        go.Bar(
            x=bills,
            y=days,
            orientation="h",
            marker={"color": ["#ff0000", "#00ff00", "#0000ff", "#ff00ff"]},
        )
    )
    fig.update_layout(template="simple_white", xaxis_title="Mean bill (USD)")
    return fig


def make_after(data) -> go.Figure:
    days, bills = zip(*data, strict=True)
    fig = go.Figure(
        go.Bar(
            x=bills,
            y=days,
            orientation="h",
            marker={"color": "#0072B2"},
            text=[f"${v:.2f}" for v in bills],
            textposition="outside",
        )
    )
    fig.update_layout(
        template="simple_white",
        xaxis_title="Mean bill (USD)",
        xaxis_range=[0, 26],
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
    )
    return fig


EXAMPLE = {
    "source": "Plotly Express Tips dataset, mean restaurant bill by day of week.",
    "question": "Which day has the highest average bill?",
    "book": {
        "quote": "Avoid large filled areas of overly saturated colors",
        "page": 236,
    },
    "before": {
        "caption": "Neon red, green, blue, and magenta fills overpower the axis labels and make careful bar-length comparison uncomfortable.",
        "summary": "Mean bills run from 17.15 USD on Friday to 21.41 USD on Sunday.",
    },
    "after": {
        "caption": "One calm Okabe-Ito blue fill keeps focus on the sorted lengths and direct dollar values.",
        "summary": "Mean bills run from 17.15 USD on Friday to 21.41 USD on Sunday.",
    },
}
