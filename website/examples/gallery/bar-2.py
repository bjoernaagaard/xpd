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
        ("North", 28, 24, 35),
        ("Harbor", 55, 47, 60),
        ("East", 96, 93, 100),
        ("West", 38, 40, 45),
    ]


def make_before(data):
    import pandas as pd
    import plotly.express as px

    branches, issued, prior, targets = zip(*data, strict=True)
    fig = go.Figure(
        go.Bar(
            x=branches,
            y=issued,
            name="This month",
            marker_pattern_shape="/",
            marker_color="#999999",
        )
    )
    frame = pd.DataFrame({"Branch": branches, "Previous": prior, "Target": targets})
    series = px.line(
        frame.melt(id_vars="Branch", var_name="Series", value_name="Loans"),
        x="Branch",
        y="Loans",
        color="Series",
        line_dash="Series",
    )
    fig.add_traces(series.data)
    for index, background in enumerate(["#f5f5f5", "#555555", "#f5f5f5", "#555555"]):
        fig.add_vrect(
            x0=index - 0.48, x1=index + 0.48, fillcolor=background, line_width=0, layer="below"
        )
    fig.update_layout(
        template="simple_white",
        title_text="Branch lending",
        yaxis=dict(type="log", title="Loans"),
        annotations=[
            {"x": "East", "y": 1.98, "text": "96", "showarrow": False},
            {"x": "East", "y": 2, "text": "100", "showarrow": False},
        ],
    )
    return fig


def make_after(data):
    from plotly.subplots import make_subplots

    fig = make_subplots(
        rows=1, cols=3, shared_yaxes=True, subplot_titles=("Previous month", "This month", "Target")
    )
    branches = [row[0] for row in data]
    for col, field in enumerate([2, 1, 3], start=1):
        counts = [row[field] for row in data]
        fig.add_trace(
            go.Bar(
                x=counts,
                y=branches,
                orientation="h",
                marker_color=WARM_EDITORIAL_PALETTE[0],
                text=counts,
                textposition="outside",
                cliponaxis=False,
            ),
            row=1,
            col=col,
        )
    fig.update_xaxes(title_text="Loans", range=[0, 120], tickvals=[0, 50, 100])
    fig.update_yaxes(autorange="reversed")
    fig.update_layout(
        template="warm_editorial",
        title_text="East came within four loans of its target",
        showlegend=False,
        margin=dict(t=88),
    )
    return fig


EXAMPLE = {
    "kind": "bar",
    "source": "Illustrative monthly loan counts for four library branches, with prior counts and branch targets.",
    "before": {"summary": "East issued 96 loans against a target of 100."},
    "after": {"summary": "East issued 96 loans against a target of 100."},
    "principles": {
        "categorical-amount-form": {
            "question": "Which branches reached their target?",
            "book": {"quote": "of using bars, we can also place dots", "page": 37},
            "before": {
                "caption": "Lines connect unrelated branches and suggest intermediate lending targets."
            },
            "after": {
                "caption": "Separate bars compare discrete branches in three aligned columns."
            },
        },
        "comparable-color-surrounds": {
            "question": "Do equal gray fills look alike across branches?",
            "book": {
                "quote": "prevent context from causing a misperception of the message",
                "page": 74,
            },
            "before": {
                "caption": "Alternating light and dark backgrounds change the apparent brightness of the gray bars."
            },
            "after": {"caption": "All three panels use the same pale background."},
        },
        "labels-on-graphic": {
            "question": "Which values are previous counts and which are targets?",
            "book": {"quote": "labels are placed on the graphic itself", "page": 183, "line": 7978},
            "before": {
                "caption": "The two lines require a legend and two nearly coincident East labels compete for space."
            },
            "after": {
                "caption": "Headings name the measures and each amount sits at its own bar end."
            },
        },
        "vibration": {
            "question": "Can the reader follow bar lengths without interference?",
            "book": {
                "quote": "statistical graphics are also often drawn up so as to shimmer",
                "page": 110,
                "line": 4092,
            },
            "before": {
                "caption": "Repeated diagonal hatching produces a vibrating texture in the bars."
            },
            "after": {"caption": "Solid fills leave the ends of the bars clear."},
        },
        "log-scale-bars": {
            "question": "How much larger is lending at East than at North?",
            "book": {
                "quote": "Bars on a logarithmic scale violate the principle of proportional ink because bar length depends on an arbitrary lower cutoff",
                "page": 212,
            },
            "before": {
                "caption": "Logarithmic bar lengths compress the difference between 96 and 28 loans."
            },
            "after": {"caption": "Every panel uses the same linear scale beginning at zero."},
        },
    },
}
