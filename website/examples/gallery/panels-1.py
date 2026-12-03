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


MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun"]


def load_data():
    return {"Harbor": [81, 83, 82, 85, 86, 88], "Hill": [94, 95, 96, 95, 97, 98]}


def make_before(data):
    fig = make_subplots(rows=2, cols=1, vertical_spacing=0.2)
    for row, (depot, scores) in enumerate(data.items(), 1):
        fig.add_scatter(x=MONTHS, y=scores, mode="lines+markers", name=depot, row=row, col=1)
        fig.update_yaxes(
            range=[min(scores) - 1, max(scores) + 1], title_text="On time (%)", row=row, col=1
        )
    fig.update_layout(height=1050, title_text="EXCLUDES CANCELLED RUNS", margin={"t": 65})
    return fig


def make_after(data):
    fig = go.Figure()
    for (depot, scores), hue in zip(data.items(), WARM_EDITORIAL_PALETTE):
        fig.add_scatter(x=MONTHS, y=scores, mode="lines+markers", name=depot, line_color=hue)
    fig.add_hline(
        y=95,
        line_dash="dot",
        line_color=MUTED,
        annotation_text="95% target",
        annotation_position="top right",
    )
    fig.update_layout(
        template="warm_editorial",
        title_text="Harbor improved but missed the June target",
        yaxis={"title": "On time (%)", "range": [78, 100]},
        height=390,
        margin={"t": 60, "b": 85, "l": 60, "r": 15},
        legend={"orientation": "h", "y": 1.02, "x": 0.60, "yanchor": "bottom"},
    )
    fig.add_annotation(
        text="January–June · Cancelled runs excluded",
        x=0,
        y=-0.20,
        xanchor="left",
        xref="paper",
        yref="paper",
        showarrow=False,
        font={"size": 12, "color": MUTED},
    )
    return fig


EXAMPLE = {
    "kind": "panels",
    "source": "Illustrative depot dispatch records for the first half of the year.",
    "before": {"summary": "Both depots improved between January and June."},
    "after": {"summary": "June on-time rates were 88 percent at Harbor and 98 percent at Hill."},
    "principles": {
        "kpi-comparison-context": {
            "question": "Which depot missed its June goal?",
            "book": {
                "quote": "Supplying the right context for key measures "
                "makes the difference between numbers that just "
                "sit there",
                "page": 43,
            },
            "before": {"caption": "The depot trends omit the service target."},
            "after": {"caption": "A dotted target at 95 percent puts each endpoint in context."},
        },
        "dashboard-single-screen": {
            "question": "Can both depots be checked together?",
            "book": {
                "quote": "The information must fit on a single screen, "
                "entirely available within the viewer's eye "
                "span",
                "page": 27,
            },
            "before": {"caption": "The tall stack puts the second trend far below the first."},
            "after": {"caption": "A compact chart fits both histories in one view."},
        },
        "display-text-hierarchy": {
            "question": "Which detail deserves the headline?",
            "book": {"quote": "the spatial separation between the title and subtitle", "page": 132},
            "before": {"caption": "The exclusion rule occupies the largest type."},
            "after": {
                "caption": "The headline gives the June result and a "
                "small note identifies exclusions."
            },
        },
        "compare": {
            "question": "How far apart were depot results?",
            "book": {"quote": "encourage the eye to compare", "page": 17, "line": 113},
            "before": {"caption": "Separate vertical ranges make the two rising lines look alike."},
            "after": {"caption": "One percentage scale shows the gap between depots."},
        },
        "overview-and-detail": {
            "question": "When did Harbor lose ground despite the overall improvement?",
            "book": {
                "quote": "from a broad overview to the fine structure",
                "page": 17,
                "line": 114,
            },
            "before": {"caption": "Separate panels leave the reader to summarize both histories."},
            "after": {
                "caption": "The headline gives the overall result and "
                "monthly points show the March dip."
            },
        },
    },
}
