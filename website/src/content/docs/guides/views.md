---
title: Review multi-panel views, maps, networks, and report layout
description: Audit multi-panel layouts, Dash dashboards, geospatial maps, networks, hierarchies, flows, and page-level narrative presentation against 69 principles with a recorded ledger.
sidebar:
  order: 4
---

Run `xpd views <paths>` to audit multi-panel layouts (`make_subplots`, `facet_col`, `facet_row`, Dash dashboards, multi-axes Matplotlib subplots), geospatial maps (`px.choropleth`, `scatter_map`, `scatter_geo`), specialized displays (`treemap`, `icicle`, `sankey`, `parcoords`, `parcats`), and page-level report narrative (headlines, captions, provenance, and commentary alignment) against 69 principles from `rules/xpd/present.yml`.

The [view gallery](../view-examples/) compares Plotly views before and after applying each view principle.

## Review static view code

```python title="dashboard.py"
import plotly.express as px
from plotly.subplots import make_subplots


def region_map(df):
    return px.choropleth(df, locations="iso", color="score", projection="mercator")


def region_panels():
    return make_subplots(rows=1, cols=2)
```

```console
$ xpd views dashboard.py --format text
xpd views: 2 findings (1 wrong, 0 bad, 1 ugly) in 1 file (1 Python, 0 JS/TS), 2 views, 105 checklist items
Note: static-only scan; pass --adapter to run runtime checks (compound panel colors, facet scales, choropleth projections, and typography).
Libraries: plotly
Views:
  b1f4c562  dashboard.py:6  px.choropleth (map in plotly, route: px.choropleth)
  a7c27767  dashboard.py:10  make_subplots (panels in plotly, route: facet_col, or make_subplots)
Review coverage: 0/1 modules settled (1 remaining), 0/105 checklist items answered

Graphical integrity: distortions of scale, baseline, dimensions, money, or context: 1
  non-equal-area-choropleth [wrong]: 1
    6231e8b5  dashboard.py:6  `px.choropleth` uses a non-equal-area map projection. Use `natural earth`, `albers usa`, or `eckert4` (Wilke 2019 p. 165).

Data-ink and chartjunk: non-data frames, grids, patterns, and software chrome: 1
  default-template [ugly]: 1
    913a9925  dashboard.py:1  `plotly/default-template`: This file sets no template, and plotly then draws with its default "plotly", which fills the plot area with #E5ECF6 and drew 10 white grid lines on a scatter plot. That ink shows no data, and Tufte asks to erase non-data-ink. Default to the Warm Editorial template (`xpd api xpd/recipe/plotly-chart`) and set pio.templates.default once, or help the user pick or tailor a non-tinted theme (Warm Editorial, Slate Dark, Soft Grid, or Transparent) if they dislike those presets (Tufte 2001 p. 96).

Encoding and form: weak chart types, unordered palettes, smoothing, and ordering: 0

Words and layout: legends, labels, typography, aspect ratio, and slope banking: 0

Checklist: 105 items
  3a68e534/substance  dashboard.py (the page around its figures) (Substance over method, Tufte 2001, page 13)  Does the design send the reader to the substance of the data rather than to the method, the graphic design or the software, and would someone who knows the subject and the statistics stand behind it?
  b1f4c562/compare  dashboard.py:6 (map in plotly) (Encourage comparison, Tufte 2001, page 13)  Are the values the reader must compare placed side by side in one view, with marks of the same shape on a common scale?
  b1f4c562/overview-and-detail  dashboard.py:6 (map in plotly) (Several levels of detail, Tufte 2001, page 13)  Can a reader see the overall pattern at a glance and the fine structure up close, in one coherent display of a complex data set?
  3a68e534/purpose  dashboard.py (the page around its figures) (A clear purpose, Tufte 2001, page 13)  What is the chart for, description, exploration, tabulation or decoration, and is a chart the right format for it, or would a sentence, a table or a combination serve better?
  3a68e534/integrate-text  dashboard.py (the page around its figures) (Graphics integrated with text, Tufte 2001, page 13)  Is the chart run into the text that discusses it, in the same typeface, without ruled lines that wall it off, repeated near later references, and with Figure spelled out?
  b1f4c562/map-area  dashboard.py:6 (map in plotly) (Area on maps, Tufte 2001, page 20)  On a shaded map, does land area stand for importance where the quantity is people or counts, and could collection practice explain the pattern?
  b1f4c562/labels  dashboard.py:6 (map in plotly) (Clear, detailed labeling, Tufte 2001, page 56)  Are the scales, units, sources and important events labeled on the chart, so no reading is ambiguous, and does an exploratory chart say how to read it?
  b1f4c562/right-numbers  dashboard.py:6 (map in plotly) (The right numbers, Tufte 2001, page 80)  Are these the right numbers for the question: a sound model, enough data, and a statistic worth showing, rather than a thin or simple series dressed up?
  b1f4c562/data-ink  dashboard.py:6 (map in plotly) (Maximize the data-ink ratio, Tufte 2001, page 96)  Which ink shows no data? Could the background tint, frame, ticks, debris or uniform notes be erased or moved to the caption without loss, after a revision that compares versions?
  b1f4c562/repeat-cycle  dashboard.py:6 (map in plotly) (Repeat a cycle, Tufte 2001, page 98)  For a cyclical series such as hours, seasons or longitude, does the chart repeat part of the cycle or overlay its phases, so the eye can follow across the seam?
  b1f4c562/uniform-notes-to-caption  dashboard.py:6 (map in plotly) (Move uniform notes to the caption, Tufte 2001, page 101)  Are repeated bar outlines, repeated panel frames, and uniform annotations such as identical significance markers moved to the caption?
  b1f4c562/grid  dashboard.py:6 (map in plotly) (Mute the grid, Tufte 2001, page 112)  Are heavy or dual-direction grids removed, keeping only faint directional major gridlines perpendicular to the primary value axis when value lookup matters?
  b1f4c562/zero-and-missing  dashboard.py:6 (map in plotly) (Zero and missing, Tufte 2001, page 145)  Are zero values and missing values drawn differently, so an absent bar or a blank cell is not read as zero?
  b1f4c562/lines-of-sight  dashboard.py:6 (map in plotly) (Lines of sight, Tufte 2001, page 155)  Is the display ordered so the eye reads it in a clear hierarchy, with steady horizontal or vertical lines of sight and aligned values?
  b1f4c562/craft  dashboard.py:6 (map in plotly) (Careful production, Tufte 2001, page 177)  Is the chart drawn with care in its technical details: no repeated or mistyped scale values, no clipped or overlapping text, one typeface?
  b1f4c562/labels-on-graphic  dashboard.py:6 (map in plotly) (Labels on the graphic, Tufte 2001, page 183)  Are series and areas labeled on the chart itself, so no legend is needed?
  b1f4c562/color-deficient  dashboard.py:6 (map in plotly) (Color-deficient readers, Tufte 2001, page 183)  Do all categorical series stay distinguishable under deuteranomaly, protanomaly, tritanomaly, and grayscale through a CVD-safe palette (such as Okabe-Ito) plus direct labels or secondary channels?
  3a68e534/judgment  dashboard.py (the page around its figures) (Judgment, Tufte 2001, page 191)  Where the chart breaks one of these principles, does the exception show the data better?
  b1f4c562/too-many-colors  dashboard.py:6 (map in plotly) (Limit discrete categorical colors, Wilke 2019, page 234)  Does the chart stay at 8 or fewer discrete categorical colors, using grouping, direct labels, or small multiples when there are more categories?
  b1f4c562/tiny-axis-labels  dashboard.py:6 (map in plotly) (Keep axis labels legible when scaled down, Wilke 2019, page 292)  Are axis tick labels and titles large enough (at least 9 px, and proportional to canvas width) to remain readable when shrunk into a report or slide?
  b1f4c562/three-part-captions  dashboard.py:6 (map in plotly) (Write complete captions without repeating titles, Cleveland 1994, page 55)  Does the figure state what is graphed, call out the key pattern, and cite its data source cleanly without duplicating the title inside both the plot and surrounding caption?
  b1f4c562/foreground-contrast  dashboard.py:6 (map in plotly) (Keep essential foreground contrast, Wilke 2019, page 283)  Do text and meaningful marks have enough contrast with their immediate backgrounds at the intended size?
  b1f4c562/keep-plot-text-clear  dashboard.py:6 (map in plotly) (Keep text clear of data, Cleveland 1994, page 47)  Are keys and notes out of the data region where possible, with interior labels distinct from marks and clear of important evidence?
  b1f4c562/legible-overlapping-layers  dashboard.py:6 (map in plotly) (Keep overlapping layers readable, Wilke 2019, page 299)  Can readers tell overlapping graphical layers apart and follow the series or marks that matter?
  b1f4c562/align-commentary-with-display  dashboard.py:6 (map in plotly) (Match commentary to displayed comparisons, Jenkinson 1949, page 50)  Does the accompanying discussion use the display's measures, comparison direction and grouping, with any change made explicit?
  b1f4c562/axis-reading-conventions  dashboard.py:6 (map in plotly) (Make axes easy to read, Cleveland 1994, page 16)  Are scale positions, directions and tick intervals easy to use at the available axis length?
  b1f4c562/concise-display-language  dashboard.py:6 (map in plotly) (Use concise display wording, Knaflic 2015, page 137)  Do titles, labels and notes use concise wording that leaves longer supporting detail available where readers need it?
  b1f4c562/disclose-relative-reference  dashboard.py:6 (map in plotly) (Name the base of relative values, Few 2012, page 103)  Can readers identify the denominator or reference group, value or period for every material percentage, share or relative effect?
  b1f4c562/display-provenance-and-method  dashboard.py:6 (map in plotly) (Document how values were produced, Tufte 1997, page 40)  Does the display identify material transformations, reconstructions and preparers or methods needed to understand how shown values were produced?
  b1f4c562/display-text-hierarchy  dashboard.py:6 (map in plotly) (Make display text roles apparent, Tufte 2001, page 177)  Do titles, subtitles, captions, annotations and notes have consistent weight and placement for their roles?
  b1f4c562/display-tone-and-style  dashboard.py:6 (map in plotly) (Match styling to the subject, Knaflic 2015, page 119)  Do type and palette suit the subject and publication, with visual associations that support the intended meaning?
  b1f4c562/headline-states-takeaway  dashboard.py:6 (map in plotly) (Put the takeaway in the headline, Knaflic 2015, page 139)  When a display supports a clear finding or recommendation, does its headline state the takeaway a reader should recognize first?
  b1f4c562/legible-at-output-scale  dashboard.py:6 (map in plotly) (Check the actual viewing conditions, Cleveland 1994, page 53)  Can intended readers interpret the essential marks and comparisons in the actual display medium and at its final size?
  b1f4c562/link-labels-to-referents  dashboard.py:6 (map in plotly) (Connect labels to their evidence, Wilke 2019, page 287)  Can readers immediately identify the exact mark each label or callout describes, without altering how its value appears?
  b1f4c562/panel-identification  dashboard.py:6 (map in plotly) (Identify panels and analytical roles, Wilke 2019, page 256)  Can readers identify what each panel or related display represents and refer to it unambiguously?
  b1f4c562/place-and-fit-legends  dashboard.py:6 (map in plotly) (Keep retained legends easy to use, Knaflic 2015, page 160)  If a key is needed, does its placement, size and ordering make the symbols easy to match while leaving the data prominent?
  b1f4c562/reference-region-marking  dashboard.py:6 (map in plotly) (Mark useful boundaries and benchmarks, Knaflic 2015, page 135)  Are reference ranges, periods or exact benchmark positions made visible where readers need them for comparison?
  b1f4c562/show-derived-comparisons  dashboard.py:6 (map in plotly) (Show the comparison directly, Cleveland 1994, page 257)  Does the display directly state or encode a rank, gap, cumulative quantity or other derived comparison when that is the reader's main task?
  b1f4c562/validate-display-reading  dashboard.py:6 (map in plotly) (Check how readers interpret displays, Cleveland 1994, page 112)  Has the design been checked for what intended readers notice and infer when alternative forms could change the reading?
  b1f4c562/spatial-layout-fidelity  dashboard.py:6 (map in plotly) (Preserve meaningful spatial relationships, Few 2012, page 134)  Does the layout preserve the positions, extents and relationships the spatial comparison relies on, and explain any intentional distortions?
  b1f4c562/facet-for-comparison  dashboard.py:6 (map in plotly) (Choose facets for the comparison, Cleveland 1994, page 200)  Do facet variables, partitions and panel forms expose the intended comparisons while preserving enough structure within panels?
  b1f4c562/flow-and-path-encoding  dashboard.py:6 (map in plotly) (Make connected paths readable, Tufte 2001, page 101)  Do the marks show which stages, events or locations are connected and make relevant flow direction and magnitude readable?
  b1f4c562/hierarchy-display-form  dashboard.py:6 (map in plotly) (Expose hierarchy and useful depth, Wilke 2019, page 108)  Does the hierarchy view reveal the levels, memberships and comparisons that matter?
  b1f4c562/matrix-form-for-pairwise-data  dashboard.py:6 (map in plotly) (Make pairwise patterns locatable, Cleveland 1994, page 195)  When many pairs must be inspected, does the display make each pair easy to locate without losing the patterns among pairs?
  b1f4c562/network-form-by-task  dashboard.py:6 (map in plotly) (Choose network form by task, Munzner 2014, page 208)  Does the network representation support the intended route, adjacency or link-value reading at the displayed density?
  b1f4c562/preserve-matrix-key-semantics  dashboard.py:6 (map in plotly) (Preserve both matrix keys, Munzner 2014, page 157)  Does the matrix dedicate one dimension to each key and correctly preserve the meaning of ordered pairs?
  b1f4c562/split-overloaded-views  dashboard.py:6 (map in plotly) (Separate overloaded comparisons into views, Few 2012, page 195)  When one display cannot keep different comparisons readable, do focused views show each comparison clearly?
  b1f4c562/thematic-map-context  dashboard.py:6 (map in plotly) (Include useful geographic context, Wilke 2019, page 169)  Does the thematic map provide the geographic references readers need to orient themselves and judge location or extent?
  b1f4c562/trace-entities-across-views  dashboard.py:6 (map in plotly) (Make individual trajectories traceable, Tufte 2001, page 135)  Can readers follow the same entity or observation across occasions, states or coordinated views?
  b1f4c562/traceable-network-layout  dashboard.py:6 (map in plotly) (Reduce obstacles to path tracing, Wilke 2019, page 115)  Can readers trace the relevant links in a network or flow display through its actual layout?
  3a68e534/text-line-length  dashboard.py (the page around its figures) (Keep text lines 45 to 90 characters long, Butterick 2018, page 6)  Do the paragraphs, notes and long annotations around the displays run 45 to 90 characters a line?
  b1f4c562/choropleth-rates-not-counts  dashboard.py:6 (map in plotly) (Shade areas by rates, not raw counts, Slocum 2023, page 9)  Does a shaded area map show a rate, density or share, leaving raw counts to sized point symbols?
  b1f4c562/map-class-breaks  dashboard.py:6 (map in plotly) (Choose map classes from the data distribution, Monmonier 2018, page 173)  Do the class breaks of a classed map follow the distribution of the data, with few enough classes to tell their colors apart and the method stated?
  b1f4c562/network-density-reduction  dashboard.py:6 (map in plotly) (Filter a dense network before drawing it, Lanum 2017, page 44)  Is a dense network filtered or grouped down to the nodes and links the question needs, instead of drawing every link at once?
  a7c27767/compare  dashboard.py:10 (panels in plotly) (Encourage comparison, Tufte 2001, page 13)  Are the values the reader must compare placed side by side in one view, with marks of the same shape on a common scale?
  a7c27767/overview-and-detail  dashboard.py:10 (panels in plotly) (Several levels of detail, Tufte 2001, page 13)  Can a reader see the overall pattern at a glance and the fine structure up close, in one coherent display of a complex data set?
  a7c27767/labels  dashboard.py:10 (panels in plotly) (Clear, detailed labeling, Tufte 2001, page 56)  Are the scales, units, sources and important events labeled on the chart, so no reading is ambiguous, and does an exploratory chart say how to read it?
  a7c27767/right-numbers  dashboard.py:10 (panels in plotly) (The right numbers, Tufte 2001, page 80)  Are these the right numbers for the question: a sound model, enough data, and a statistic worth showing, rather than a thin or simple series dressed up?
  a7c27767/data-ink  dashboard.py:10 (panels in plotly) (Maximize the data-ink ratio, Tufte 2001, page 96)  Which ink shows no data? Could the background tint, frame, ticks, debris or uniform notes be erased or moved to the caption without loss, after a revision that compares versions?
  a7c27767/uniform-notes-to-caption  dashboard.py:10 (panels in plotly) (Move uniform notes to the caption, Tufte 2001, page 101)  Are repeated bar outlines, repeated panel frames, and uniform annotations such as identical significance markers moved to the caption?
  a7c27767/grid  dashboard.py:10 (panels in plotly) (Mute the grid, Tufte 2001, page 112)  Are heavy or dual-direction grids removed, keeping only faint directional major gridlines perpendicular to the primary value axis when value lookup matters?
  a7c27767/lines-of-sight  dashboard.py:10 (panels in plotly) (Lines of sight, Tufte 2001, page 155)  Is the display ordered so the eye reads it in a clear hierarchy, with steady horizontal or vertical lines of sight and aligned values?
  a7c27767/craft  dashboard.py:10 (panels in plotly) (Careful production, Tufte 2001, page 177)  Is the chart drawn with care in its technical details: no repeated or mistyped scale values, no clipped or overlapping text, one typeface?
  a7c27767/order  dashboard.py:10 (panels in plotly) (Order by content, Tufte 2001, page 178)  Are categories ordered by content or by value rather than alphabetically?
  a7c27767/table-topical-groups  dashboard.py:10 (panels in plotly) (Supertable topical row grouping, Tufte 2001, page 179)  For dense tables with many rows or many localized comparisons, are rows organized into topical clusters of 3 to 7 rows with subtle horizontal dividers instead of a flat wall of rows or dozens of tiny bar charts?
  a7c27767/labels-on-graphic  dashboard.py:10 (panels in plotly) (Labels on the graphic, Tufte 2001, page 183)  Are series and areas labeled on the chart itself, so no legend is needed?
  a7c27767/color-deficient  dashboard.py:10 (panels in plotly) (Color-deficient readers, Tufte 2001, page 183)  Do all categorical series stay distinguishable under deuteranomaly, protanomaly, tritanomaly, and grayscale through a CVD-safe palette (such as Okabe-Ito) plus direct labels or secondary channels?
  a7c27767/too-many-colors  dashboard.py:10 (panels in plotly) (Limit discrete categorical colors, Wilke 2019, page 234)  Does the chart stay at 8 or fewer discrete categorical colors, using grouping, direct labels, or small multiples when there are more categories?
  a7c27767/tiny-axis-labels  dashboard.py:10 (panels in plotly) (Keep axis labels legible when scaled down, Wilke 2019, page 292)  Are axis tick labels and titles large enough (at least 9 px, and proportional to canvas width) to remain readable when shrunk into a report or slide?
  a7c27767/inconsistent-compound-colors  dashboard.py:10 (panels in plotly) (Keep visual language consistent across compound panels, Wilke 2019, page 261)  In a multi-panel compound figure, does every shared category keep the exact same color, symbol, and style across all panels?
  a7c27767/three-part-captions  dashboard.py:10 (panels in plotly) (Write complete captions without repeating titles, Cleveland 1994, page 55)  Does the figure state what is graphed, call out the key pattern, and cite its data source cleanly without duplicating the title inside both the plot and surrounding caption?
  a7c27767/foreground-contrast  dashboard.py:10 (panels in plotly) (Keep essential foreground contrast, Wilke 2019, page 283)  Do text and meaningful marks have enough contrast with their immediate backgrounds at the intended size?
  a7c27767/keep-plot-text-clear  dashboard.py:10 (panels in plotly) (Keep text clear of data, Cleveland 1994, page 47)  Are keys and notes out of the data region where possible, with interior labels distinct from marks and clear of important evidence?
  a7c27767/legible-overlapping-layers  dashboard.py:10 (panels in plotly) (Keep overlapping layers readable, Wilke 2019, page 299)  Can readers tell overlapping graphical layers apart and follow the series or marks that matter?
  a7c27767/align-commentary-with-display  dashboard.py:10 (panels in plotly) (Match commentary to displayed comparisons, Jenkinson 1949, page 50)  Does the accompanying discussion use the display's measures, comparison direction and grouping, with any change made explicit?
  a7c27767/axis-reading-conventions  dashboard.py:10 (panels in plotly) (Make axes easy to read, Cleveland 1994, page 16)  Are scale positions, directions and tick intervals easy to use at the available axis length?
  a7c27767/concise-display-language  dashboard.py:10 (panels in plotly) (Use concise display wording, Knaflic 2015, page 137)  Do titles, labels and notes use concise wording that leaves longer supporting detail available where readers need it?
  a7c27767/disclose-relative-reference  dashboard.py:10 (panels in plotly) (Name the base of relative values, Few 2012, page 103)  Can readers identify the denominator or reference group, value or period for every material percentage, share or relative effect?
  a7c27767/display-provenance-and-method  dashboard.py:10 (panels in plotly) (Document how values were produced, Tufte 1997, page 40)  Does the display identify material transformations, reconstructions and preparers or methods needed to understand how shown values were produced?
  a7c27767/display-text-hierarchy  dashboard.py:10 (panels in plotly) (Make display text roles apparent, Tufte 2001, page 177)  Do titles, subtitles, captions, annotations and notes have consistent weight and placement for their roles?
  a7c27767/display-tone-and-style  dashboard.py:10 (panels in plotly) (Match styling to the subject, Knaflic 2015, page 119)  Do type and palette suit the subject and publication, with visual associations that support the intended meaning?
  a7c27767/headline-states-takeaway  dashboard.py:10 (panels in plotly) (Put the takeaway in the headline, Knaflic 2015, page 139)  When a display supports a clear finding or recommendation, does its headline state the takeaway a reader should recognize first?
  a7c27767/legible-at-output-scale  dashboard.py:10 (panels in plotly) (Check the actual viewing conditions, Cleveland 1994, page 53)  Can intended readers interpret the essential marks and comparisons in the actual display medium and at its final size?
  a7c27767/link-labels-to-referents  dashboard.py:10 (panels in plotly) (Connect labels to their evidence, Wilke 2019, page 287)  Can readers immediately identify the exact mark each label or callout describes, without altering how its value appears?
  a7c27767/panel-identification  dashboard.py:10 (panels in plotly) (Identify panels and analytical roles, Wilke 2019, page 256)  Can readers identify what each panel or related display represents and refer to it unambiguously?
  a7c27767/place-and-fit-legends  dashboard.py:10 (panels in plotly) (Keep retained legends easy to use, Knaflic 2015, page 160)  If a key is needed, does its placement, size and ordering make the symbols easy to match while leaving the data prominent?
  a7c27767/reference-region-marking  dashboard.py:10 (panels in plotly) (Mark useful boundaries and benchmarks, Knaflic 2015, page 135)  Are reference ranges, periods or exact benchmark positions made visible where readers need them for comparison?
  a7c27767/show-derived-comparisons  dashboard.py:10 (panels in plotly) (Show the comparison directly, Cleveland 1994, page 257)  Does the display directly state or encode a rank, gap, cumulative quantity or other derived comparison when that is the reader's main task?
  a7c27767/validate-display-reading  dashboard.py:10 (panels in plotly) (Check how readers interpret displays, Cleveland 1994, page 112)  Has the design been checked for what intended readers notice and infer when alternative forms could change the reading?
  a7c27767/spatial-layout-fidelity  dashboard.py:10 (panels in plotly) (Preserve meaningful spatial relationships, Few 2012, page 134)  Does the layout preserve the positions, extents and relationships the spatial comparison relies on, and explain any intentional distortions?
  a7c27767/facet-for-comparison  dashboard.py:10 (panels in plotly) (Choose facets for the comparison, Cleveland 1994, page 200)  Do facet variables, partitions and panel forms expose the intended comparisons while preserving enough structure within panels?
  a7c27767/flow-and-path-encoding  dashboard.py:10 (panels in plotly) (Make connected paths readable, Tufte 2001, page 101)  Do the marks show which stages, events or locations are connected and make relevant flow direction and magnitude readable?
  a7c27767/hierarchy-display-form  dashboard.py:10 (panels in plotly) (Expose hierarchy and useful depth, Wilke 2019, page 108)  Does the hierarchy view reveal the levels, memberships and comparisons that matter?
  a7c27767/matrix-form-for-pairwise-data  dashboard.py:10 (panels in plotly) (Make pairwise patterns locatable, Cleveland 1994, page 195)  When many pairs must be inspected, does the display make each pair easy to locate without losing the patterns among pairs?
  a7c27767/network-form-by-task  dashboard.py:10 (panels in plotly) (Choose network form by task, Munzner 2014, page 208)  Does the network representation support the intended route, adjacency or link-value reading at the displayed density?
  a7c27767/preserve-matrix-key-semantics  dashboard.py:10 (panels in plotly) (Preserve both matrix keys, Munzner 2014, page 157)  Does the matrix dedicate one dimension to each key and correctly preserve the meaning of ordered pairs?
  a7c27767/split-overloaded-views  dashboard.py:10 (panels in plotly) (Separate overloaded comparisons into views, Few 2012, page 195)  When one display cannot keep different comparisons readable, do focused views show each comparison clearly?
  a7c27767/thematic-map-context  dashboard.py:10 (panels in plotly) (Include useful geographic context, Wilke 2019, page 169)  Does the thematic map provide the geographic references readers need to orient themselves and judge location or extent?
  a7c27767/trace-entities-across-views  dashboard.py:10 (panels in plotly) (Make individual trajectories traceable, Tufte 2001, page 135)  Can readers follow the same entity or observation across occasions, states or coordinated views?
  a7c27767/traceable-network-layout  dashboard.py:10 (panels in plotly) (Reduce obstacles to path tracing, Wilke 2019, page 115)  Can readers trace the relevant links in a network or flow display through its actual layout?
  a7c27767/dashboard-single-screen  dashboard.py:10 (panels in plotly) (Fit a monitoring dashboard on one screen, Few 2006, page 27)  Does a monitoring dashboard show everything that must be compared on one screen, with no scrolling or switching between screens?
  a7c27767/kpi-comparison-context  dashboard.py:10 (panels in plotly) (Give each headline measure a comparison, Few 2006, page 43)  Does each headline number come with the target, prior period or range that tells the reader whether it is good or bad?
  a7c27767/dashboard-priority-placement  dashboard.py:10 (panels in plotly) (Give the most important measures the most prominent place, Few 2006, page 56)  Do the most important measures sit in the most prominent position and size, with supporting detail smaller and lower?
  a7c27767/alerts-reserved-for-exceptions  dashboard.py:10 (panels in plotly) (Reserve alerts for what needs attention, Few 2006, page 132)  Are alert colors and icons limited to the few measures that need action, with one alert meaning and no mark on measures that are fine?
  a7c27767/network-density-reduction  dashboard.py:10 (panels in plotly) (Filter a dense network before drawing it, Lanum 2017, page 44)  Is a dense network filtered or grouped down to the nodes and links the question needs, instead of drawing every link at once?

Packages (/home/bsa/src/github.com/bjoernaagaard/xpd/website/.mcp-venv)
  Installed: plotly 7.1, matplotlib 3.11.2, seaborn 0.13.2
  Missing: dash
  Policy: Distinguish installed packages from missing ones before choosing an implementation. If a missing recommended package fits the task, ask the user whether to install it (for example with `uv add <package>`) before falling back to hand-rolled manual code.
```

## List all view principles

```console
$ xpd views --questions --format json | jq '{workflow, questions: (.questions | length), findings: (.findings | length)}'
{
  "workflow": "views",
  "questions": 69,
  "findings": 27
}
```
