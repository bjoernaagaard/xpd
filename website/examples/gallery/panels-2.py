import plotly.graph_objects as go
import plotly.io as pio
from plotly.subplots import make_subplots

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


MONTHS = ["Jan", "Feb", "Mar", "Apr"]


def load_data():
    return {"North": [4, 6, 8, 14], "South": [2, 3, 5, 6]}


def make_before(data):
    fig = make_subplots(rows=1, cols=2)
    for panel, start in enumerate([0, 2], 1):
        for index, (depot, values) in enumerate(data.items()):
            fig.add_bar(
                x=MONTHS[start : start + 2],
                y=values[start : start + 2],
                name=depot,
                marker_color=["#C2410C", "#1D4ED8"][(index + panel) % 2],
                showlegend=panel == 1,
                row=1,
                col=panel,
            )
    fig.update_layout(
        title_text="ALERT · Delay changes",
        yaxis_title="Change (%)",
        yaxis_range=[0, 16],
        yaxis2_range=[0, 16],
    )
    return fig


def make_after(data):
    fig = make_subplots(
        rows=1, cols=2, subplot_titles=("A. North depot", "B. South depot"), shared_yaxes=True
    )
    for panel, (depot, values) in enumerate(data.items(), 1):
        fig.add_scatter(
            x=MONTHS,
            y=values,
            mode="lines+markers",
            name=depot,
            line_color=MUTED,
            marker={
                "size": 9,
                "color": [WARM_EDITORIAL_PALETTE[1] if v > 10 else MUTED for v in values],
            },
            row=1,
            col=panel,
        )
        fig.add_hline(y=10, line_dash="dot", line_color=MUTED, row=1, col=panel)
    fig.update_yaxes(range=[0, 16])
    fig.update_yaxes(title_text="Change (%)", row=1, col=1)
    fig.update_layout(
        template="warm_editorial",
        showlegend=False,
        title_text="Only North passed the 10% alert threshold",
        margin={"l": 60, "r": 20, "t": 85, "b": 75},
    )
    fig.add_annotation(
        x=0,
        y=-0.20,
        xref="paper",
        yref="paper",
        xanchor="left",
        showarrow=False,
        text="Change in mean delay from the same month last year",
    )
    return fig


EXAMPLE = {
    "kind": "panels",
    "source": "Illustrative depot records of mean delivery delays relative to the same month last year.",
    "before": {"summary": "Mean delays increased at both depots."},
    "after": {
        "summary": "North reached a 14 percent increase in April and South reached 6 percent."
    },
    "principles": {
        "alerts-reserved-for-exceptions": {
            "question": "Which month warrants an alert?",
            "book": {
                "quote": "If everything's fine, you don't need to draw attention to the data.",
                "page": 132,
            },
            "before": {"caption": "The headline flags the entire series as an alert."},
            "after": {
                "caption": "Only the North April point crosses "
                "the dotted threshold and receives "
                "an accent."
            },
        },
        "disclose-relative-reference": {
            "question": "What is the reference for each change?",
            "book": {
                "quote": "Positive or negative amounts relative to the reference values",
                "page": 103,
            },
            "before": {"caption": "The percentage axis gives no baseline period."},
            "after": {"caption": "A shared note names the same month last year as the reference."},
        },
        "inconsistent-compound-colors": {
            "question": "Can the depot be recognized across panels?",
            "book": {
                "quote": "Every panel in a multi-panel figure must "
                "use a consistent visual language and "
                "identical color mapping for shared "
                "categories",
                "page": 262,
            },
            "before": {"caption": "The second pair of months reverses the legend colors."},
            "after": {
                "caption": "Each depot has a named panel and color consistently marks alert status."
            },
        },
        "facet-for-comparison": {
            "question": "How did each depot change over four months?",
            "book": {
                "quote": "Coplot intervals must be chosen to compromise "
                "between two competing criteria",
                "page": 200,
            },
            "before": {"caption": "The time split breaks both depot histories in half."},
            "after": {
                "caption": "A separate facet keeps each depot history together on matched scales."
            },
        },
        "panel-identification": {
            "question": "Which panel contains the South results?",
            "book": {
                "quote": "create individualized titles to differentiate them from one another",
                "page": 78,
            },
            "before": {"caption": "Two untitled panels mix both depots."},
            "after": {"caption": "Lettered headings identify North and South."},
        },
    },
}
