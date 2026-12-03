"""A report page of two charts drawn with plotly defaults."""

# present: workflow=views kind=view
# present: defects=column-name-label,default-template,missing-source,missing-title
# present: forbid=network-form-by-task,network-density-reduction,traceable-network-layout,hierarchy-display-form,flow-and-path-encoding,thematic-map-context

import pandas as pd
import plotly.express as px  # xpd: default-template

SALES = pd.DataFrame({"month": [1, 2, 3], "sales_eur": [10.0, 12.0, 15.0], "returns_eur": [1.0, 0.8, 1.4]})


def figures():
    return {
        "sales": px.line(SALES, x="month", y="sales_eur"),  # xpd: axis-title-column-name
        "returns": px.bar(SALES, x="month", y="returns_eur"),  # xpd: axis-title-column-name
    }
