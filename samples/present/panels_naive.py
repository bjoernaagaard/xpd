"""Small multiples drawn with plotly defaults."""

# present: workflow=views kind=panels
# present: defects=column-name-label,default-template,missing-source,missing-title
# present: require=dashboard-single-screen,table-topical-groups
# present: forbid=network-form-by-task,network-density-reduction,traceable-network-layout,hierarchy-display-form,flow-and-path-encoding,thematic-map-context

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
    return {"sales": px.line(SALES, x="month", y="sales_eur", facet_col="store")}  # xpd: axis-title-column-name
