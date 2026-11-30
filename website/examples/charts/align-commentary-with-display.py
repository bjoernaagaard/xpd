import plotly.graph_objects as go


def load_data():
    return [
        ("Central", 82),
        ("West", 79),
        ("East", 77),
        ("South", 73),
        ("North", 69),
    ]


def value_table(data):
    return {
        "columns": ["Branch", "Renewals (%)"],
        "rows": [list(row) for row in data],
    }


def _renewal_chart(data, commentary: str) -> go.Figure:
    branches, rates = zip(*data, strict=True)
    fig = go.Figure(go.Bar(x=branches, y=rates, marker_color="#246487"))
    fig.update_layout(
        template="simple_white",
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        title={
            "text": "Membership renewals by branch",
            "x": 0.08,
            "subtitle": {"text": commentary},
        },
        yaxis={"title": "Renewal rate", "range": [0, 100], "ticksuffix": "%"},
        margin={"l": 68, "r": 28, "t": 85, "b": 48},
    )
    return fig


def make_before(data) -> go.Figure:
    return _renewal_chart(data, "North trails Central by 13%, and East trails West by 2%.")


def make_after(data) -> go.Figure:
    return _renewal_chart(
        data,
        "Central leads North by 13 percentage points. West leads East by 2 points.",
    )


EXAMPLE = {
    "source": "Illustrative membership renewal rates for five library branches.",
    "question": "How far apart are the renewal rates at Central and North, and at East and West?",
    "book": {"quote": "the same order they appear in the table.", "page": 102},
    "before": {
        "caption": (
            "The subtitle reverses the displayed pair order and describes percentage point gaps as "
            "percentages."
        ),
        "summary": (
            "Central renewed 82 percent and North renewed 69 percent, while East renewed 77 "
            "percent and West renewed 79 percent."
        ),
    },
    "after": {
        "caption": (
            "The subtitle names the earlier branch first in each pair and gives both gaps in "
            "percentage points."
        ),
        "summary": (
            "Central renewed 82 percent and North renewed 69 percent, while East renewed 77 "
            "percent and West renewed 79 percent."
        ),
    },
}
