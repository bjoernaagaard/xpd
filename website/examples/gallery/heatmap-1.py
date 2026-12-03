import plotly.graph_objects as go
import plotly.io as pio

INK = "#1C1917"
MUTED = "#57534E"
WARM_EDITORIAL_PALETTE = [
    "#0F766E",
    "#C2410C",
    "#1D4ED8",
    "#A16207",
    "#7E22CE",
    "#475569",
    "#0369A1",
    "#1C1917",
]
CANVAS = "#FFF7ED"
RULE = "#E7DDD2"

pio.templates["warm_editorial"] = go.layout.Template(
    layout=go.Layout(
        colorway=WARM_EDITORIAL_PALETTE,
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "size": 13, "color": INK},
        title={
            "x": 0,
            "xanchor": "left",
            "font": {"family": "Georgia, 'Times New Roman', serif", "size": 18, "color": INK},
        },
        paper_bgcolor=CANVAS,
        plot_bgcolor=CANVAS,
        xaxis={
            "showgrid": False,
            "showline": True,
            "linecolor": "#A8A29E",
            "tickcolor": "#A8A29E",
            "tickfont": {"color": MUTED},
            "automargin": True,
        },
        yaxis={
            "showgrid": True,
            "gridcolor": RULE,
            "gridwidth": 1,
            "showline": False,
            "tickcolor": "#A8A29E",
            "tickfont": {"color": MUTED},
            "zeroline": False,
            "automargin": True,
        },
    )
)


def load_data():
    return [
        (
            "Alder",
            [
                [0, 0, 1, 0, 0, 0, 2, 0, 0, 0],
                [0, 0, 0, 0, 0, 1, 0, 0, 0, 0],
                [0, 2, 0, 0, 0, 0, 0, 0, 0, 0],
            ],
        ),
        (
            "Birch",
            [
                [0, 4, 0, 0, 3, 0, 0, 5, 0, 0],
                [0, 0, 1, 0, 0, 0, 0, 0, 0, 0],
                [0, 0, 0, 2, 0, 0, 1, 0, 0, 0],
            ],
        ),
        (
            "Cedar",
            [
                [0, 0, 0, 2, 0, 0, 0, 0, 0, 0],
                [0, 2, 0, 0, 0, 0, 0, 3, 0, 0],
                [0, 0, 1, 0, 0, 0, 0, 0, 1, 0],
            ],
        ),
    ]


def make_before(data):
    labels, hours = [], []
    for index, check in enumerate(("Seal", "Latch", "Hinge")):
        for block, inspections in data:
            labels.append(f"{block} · {check}")
            hours.append(inspections[index])
    fig = go.Figure(
        go.Heatmap(
            x=list(range(1, 11)),
            y=labels,
            z=hours,
            colorscale="Rainbow",
            xgap=2,
            ygap=2,
            colorbar_title="Hours",
        )
    )
    fig.update_layout(
        template="simple_white",
        title_text="Window inspections by flat",
        xaxis_title="Flat number",
        xaxis_dtick=1,
        yaxis_autorange="reversed",
    )
    return fig


def make_after(data):
    from plotly.subplots import make_subplots

    fig = make_subplots(
        rows=1,
        cols=2,
        shared_yaxes=True,
        horizontal_spacing=0.1,
        column_widths=[0.6, 0.4],
        subplot_titles=("Flats needing repair", "Repair hours"),
    )
    labels, packed, totals = [], [], []
    for block, inspections in data:
        for check, values in zip(("Seal", "Latch", "Hinge"), inspections, strict=True):
            labels.append(f"{block} · {check}")
            count = sum(value > 0 for value in values)
            packed.append([1] * count + [0] * (len(values) - count))
            totals.append(sum(values))
    fig.add_trace(
        go.Heatmap(
            x=list(range(1, 11)),
            y=labels,
            z=packed,
            xgap=3,
            ygap=4,
            colorscale=[[0, RULE], [1, WARM_EDITORIAL_PALETTE[0]]],
            showscale=False,
        ),
        row=1,
        col=1,
    )
    fig.add_trace(
        go.Heatmap(
            x=["Total"],
            y=labels,
            z=[[v] for v in totals],
            text=[[str(v)] for v in totals],
            texttemplate="%{text}",
            ygap=4,
            colorscale=[[0, CANVAS], [1, WARM_EDITORIAL_PALETTE[0]]],
            zmin=0,
            showscale=False,
        ),
        row=1,
        col=2,
    )
    fig.update_yaxes(autorange="reversed")
    fig.update_xaxes(title_text="One teal tile per failed flat", tickvals=[1, 5, 10], row=1, col=1)
    fig.update_layout(
        template="warm_editorial",
        title_text="Birch seal repairs need twelve hours",
        height=460,
        margin=dict(t=88, b=58),
    )
    return fig


EXAMPLE = {
    "kind": "heatmap",
    "source": "Illustrative inspection records for ten flats in each block. Each failed check records the estimated repair hours.",
    "before": {
        "summary": "Birch has the most seal failures. Its three seal repairs require twelve hours."
    },
    "after": {
        "summary": "Birch has the most seal failures. Its three seal repairs require twelve hours."
    },
    "principles": {
        "color-use": {
            "question": "Which check needs the most repair time?",
            "book": {"quote": "Color often generates graphical puzzles", "page": 155, "line": 5939},
            "before": {"caption": "Rainbow hues make the order of repair times hard to see."},
            "after": {
                "caption": "Darker teal means more hours and the darkest cell is labeled 12."
            },
        },
        "icon-array-reading-task": {
            "question": "How many of ten Birch flats need a seal repair?",
            "book": {"quote": "There are 100 squares in each grid", "page": 183},
            "before": {
                "caption": "Failures appear in scattered flat-number columns and must be counted individually."
            },
            "after": {
                "caption": "Three filled tiles together at the start of the Birch seal row show three flats out of ten."
            },
        },
        "profiles-across-many-attributes": {
            "question": "Which checks account for each block's workload?",
            "book": {"quote": "Effective use with 13 items and 7 attributes.", "page": 165},
            "before": {
                "caption": "Rows alternate blocks within each check and split each block's profile."
            },
            "after": {"caption": "Each block has three adjacent rows in the same check order."},
        },
        "quantitative-palette-design": {
            "question": "How does repair time increase across checks?",
            "book": {"quote": "represented by only a narrow range of colors.", "page": 107},
            "before": {
                "caption": "Equal changes in hours cross hues with different apparent brightness."
            },
            "after": {
                "caption": "A single light-to-dark ramp and printed hours preserve the order of workloads."
            },
        },
        "separable-mark-channels": {
            "question": "Does the most common problem also take the most time?",
            "book": {
                "quote": "You must consider a continuum of potential interactions",
                "page": 106,
            },
            "before": {
                "caption": "Counting colored cells and interpreting their hues requires reading two quantities from the same marks."
            },
            "after": {
                "caption": "The left grid counts failed flats and the right column gives the total repair hours."
            },
        },
    },
}
