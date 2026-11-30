import plotly.graph_objects as go

TITLE = "Air sample concentrations"
COLUMNS = ["Site", "Nitrogen dioxide (µg/m³)", "Samples"]


def load_data():
    return [
        ("Station", 32, 16),
        ("Harbor Road", 31, 20),
        ("Market", 26, 20),
        ("Elm Street", 24, 18),
        ("Library", 17, 20),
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


def make_before(data) -> go.Figure:
    rows = [
        (
            site,
            f"{value}<sup>2</sup>"
            if site == "Station"
            else f"{value}<sup>1</sup>"
            if site == "Elm Street"
            else value,
            n,
        )
        for site, value, n in data
    ]
    fig = go.Figure(table_trace(COLUMNS, rows, ["left", "right", "right"], [1, 2, 1]))
    table_note(
        fig, "1 Two daytime samples were unavailable.<br>2 Four overnight samples were unavailable."
    )
    return style_table(fig, TITLE, height=300, bottom=63)


def make_after(data) -> go.Figure:
    markers = {"Station": " [a]", "Elm Street": " [b]"}
    rows = [(site, f"{value}{markers.get(site, '')}", n) for site, value, n in data]
    fig = go.Figure(table_trace(COLUMNS, rows, ["left", "right", "right"], [1, 2, 1]))
    table_note(
        fig,
        "[a] Station missed four overnight samples.<br>[b] Elm Street missed two daytime samples.",
    )
    return style_table(fig, TITLE, height=300, bottom=63)


EXAMPLE = {
    "source": "Illustrative nitrogen dioxide readings from five monitoring sites.",
    "question": "Which concentration is based on a series with missing overnight samples?",
    "book": {
        "quote": "label them with different symbols or letters rather than numbers",
        "page": 87,
    },
    "before": {
        "caption": "Numeric superscripts resemble powers. The first marker in the table "
        "sends readers to the second note.",
        "summary": "Elm Street measured 24 micrograms per cubic meter and Station measured 32.",
    },
    "after": {
        "caption": "Bracketed letters follow the order of the marked cells, and each note "
        "names its site.",
        "summary": "Station measured 32 micrograms per cubic meter from 16 samples after "
        "four overnight samples were missed.",
    },
}
