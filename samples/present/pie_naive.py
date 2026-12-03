"""A pie chart drawn with plotly defaults."""

# present: workflow=charts kind=pie
# present: defects=missing-source,missing-title,pie-chart
# present: require=order

import pandas as pd
import plotly.express as px

REVENUE = pd.DataFrame({"region": ["West", "North", "East", "South"], "revenue_eur": [3.1, 6.4, 4.2, 2.0]})


def figures():
    return {"share": px.pie(REVENUE, names="region", values="revenue_eur")}  # xpd: pie-chart
