import plotly.graph_objects as go

Row = tuple[str, int, int]


def value_table(data: list[Row]) -> dict[str, list]:
    return {"columns": ["Branch", "April loans", "May loans"], "rows": [list(row) for row in data]}


def _style_figure(fig: go.Figure, **layout: object) -> go.Figure:
    fig.update_layout(
        template="simple_white",
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        title={"text": "Library loans by branch", "x": 0.02, "xanchor": "left"},
        margin={"l": 72, "r": 32, "t": 94, "b": 60},
        showlegend=False,
        **layout,
    )
    return fig


def load_data() -> list[Row]:
    return [
        ("Central", 164, 172),
        ("North", 112, 109),
        ("East", 138, 143),
        ("West", 95, 132),
        ("South", 150, 121),
    ]


def make_before(data: list[Row]) -> go.Figure:
    branches, april, may = zip(*data, strict=True)
    fig = go.Figure(
        [
            go.Scatter(
                x=branches, y=april, name="April", mode="lines+markers", line={"color": "#1d5d84"}
            ),
            go.Scatter(
                x=branches, y=may, name="May", mode="lines+markers", line={"color": "#a34b18"}
            ),
        ]
    )
    _style_figure(fig, yaxis_title="Loans", xaxis_tickangle=0)
    return fig.update_layout(showlegend=True, legend={"orientation": "h", "y": 1.05})


def make_after(data: list[Row]) -> go.Figure:
    branches, april, may = zip(*data, strict=True)
    fig = go.Figure(
        [
            go.Bar(x=branches, y=april, name="April", marker_color="#1d5d84"),
            go.Bar(x=branches, y=may, name="May", marker_color="#a34b18"),
        ]
    )
    _style_figure(
        fig, yaxis={"title": "Loans", "rangemode": "tozero"}, xaxis_tickangle=0, barmode="group"
    )
    return fig.update_layout(showlegend=True, legend={"orientation": "h", "y": 1.06})


EXAMPLE = {
    "source": "Illustrative data for five library branches.",
    "question": "How did loans change from April to May at each branch?",
    "book": {"quote": "of using bars, we can also place dots", "page": 37},
    "before": {
        "caption": "Lines connect distinct branches and suggest values between locations.",
        "summary": (
            "West recorded 95 loans in April and 132 in May, while South fell from 150 to 121."
        ),
    },
    "after": {
        "caption": "Side by side bars give each branch a separate pair on a common zero baseline.",
        "summary": (
            "West recorded 95 loans in April and 132 in May, while South fell from 150 to 121."
        ),
    },
}
