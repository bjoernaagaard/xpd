"""A box plot drawn with plotly defaults."""

# present: workflow=charts kind=box
# present: defects=column-name-label,default-template,missing-source,missing-title
# present: require=quartile-plot,sparse-violin

import pandas as pd
import plotly.express as px  # xpd: default-template

WAITS = pd.DataFrame(
    {"clinic": ["North"] * 5 + ["South"] * 5, "wait_minutes": [3, 5, 8, 12, 21, 6, 9, 14, 15, 34]}
)


def figures():
    return {"waits": px.box(WAITS, x="clinic", y="wait_minutes")}  # xpd: axis-title-column-name
