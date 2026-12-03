"""A line chart drawn with plotly defaults."""

# present: workflow=charts kind=line
# present: defects=column-name-label,default-template,legend-instead-of-labels,missing-source,missing-title
# present: require=repeat-cycle,reference-curves

import pandas as pd
import plotly.express as px  # xpd: default-template

SALES = pd.DataFrame(
    {
        "month": [1, 2, 3, 1, 2, 3],
        "store": ["Oslo", "Oslo", "Oslo", "Bergen", "Bergen", "Bergen"],
        "sales_eur": [10.0, 12.0, 15.0, 8.0, 7.0, 9.0],
    }
)


def figures():
    return {"sales": px.line(SALES, x="month", y="sales_eur", color="store")}  # xpd: axis-title-column-name,legend-instead-of-labels
