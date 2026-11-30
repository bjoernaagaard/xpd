import plotly.graph_objects as go

TITLE = "Support requests by contact channel"
COLUMNS = ["Contact channel", "Requests"]


def load_data():
    return [("Email", 120), ("Phone", 92), ("Web chat", 78), ("Walk-in", 34), ("Other", 16)]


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
    rows = [
        (f"{count} other requests" if channel == "Other" else channel, count)
        for channel, count in data
    ]
    return style_table(
        go.Figure(
            table_trace(
                ["Requests received via", "Requests"],
                rows,
                ["left", "right"],
                [2, 1],
            )
        ),
        TITLE,
    )


def make_after(data) -> go.Figure:
    rows = [(channel if channel != "Other" else "Other channels", count) for channel, count in data]
    return style_table(
        go.Figure(
            table_trace(["Requests received via", "Requests"], rows, ["left", "right"], [2, 1])
        ),
        TITLE,
    )


EXAMPLE = {
    "source": "Illustrative support intake counts across five contact channel categories.",
    "question": "What does the residual count of 16 requests cover?",
    "book": {"quote": "Insertion of a colon at the joining point", "page": 122},
    "before": {
        "caption": "The shared lead-in reads naturally with Email and Phone but breaks "
        "when joined to 16 other requests.",
        "summary": "Email accounts for 120 requests, and other channels account for 16.",
    },
    "after": {
        "caption": "Other channels completes the same lead-in as every named channel.",
        "summary": "Email accounts for 120 requests, and other channels account for 16.",
    },
}
