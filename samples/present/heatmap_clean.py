"""A heatmap in the house style, as `xpd charts create` scaffolds it."""

# present: workflow=charts kind=heatmap
# present: defects=
# present: require=repeat-cycle,zero-and-missing

import pandas as pd
import plotly.express as px

VISITS = pd.DataFrame([[3, 5, 9], [4, 8, 12], [2, 3, 4]], index=["Mon", "Tue", "Wed"], columns=["9", "12", "15"])
SOURCE = "Source: door counter, 2026."


def figures():
    figure = px.imshow(
        VISITS,
        color_continuous_scale="Blues",
        labels={"x": "Hour of day", "y": "Weekday", "color": "Visits"},
        title="Visits peak on Tuesday afternoons",
        template="plotly_white+xgridoff",
    )
    figure.add_annotation(text=SOURCE, xref="paper", yref="paper", x=0, y=-0.2, showarrow=False)
    return {"visits": figure}
