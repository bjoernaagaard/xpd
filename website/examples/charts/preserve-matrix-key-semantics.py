import plotly.graph_objects as go


FONT = {"family": "Inter, system-ui, -apple-system, sans-serif", "color": "#1f2937"}


def load_data():
    return [
        ("North", "East", 18),
        ("North", "West", 9),
        ("East", "North", 46),
        ("East", "West", 13),
        ("West", "North", 21),
        ("West", "East", 7),
    ]


def value_table(data):
    return {
        "columns": ["Pickup", "Drop-off", "Trips"],
        "rows": [list(row) for row in data],
    }


def _trip_matrix(data, *, mirror_values):
    districts = list(dict.fromkeys(pickup for pickup, _, _ in data))
    trips = {(pickup, dropoff): count for pickup, dropoff, count in data}
    cells = [
        [
            trips.get(tuple(sorted((pickup, dropoff))) if mirror_values else (pickup, dropoff))
            for dropoff in districts
        ]
        for pickup in districts
    ]
    fig = go.Figure(
        go.Heatmap(
            x=districts,
            y=districts,
            z=cells,
            zmin=0,
            zmax=max(count for _, _, count in data),
            colorscale=[[0, "#eef5fa"], [1, "#8ab4cf"]],
            showscale=False,
            texttemplate="%{z}",
            hovertemplate="%{y} to %{x}: %{z} trips<extra></extra>",
            xgap=3,
            ygap=3,
        )
    )
    fig.update_layout(
        template="simple_white",
        font=FONT,
        title="Bike-share trips between districts",
        xaxis={"title": "Drop-off district", "side": "top"},
        yaxis={"title": "Pickup district", "autorange": "reversed"},
        margin={"l": 96, "r": 24, "t": 100, "b": 32},
    )
    return fig


def make_before(data) -> go.Figure:
    return _trip_matrix(data, mirror_values=True)


def make_after(data) -> go.Figure:
    return _trip_matrix(data, mirror_values=False)


EXAMPLE = {
    "source": "Illustrative bike-share trips between three districts on a weekday.",
    "question": "How many trips went from North to East and how many went the other way?",
    "book": {"quote": "arranged in a two-dimensional matrix alignment where one key", "page": 157},
    "before": {
        "caption": "Each district pair uses one count in both directions, so the matrix hides the difference between outbound and return trips.",
        "summary": "The matrix shows 46 trips in each direction between North and East.",
    },
    "after": {
        "caption": "Rows identify pickup districts and columns identify drop-off districts. Every cell uses the count for that direction.",
        "summary": "North to East had 18 trips and East to North had 46.",
    },
}
