"""A heatmap drawn with plotly defaults."""

# present: workflow=charts kind=heatmap
# present: defects=default-template,missing-source,missing-title
# present: require=repeat-cycle,zero-and-missing

import pandas as pd
import plotly.express as px  # xpd: default-template

VISITS = pd.DataFrame([[3, 5, 9], [4, 8, 12], [2, 3, 4]], index=["Mon", "Tue", "Wed"], columns=["9", "12", "15"])


def figures():
    return {"visits": px.imshow(VISITS)}
