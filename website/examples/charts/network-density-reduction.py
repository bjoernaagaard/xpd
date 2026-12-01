from math import cos, pi, sin

import plotly.graph_objects as go

PEOPLE = (
    "Ana",
    "Ben",
    "Chloe",
    "Dev",
    "Elif",
    "Finn",
    "Grace",
    "Hugo",
    "Ines",
    "Jon",
    "Kira",
    "Leo",
)
THRESHOLD = 20


def load_data():
    rows = []
    for left in range(len(PEOPLE)):
        for right in range(left + 1, len(PEOPLE)):
            messages = (left * 7 + right * 13 + left * right) % 11 + 1
            if (left // 4 == right // 4) and (left + right) % 3 != 0:
                messages += 24
            rows.append((PEOPLE[left], PEOPLE[right], messages))
    return rows


def value_table(data):
    ordered = sorted(data, key=lambda row: row[2], reverse=True)
    return {
        "columns": ["Person A", "Person B", "Messages this week"],
        "rows": [list(row) for row in ordered],
    }


def _message_network(data, minimum, title) -> go.Figure:
    angles = [pi / 2 - 2 * pi * index / len(PEOPLE) for index in range(len(PEOPLE))]
    positions = dict(zip(PEOPLE, [(cos(angle), sin(angle)) for angle in angles], strict=True))
    fig = go.Figure()
    for left, right, messages in data:
        if messages < minimum:
            continue
        x, y = zip(positions[left], positions[right], strict=True)
        fig.add_scatter(
            x=x,
            y=y,
            mode="lines",
            line={"color": "#7898ad", "width": 1 + messages / 12},
            hoverinfo="skip",
        )
    x, y = zip(*(positions[name] for name in PEOPLE), strict=True)
    fig.add_scatter(
        x=x,
        y=y,
        mode="markers",
        marker={"color": "#226391", "size": 12},
        text=PEOPLE,
        hovertemplate="%{text}<extra></extra>",
    )
    for name, (name_x, name_y) in positions.items():
        fig.add_annotation(x=1.16 * name_x, y=1.16 * name_y, text=name, showarrow=False)
    fig.update_layout(
        template="simple_white",
        font={"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"},
        title={"text": title, "x": 0.02, "xanchor": "left"},
        xaxis={"visible": False, "range": [-1.5, 1.5], "constrain": "domain"},
        yaxis={"visible": False, "range": [-1.4, 1.4], "scaleanchor": "x"},
        showlegend=False,
        height=520,
        margin={"l": 32, "r": 32, "t": 84, "b": 32},
    )
    return fig


def make_before(data) -> go.Figure:
    return _message_network(data, 0, "Messages between colleagues this week")


def make_after(data) -> go.Figure:
    return _message_network(
        data, THRESHOLD, "Pairs of colleagues who exchanged 20 or more messages this week"
    )


EXAMPLE = {
    "source": "Illustrative weekly message counts between twelve colleagues.",
    "question": "Which groups of colleagues talk to each other most?",
    "book": {
        "quote": "Nodelink visualizations aren't particularly helpful when everything is linked to everything else.",
        "page": 44,
    },
    "before": {
        "caption": "All 66 pairs are linked, so the lines cover the circle and no group "
        "stands out.",
        "summary": "Every pair exchanged at least one message.",
    },
    "after": {
        "caption": "Only pairs with 20 or more messages are drawn, which leaves three groups "
        "of four colleagues.",
        "summary": "The frequent pairs fall inside three groups, starting with Ana, Ben, Chloe "
        "and Dev.",
    },
}
