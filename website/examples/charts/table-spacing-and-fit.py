import plotly.graph_objects as go

TITLE = "Daily orders by fulfillment method"
COLUMNS = ["Fulfillment method", "Orders received", "Orders dispatched", "Net change"]


def load_data():
    return [
        ("Standard home delivery", 182, 176, 6),
        ("Next business day delivery", 97, 99, -2),
        ("Scheduled collection point", 153, 141, 12),
        ("Same day bicycle delivery", 45, 49, -4),
        ("Local warehouse pickup", 63, 63, 0),
    ]


def value_table(data):
    return {"columns": COLUMNS, "rows": [list(row) for row in data]}


def table_trace(columns, rows, align, widths, *, row_height=28, header_height=34, fill="#ffffff"):
    return go.Table(
        columnwidth=widths,
        header={
            "values": [f"<b>{column}</b>" for column in columns],
            "align": align,
            "height": header_height,
            "fill": {"color": "#eef2f6"},
            "line": {"width": 0},
            "font": {"color": "#1f2937", "size": 13},
        },
        cells={
            "values": list(zip(*rows, strict=True)),
            "align": align,
            "height": row_height,
            "fill": {"color": fill},
            "line": {"width": 0},
            "font": {"color": "#1f2937", "size": 13},
        },
    )


def style_table(fig, title, *, height=280, top=60, bottom=16):
    fig.update_layout(
        template="simple_white",
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        title={"text": title, "x": 0.04, "xanchor": "left"},
        height=height,
        margin={"l": 24, "r": 24, "t": top, "b": bottom},
    )
    return fig


def order_rows(data):
    return [
        (method, received, dispatched, f"{change:+d}" if change else "0")
        for method, received, dispatched, change in data
    ]


def make_before(data) -> go.Figure:
    rows = order_rows(data)
    trace = table_trace(
        COLUMNS,
        rows,
        ["left", "right", "right", "right"],
        [1, 1, 1, 3],
        row_height=20,
        header_height=24,
    )
    return style_table(go.Figure(trace), TITLE)


def make_after(data) -> go.Figure:
    rows = order_rows(data)
    trace = table_trace(
        COLUMNS, rows, ["left", "right", "right", "right"], [2.4, 1.35, 1.55, 1.15], row_height=32
    )
    return style_table(go.Figure(trace), TITLE)


EXAMPLE = {
    "source": "Illustrative daily orders and dispatches for five fulfillment methods.",
    "question": "Which fulfillment methods received more orders than they dispatched?",
    "book": {"quote": "white space between the columns of data is too narrow", "page": 147},
    "before": {
        "caption": "Narrow label and count columns force long text to wrap into rows too "
        "short to fit it.",
        "summary": "Standard home delivery added six orders and scheduled collection point "
        "added 12.",
    },
    "after": {
        "caption": "The label and dispatch columns get more room, and taller rows separate "
        "their entries.",
        "summary": "Standard home delivery added six orders and scheduled collection point "
        "added 12.",
    },
}
