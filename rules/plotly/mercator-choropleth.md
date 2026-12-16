A Mercator or equirectangular projection stretches land far from the equator, so shaded regions near the poles look larger than their data warrants. Use an equal-area projection for a shaded map.

```diff lang="python"
-fig = px.choropleth(df, locations="iso_alpha", color="lifeExp", projection="mercator")
+fig = px.choropleth(df, locations="iso_alpha", color="lifeExp", projection="eckert4")
```

## What the rule reports

The rule reports a shaded map drawn on a projection that does not keep areas.

| Setting | Calls |
| --- | --- |
| `projection="mercator"` or `projection="equirectangular"` | `px.choropleth` |
| No `projection` argument, and no projection set anywhere in the file, so plotly draws `equirectangular` | `px.choropleth` |

## How to fix it

Run `xpd check --fix --unsafe-fixes` to apply the automatic fix, or `xpd check --plan` / MCP `fix_plan` when a site needs a refactor brief.

Wilke calls an equal-area projection "a good choice for mapping applications that require
accurate reproduction of areas" (page 165). Monmonier writes that "some projections, called
equivalent or equal-area, allow the mapmaker to preserve areal" relationships, and Brewer that
"maps of point patterns or area densities need equal-area projections for accurate
interpretation". `"eckert4"` keeps areas for a world map and `"albers usa"` for the United
States.

The rule reads the `projection` argument of `px.choropleth`, and treats a call without one as
equirectangular unless the file sets a projection elsewhere, such as with
`fig.update_geos(projection_type=...)`. For a projection on `go.Choropleth`, run `xpv look` on
the drawn figure, which checks it with its `equal-area-choropleth` rule.
