import plotly.graph_objects as go

TITLE = "Repair turnaround by branch"
COLUMNS = ["Branch", "Drop-offs", "Repairs within 48 hours", "Within 48 hours (%)"]


def load_data():
    return [
        ("West", 80, 56, 70),
        ("North", 120, 108, 90),
        ("Central", 160, 144, 90),
        ("East", 90, 74, 82),
        ("South", 100, 78, 78),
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


def make_before(data) -> go.Figure:
    rows = [(rate, total, branch, quick) for branch, total, quick, rate in data]
    columns = [COLUMNS[i] for i in (3, 1, 0, 2)]
    return style_table(
        go.Figure(table_trace(columns, rows, ["right", "right", "left", "right"], [2, 1, 1, 2])),
        TITLE,
    )


def make_after(data) -> go.Figure:
    rows = sorted(data, key=lambda row: (-row[3], -row[1]))
    return style_table(
        go.Figure(table_trace(COLUMNS, rows, ["left", "right", "right", "right"], [1, 1, 2, 2])),
        TITLE,
    )


EXAMPLE = {
    "source": "Illustrative repair records from five branches.",
    "question": "What share of West branch repairs finished within 48 hours?",
    "book": {
        "quote": "store the key attribute in the first column, for understandability",
        "page": 35,
    },
    "before": {
        "caption": "Branch names sit between the counts. The rate appears before both "
        "counts that explain it.",
        "summary": "West completed 56 of 80 repairs within 48 hours, or 70 percent.",
    },
    "after": {
        "caption": "Branches appear first in completion-rate order. The counts sit "
        "together immediately before the rate.",
        "summary": "West completed 56 of 80 repairs within 48 hours, or 70 percent.",
    },
}
