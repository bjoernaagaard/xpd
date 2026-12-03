"""A scatter plot drawn with plotly defaults."""

# present: workflow=charts kind=scatter
# present: defects=column-name-label,default-template,missing-source,missing-title
# present: require=reference-curves,marginal

import pandas as pd
import plotly.express as px  # xpd: default-template

COUNTRIES = pd.DataFrame(
    {"gdp_per_capita": [1.2, 5.4, 12.0, 30.5, 48.1], "life_expectancy": [58.0, 66.0, 72.0, 79.0, 82.0]}
)


def figures():
    return {"wealth": px.scatter(COUNTRIES, x="gdp_per_capita", y="life_expectancy")}  # xpd: axis-title-column-name
