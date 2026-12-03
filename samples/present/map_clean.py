"""A choropleth in the house style, as `xpd views create` scaffolds it."""

# present: workflow=views kind=map
# present: defects=
# present: require=choropleth-rates-not-counts,map-class-breaks,thematic-map-context
# present: forbid=network-form-by-task,network-density-reduction,traceable-network-layout,hierarchy-display-form,flow-and-path-encoding

import pandas as pd
import plotly.express as px

DEATHS = pd.DataFrame({"iso3": ["NOR", "SWE", "FIN"], "deaths_per_100k": [6.1, 5.2, 8.9]})
SOURCE = "Source: Nordic health statistics, 2026."


def figures():
    figure = px.choropleth(
        DEATHS,
        locations="iso3",
        color="deaths_per_100k",
        projection="eckert4",
        color_continuous_scale="Blues",
        labels={"deaths_per_100k": "Road deaths per 100,000"},
        title="Finland has the highest road death rate in the Nordics",
        template="plotly_white+xgridoff",
    )
    figure.update_geos(fitbounds="locations")
    figure.add_annotation(text=SOURCE, xref="paper", yref="paper", x=0, y=-0.1, showarrow=False)
    return {"deaths": figure}
