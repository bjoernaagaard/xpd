import plotly.graph_objects as go
from plotly.subplots import make_subplots

MEASURES = ("Orders", "Returns", "Late deliveries", "Support tickets")
MONTHS = ("Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec")


def load_data():
    return [
        ("Orders", [410, 432, 455, 470, 492, 515, 508, 530, 561, 590, 640, 702]),
        ("Returns", [31, 30, 34, 33, 36, 35, 39, 41, 40, 44, 52, 63]),
        ("Late deliveries", [12, 14, 11, 13, 12, 15, 18, 17, 16, 21, 29, 38]),
        ("Support tickets", [58, 61, 57, 60, 66, 64, 70, 73, 71, 80, 97, 121]),
    ]


def value_table(data):
    return {
        "columns": ["Month", *MEASURES],
        "rows": [
            [month, *(values[index] for _, values in data)] for index, month in enumerate(MONTHS)
        ],
    }


def _operations_dashboard(data, *, rows, cols, height) -> go.Figure:
    fig = make_subplots(
        rows=rows,
        cols=cols,
        subplot_titles=[f"<b>{name}</b>" for name, _ in data],
        horizontal_spacing=0.1,
        vertical_spacing=0.16 if rows == 2 else 0.05,
    )
    for index, (_, values) in enumerate(data):
        fig.add_trace(
            go.Scatter(x=MONTHS, y=values, mode="lines+markers", line={"color": "#246487"}),
            row=index // cols + 1,
            col=index % cols + 1,
        )
    fig.update_xaxes(tickangle=0, dtick=2)
    fig.update_yaxes(rangemode="tozero")
    fig.update_layout(
        template="simple_white",
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        title={"text": "Monthly store operations, counts per month", "x": 0.02},
        showlegend=False,
        height=height,
        margin={"l": 56, "r": 24, "t": 96, "b": 40},
    )
    return fig


def make_before(data) -> go.Figure:
    return _operations_dashboard(data, rows=4, cols=1, height=1900)


def make_after(data) -> go.Figure:
    return _operations_dashboard(data, rows=2, cols=2, height=540)


EXAMPLE = {
    "source": "Illustrative monthly operations counts for one online store.",
    "question": "Did returns, late deliveries and support tickets rise with orders at the end of the year?",
    "book": {
        "quote": "The information must fit on a single screen, entirely available within the viewer's eye span",
        "page": 27,
    },
    "before": {
        "caption": "Four stacked panels run 1,900 pixels tall, so the reader scrolls and "
        "compares the measures from memory.",
        "summary": "Orders rose from 410 in January to 702 in December.",
    },
    "after": {
        "caption": "A two by two grid shows the four measures together on one screen.",
        "summary": "Orders rose from 410 in January to 702 in December, and support tickets "
        "rose from 58 to 121.",
    },
}
