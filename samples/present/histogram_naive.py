"""A histogram drawn with plotly defaults."""

# present: workflow=charts kind=histogram
# present: defects=column-name-label,default-template,missing-source,missing-title
# present: require=bar-erase,quantile-dotplot

import pandas as pd
import plotly.express as px  # xpd: default-template

WAITS = pd.DataFrame({"wait_minutes": [3, 5, 5, 8, 9, 12, 14, 15, 21, 34]})


def figures():
    return {"waits": px.histogram(WAITS, x="wait_minutes")}  # xpd: axis-title-column-name
