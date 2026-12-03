"""A bar chart drawn with plotly defaults."""

# present: workflow=charts kind=bar
# present: defects=column-name-label,default-template,missing-source,missing-title
# present: require=bar-erase,order

import pandas as pd
import plotly.express as px  # xpd: default-template

REVENUE = pd.DataFrame({"region": ["West", "North", "East", "South"], "revenue_eur": [3.1, 6.4, 4.2, 2.0]})


def figures():
    return {"revenue": px.bar(REVENUE, x="region", y="revenue_eur")}  # xpd: axis-title-column-name
