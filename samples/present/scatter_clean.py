"""A scatter plot in the house style, as `xpd charts create` scaffolds it."""

# present: workflow=charts kind=scatter
# present: defects=
# present: require=reference-curves,marginal

import pandas as pd
import plotly.express as px

COUNTRIES = pd.DataFrame(
    {"gdp_per_capita": [1.2, 5.4, 12.0, 30.5, 48.1], "life_expectancy": [58.0, 66.0, 72.0, 79.0, 82.0]}
)
SOURCE = "Source: World Bank, 2026."


def figures():
    figure = px.scatter(
        COUNTRIES,
        x="gdp_per_capita",
        y="life_expectancy",
        labels={"gdp_per_capita": "GDP per person in thousand dollars", "life_expectancy": "Life expectancy in years"},
        title="Richer countries live longer, with smaller gains at the top",
        template="plotly_white+xgridoff",
    )
    figure.update_traces(marker={"symbol": "circle-open"})
    figure.add_annotation(text=SOURCE, xref="paper", yref="paper", x=0, y=-0.2, showarrow=False)
    return {"wealth": figure}
