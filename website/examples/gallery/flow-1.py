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
        ["Phone", "Booked", 70],
        ["Phone", "Waitlist", 10],
        ["Online", "Booked", 50],
        ["Online", "Waitlist", 30],
    ]


def value_table(data):
    return {"columns": ["Request channel", "Outcome", "Requests"], "rows": data}


def make_before(data):
    labels = [f"{channel} intake" for channel, _, _ in data] + [outcome for _, outcome, _ in data]
    fig = go.Figure(
        go.Sankey(
            arrangement="fixed",
            node=dict(
                label=labels,
                x=[0.02] * 4 + [0.98] * 4,
                y=[0.25, 0.51, 0.72, 0.94] * 2,
                color=MUTED,
                thickness=16,
            ),
            link=dict(
                source=list(range(4)), target=list(range(4, 8)), value=[n for _, _, n in data]
            ),
        )
    )
    fig.update_layout(
        template="warm_editorial", title_text="Appointment request disposition metrics"
    )
    return fig


def make_after(data):
    labels = ["Phone", "Online", "Booked", "Waitlist"]
    fig = go.Figure(
        go.Sankey(
            arrangement="fixed",
            node=dict(
                label=labels,
                x=[0.02, 0.02, 0.98, 0.98],
                y=[0.24, 0.76, 0.38, 0.9],
                color=WARM_EDITORIAL_PALETTE[0],
                pad=22,
                thickness=16,
            ),
            link=dict(
                source=[labels.index(channel) for channel, _, _ in data],
                target=[labels.index(outcome) for _, outcome, _ in data],
                value=[n for _, _, n in data],
                color="rgba(15,118,110,0.35)",
            ),
        )
    )
    online = sum(n for channel, outcome, n in data if channel == "Online" and outcome == "Waitlist")
    total = sum(n for _, outcome, n in data if outcome == "Waitlist")
    fig.update_layout(
        template="warm_editorial",
        title_text=f"Online requests account for {online / total:.0%} of the waitlist",
        margin=dict(l=32, r=32, t=70, b=95),
    )
    fig.add_annotation(
        text=f"Band width counts requests. Online requests fill {online} of {total} waitlist places.<br>Source: Illustrative clinic booking log, May 2025.",
        xref="paper",
        yref="paper",
        x=0,
        y=-0.08,
        xanchor="left",
        yanchor="top",
        align="left",
        showarrow=False,
    )
    return fig


EXAMPLE = {
    "kind": "flow",
    "source": "Illustrative clinic booking log for May 2025.",
    "before": {"summary": "Four disconnected bands count requests by channel and booking outcome."},
    "after": {
        "summary": "Bands connect request channels to outcomes and show where the waitlist "
        "comes from."
    },
    "principles": {
        "flow-and-path-encoding": {
            "question": "Which request channel supplies the most waitlisted patients?",
            "book": {"quote": "The horizontals indicate the paired comparisons", "page": 101},
            "before": {
                "caption": "Four disconnected bands split each route into a separate category."
            },
            "after": {
                "caption": "Band widths show the number moving from each channel to each outcome."
            },
        },
        "concise-display-language": {
            "question": "What does the clinic count?",
            "book": {
                "quote": "Use straightforward language: choose simple language over",
                "page": 137,
            },
            "before": {
                "caption": "The heading calls booking "
                "outcomes disposition metrics "
                "and each channel label "
                "repeats intake."
            },
            "after": {"caption": "The labels use the words phone, online, booked and waitlist."},
        },
        "headline-states-takeaway": {
            "question": "What should the booking team notice first?",
            "book": {"quote": "use this space for an action title.", "page": 139},
            "before": {"caption": "The heading gives the report topic alone."},
            "after": {"caption": "The headline gives the online share of waitlisted requests."},
        },
        "right-numbers": {
            "question": "What fraction of waitlisted requests came online?",
            "book": {"quote": "Finding the right numbers", "page": 83, "line": 3233},
            "before": {
                "caption": "Readers must combine both waitlist bands and calculate the share."
            },
            "after": {
                "caption": "The headline gives 75 percent and the caption supplies the counts."
            },
        },
        "three-part-captions": {
            "question": "How should the bands be read and where did the counts come from?",
            "book": {
                "quote": "A comprehensive caption describes "
                "everything that is graphed, draws "
                "attention to the important features, "
                "and states conclusions clearly",
                "page": 55,
            },
            "before": {
                "caption": "The bands have no caption explaining the comparison or its source."
            },
            "after": {
                "caption": "The caption explains band width, "
                "identifies the largest waitlist "
                "contribution and names the booking "
                "log."
            },
        },
    },
}
