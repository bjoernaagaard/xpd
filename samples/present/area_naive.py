"""A stacked area chart drawn with plotly defaults."""

# present: workflow=charts kind=area
# present: defects=column-name-label,default-template,legend-instead-of-labels,missing-source,missing-title
# present: require=scale-choice,lines

import pandas as pd
import plotly.express as px  # xpd: default-template

UNITS = pd.DataFrame(
    {
        "month": [1, 2, 3, 1, 2, 3],
        "product": ["Tea", "Tea", "Tea", "Coffee", "Coffee", "Coffee"],
        "units_sold": [5, 6, 7, 9, 8, 10],
    }
)


def figures():
    return {"units": px.area(UNITS, x="month", y="units_sold", color="product")}  # xpd: axis-title-column-name
