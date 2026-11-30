import plotly.graph_objects as go

TITLE = "Bus departures by route"
COLUMNS = ["Route", "Scheduled", "Operated", "Operated (%)"]


def load_data():
    return [
        ("1", 240, 228, 95),
        ("3", 200, 186, 93),
        ("2", 180, 171, 95),
        ("4", 150, 144, 96),
        ("5", 120, 114, 95),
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


def table_note(fig, text, *, y=0, anchor="top", shift=-8):
    fig.add_annotation(
        text=text,
        x=0,
        y=y,
        xref="paper",
        yref="paper",
        xanchor="left",
        yanchor=anchor,
        yshift=shift,
        align="left",
        showarrow=False,
        font={"size": 12, "color": "#475569"},
    )


def departure_table(data, columns):
    return go.Figure(
        table_trace(columns, data, ["left", "right", "right", "right"], [1, 1.2, 1.2, 1.5])
    )


def make_before(data) -> go.Figure:
    fig = departure_table(data, COLUMNS)
    table_note(
        fig, "See the other service table for reasons and the last column for the operating rate."
    )
    return style_table(fig, TITLE, height=280, bottom=44)


def make_after(data) -> go.Figure:
    columns = [f"({number}) {label}" for number, label in enumerate(COLUMNS, 1)]
    fig = departure_table(data, columns)
    table_note(
        fig,
        "For the operating rate, cite Table 4A, column (4).<br>"
        "For omitted departures by cause, see Table 4B in the service report.",
    )
    return style_table(fig, f"Table 4A. {TITLE}", height=300, bottom=63)


EXAMPLE = {
    "source": "Illustrative bus departures from an example service report with paired Tables 4A "
    "and 4B.",
    "question": "How should a report cite Route 3's operating rate and point to its missed "
    "departures?",
    "book": {"quote": "indicate relationship between and within tables and series", "page": 58},
    "before": {
        "caption": "The display has no identifier, and the note identifies the related "
        "table and column only by position.",
        "summary": "Route 3 operated 186 of 200 scheduled departures, or 93 percent.",
    },
    "after": {
        "caption": "The title and headers give stable identifiers. The note names the "
        "companion table and specifies which column to cite.",
        "summary": "Table 4A, column (4), reports 93 percent for Route 3.",
    },
}
