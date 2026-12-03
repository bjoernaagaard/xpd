"""A histogram in the house style, as `xpd charts create` scaffolds it."""

# present: workflow=charts kind=histogram
# present: defects=
# present: require=bar-erase,quantile-dotplot

import pandas as pd
import plotly.express as px

WAITS = pd.DataFrame({"wait_minutes": [3, 5, 5, 8, 9, 12, 14, 15, 21, 34]})
SOURCE = "Source: clinic booking log, 2026."


def figures():
    figure = px.histogram(
        WAITS,
        x="wait_minutes",
        labels={"wait_minutes": "Wait in minutes"},
        title="Most patients wait under a quarter of an hour",
        template="plotly_white+xgridoff",
    )
    figure.update_yaxes(title_text="Patients", rangemode="tozero")
    figure.add_annotation(text=SOURCE, xref="paper", yref="paper", x=0, y=-0.2, showarrow=False)
    return {"waits": figure}
