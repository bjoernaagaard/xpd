---
title: Review presentation tables and data grids
description: Audit great-tables, pandas Styler, Plotly go.Table, Dash AG Grid, and AG Grid React or Community tables against 45 tabular presentation principles with a recorded ledger.
sidebar:
  order: 3
---

Run `xpd tables <paths>` to audit presentation tables and data grids in Python (great-tables `GT`, pandas `Styler`, Plotly `go.Table`, Dash AG Grid) and JavaScript or TypeScript (`ag-grid-react`, `ag-grid-community`, Plotly table traces) against 45 tabular presentation principles from the shared presentation catalog (`rules/xpd/present.yml`).

The [table gallery](../table-examples/) compares Plotly tables before and after applying each table principle.

## Review static table code

```python title="summary_table.py"
import plotly.graph_objects as go


def region_table():
    return go.Figure(
        go.Table(
            header={"values": ["region_name", "TOTAL_REVENUE"]},
            cells={"values": [["North", "South"], [12.3456, 8.9]]},
        )
    )
```

```console
$ xpd tables summary_table.py --format text
xpd tables: 2 findings (0 wrong, 0 bad, 2 ugly) in 1 file (1 Python, 0 JS/TS), 1 table, 43 checklist items
Note: static-only scan; pass --adapter to run runtime checks (table borders, decimal formatting, alignment, ordering, and grouping).
Libraries: plotly
Tables:
  7d3c183b  summary_table.py:6  go.Table (table in plotly, route: great_tables.GT, go.Table, or AG Grid (dash_ag_grid.AgGrid / AgGridReact))
Review coverage: 0/1 modules settled (1 remaining), 0/43 checklist items answered

Tabular presentation: borders, striping, alignment, formatting, grouping, and headers: 2
  table-raw-header [ugly]: 2
    2e4c8281  summary_table.py:6  `go.Table` header `region_name` looks like a raw identifier or all-caps label. Spell out headers in sentence case with units (Tufte 2001 p. 183).
    d110a0e2  summary_table.py:6  `go.Table` header `TOTAL_REVENUE` looks like a raw identifier or all-caps label. Spell out headers in sentence case with units (Tufte 2001 p. 183).

Words and layout: legends, labels, typography, aspect ratio, and slope banking: 0

Checklist: 43 items
  7d3c183b/right-numbers  summary_table.py:6 (table in plotly) (The right numbers, Tufte 2001, page 80)  Are these the right numbers for the question: a sound model, enough data, and a statistic worth showing, rather than a thin or simple series dressed up?
  7d3c183b/zero-and-missing  summary_table.py:6 (table in plotly) (Zero and missing, Tufte 2001, page 145)  Are zero values and missing values drawn differently, so an absent bar or a blank cell is not read as zero?
  7d3c183b/meaningful-id-order  summary_table.py:6 (table in plotly) (Meaningful identifier order, Tufte 2001, page 149)  When items carry identification codes or labels, are those identifiers assigned in a meaningful order such as chronological or size order rather than alphabetically?
  7d3c183b/craft  summary_table.py:6 (table in plotly) (Careful production, Tufte 2001, page 177)  Is the chart drawn with care in its technical details: no repeated or mistyped scale values, no clipped or overlapping text, one typeface?
  7d3c183b/text-table-for-prose  summary_table.py:6 (table in plotly) (Aligned text-table for small comparisons, Tufte 2001, page 178)  When presenting a handful of numbers for direct comparison, are they arranged in a clean aligned table rather than buried inside prose or boxed widgets?
  7d3c183b/table-alignment-and-precision  summary_table.py:6 (table in plotly) (Table numeric alignment and consistent precision, Tufte 2001, page 178)  Are numeric columns right-aligned (or decimal-aligned) with consistent rounding, and text labels left-aligned, with no raw unformatted floating-point strings?
  7d3c183b/order  summary_table.py:6 (table in plotly) (Order by content, Tufte 2001, page 178)  Are categories ordered by content or by value rather than alphabetically?
  7d3c183b/table-topical-groups  summary_table.py:6 (table in plotly) (Supertable topical row grouping, Tufte 2001, page 179)  For dense tables with many rows or many localized comparisons, are rows organized into topical clusters of 3 to 7 rows with subtle horizontal dividers instead of a flat wall of rows or dozens of tiny bar charts?
  7d3c183b/table-rules-and-borders  summary_table.py:6 (table in plotly) (Horizontal dividers only, no vertical cages or zebra stripes, Tufte 2001, page 179)  Does the table avoid vertical gridlines, full cell boxes, and alternating zebra striping, using thin horizontal rules only to separate headers, totals, and topical groups?
  7d3c183b/table-caption-and-source  summary_table.py:6 (table in plotly) (Table scope, units, and source note, Tufte 2001, page 179)  Does the table state its title, units, sample or scope, and data source clearly beside or inside the display so the numbers stand on their own?
  7d3c183b/table-semi-graphic  summary_table.py:6 (table in plotly) (Semi-graphical table for heavily labeled numbers, Tufte 2001, page 180)  Where heavily labeled rows benefit from visual comparison alongside exact figures, would inline sparklines, subtle bars, or a semi-graphical layout clarify the pattern?
  7d3c183b/table-header-clarity  summary_table.py:6 (table in plotly) (Spelled-out table headers with units, Tufte 2001, page 183)  Are all table column headers spelled out in sentence case with units rather than raw database field names, snake_case identifiers, or all-caps labels?
  7d3c183b/align-commentary-with-display  summary_table.py:6 (table in plotly) (Match commentary to displayed comparisons, Jenkinson 1949, page 50)  Does the accompanying discussion use the display's measures, comparison direction and grouping, with any change made explicit?
  7d3c183b/axis-reading-conventions  summary_table.py:6 (table in plotly) (Make axes easy to read, Cleveland 1994, page 16)  Are scale positions, directions and tick intervals easy to use at the available axis length?
  7d3c183b/concise-display-language  summary_table.py:6 (table in plotly) (Use concise display wording, Knaflic 2015, page 137)  Do titles, labels and notes use concise wording that leaves longer supporting detail available where readers need it?
  7d3c183b/disclose-relative-reference  summary_table.py:6 (table in plotly) (Name the base of relative values, Few 2012, page 103)  Can readers identify the denominator or reference group, value or period for every material percentage, share or relative effect?
  7d3c183b/display-provenance-and-method  summary_table.py:6 (table in plotly) (Document how values were produced, Tufte 1997, page 40)  Does the display identify material transformations, reconstructions and preparers or methods needed to understand how shown values were produced?
  7d3c183b/display-text-hierarchy  summary_table.py:6 (table in plotly) (Make display text roles apparent, Tufte 2001, page 177)  Do titles, subtitles, captions, annotations and notes have consistent weight and placement for their roles?
  7d3c183b/display-tone-and-style  summary_table.py:6 (table in plotly) (Match styling to the subject, Knaflic 2015, page 119)  Do type and palette suit the subject and publication, with visual associations that support the intended meaning?
  7d3c183b/headline-states-takeaway  summary_table.py:6 (table in plotly) (Put the takeaway in the headline, Knaflic 2015, page 139)  When a display supports a clear finding or recommendation, does its headline state the takeaway a reader should recognize first?
  7d3c183b/legible-at-output-scale  summary_table.py:6 (table in plotly) (Check the actual viewing conditions, Cleveland 1994, page 53)  Can intended readers interpret the essential marks and comparisons in the actual display medium and at its final size?
  7d3c183b/link-labels-to-referents  summary_table.py:6 (table in plotly) (Connect labels to their evidence, Wilke 2019, page 287)  Can readers immediately identify the exact mark each label or callout describes, without altering how its value appears?
  7d3c183b/place-and-fit-legends  summary_table.py:6 (table in plotly) (Keep retained legends easy to use, Knaflic 2015, page 160)  If a key is needed, does its placement, size and ordering make the symbols easy to match while leaving the data prominent?
  7d3c183b/reference-region-marking  summary_table.py:6 (table in plotly) (Mark useful boundaries and benchmarks, Knaflic 2015, page 135)  Are reference ranges, periods or exact benchmark positions made visible where readers need them for comparison?
  7d3c183b/show-derived-comparisons  summary_table.py:6 (table in plotly) (Show the comparison directly, Cleveland 1994, page 257)  Does the display directly state or encode a rank, gap, cumulative quantity or other derived comparison when that is the reader's main task?
  7d3c183b/validate-display-reading  summary_table.py:6 (table in plotly) (Check how readers interpret displays, Cleveland 1994, page 112)  Has the design been checked for what intended readers notice and infer when alternative forms could change the reading?
  7d3c183b/arrange-table-for-lookup  summary_table.py:6 (table in plotly) (Arrange tables for reader lookup, Tufte 1997, page 110)  Do the stub and column layout put lookup keys and related entries where readers can find and compare them?
  7d3c183b/complete-shared-table-labels  summary_table.py:6 (table in plotly) (Make Shared Table Labels Read Completely, Jenkinson 1949, page 122)  Does every table label that starts with a shared lead-in form a clear, accurate caption when read with that lead-in?
  7d3c183b/contextualize-model-estimates  summary_table.py:6 (table in plotly) (Show observed context for estimates, Wilke 2019, page 348)  Can readers relate adjusted, standardized or otherwise derived results to relevant observed or unadjusted quantities?
  7d3c183b/continued-table-context  summary_table.py:6 (table in plotly) (Preserve context across table breaks, Few 2012, page 182)  Where a table continues, do repeated headings and break positions keep each portion independently readable?
  7d3c183b/display-value-format  summary_table.py:6 (table in plotly) (Use task-appropriate value formats, Knaflic 2015, page 132)  Do displayed dates and numbers use unambiguous conventions and enough precision to support the task without implying unsupported detail?
  7d3c183b/document-model-specification  summary_table.py:6 (table in plotly) (Identify displayed model specifications, Miller 2013, page 83)  Does the results display identify what each model estimates and how its displayed variables, reference levels and controls are defined?
  7d3c183b/meaningful-effect-contrast  summary_table.py:6 (table in plotly) (Use meaningful effect increments, Miller 2013, page 402)  Do displayed effect comparisons use interpretable predictor changes of comparable size, with any difference in the size of the changes made clear?
  7d3c183b/present-model-inference  summary_table.py:6 (table in plotly) (Pair estimates with inferential evidence, Miller 2013, page 240)  Does the results display put each estimate with the inferential quantities and fit information readers need to interpret it?
  7d3c183b/show-interpretable-model-effects  summary_table.py:6 (table in plotly) (Show modeled effects in context, Miller 2013, page 464)  When coefficients alone obscure an effect, does the display show an interpretable result at meaningful combinations of inputs?
  7d3c183b/show-shared-table-cells  summary_table.py:6 (table in plotly) (Make shared table values unambiguous, Jenkinson 1949, page 246)  Does the table show exactly which rows or columns a single reported value covers when separate cell values are unavailable?
  7d3c183b/table-heading-hierarchy  summary_table.py:6 (table in plotly) (Make table heading scope clear, Wilke 2019, page 274)  Do stubs, headers, spanners and indents make the table's row and column hierarchy unmistakable?
  7d3c183b/table-headnote-for-reading-context  summary_table.py:6 (table in plotly) (Place table qualifications by scope in headnotes and footnotes, Jenkinson 1949, page 40)  Does the table place essential table-wide reading context, definitions, and qualifications up front in a headnote before the data, while keeping local qualifications keyed to the affected entries?
  7d3c183b/table-note-navigation  summary_table.py:6 (table in plotly) (Make table notes traceable, Jenkinson 1949, page 12)  Can readers tell which entries have keyed notes and locate the notes in reading order?
  7d3c183b/table-number-and-cross-reference  summary_table.py:6 (table in plotly) (Make tables and columns easy to cite and cross-reference, Jenkinson 1949, page 58)  Does the table use stable, unambiguous table and column identifiers and clear cross-references so readers can cite and locate every referenced display or detail?
  7d3c183b/table-spacing-and-fit  summary_table.py:6 (table in plotly) (Space table entries for scanning, Knaflic 2015, page 147)  Do column widths and row and column gaps make table entries and headings easy to scan at final size?
  7d3c183b/table-subtotals-and-totals  summary_table.py:6 (table in plotly) (Make table totals easy to find, Few 2012, page 180)  Are the needed totals and subtotals visible at predictable locations beside the groups they summarize?
  7d3c183b/tabular-figures-in-columns  summary_table.py:6 (table in plotly) (Set numeric columns in tabular figures, Butterick 2018, page 82)  Are numeric columns set in tabular figures of equal width, so digits of the same place value line up down the column?

Packages (/home/bsa/src/github.com/bjoernaagaard/xpd/website/.mcp-venv)
  Installed: great-tables 1.2, plotly 7.1
  Missing: dash-ag-grid
  Policy: Distinguish installed packages from missing ones before choosing an implementation. If a missing recommended package fits the task, ask the user whether to install it (for example with `uv add <package>`) before falling back to hand-rolled manual code.
```

## Runtime table checks

Pass `--adapter <adapter.py>` (or a shell command printing AG Grid JSON specs) to measure `table-borders`, `table-numbers`, and `table-structure` in Rust. Runtime analysis flags vertical rules, zebra striping, default gray `go.Table` chrome, unformatted decimals, misaligned headers or numeric cells, mixed zeros and nulls, alphabetical row sorting, and flat tables exceeding 12 rows without topical groups.

The adapter's `figures()` may return a great-tables `GT`, a pandas `Styler`, or a string of HTML that holds a `<table>`. xpd renders a `GT` with `as_raw_html()` and a `Styler` with `to_html()`, resolves the style of each cell from the markup and its `<style>` rules, and measures what a reader sees. A rendered HTML table gets five more checks.

| Finding kind | What the rendered table shows |
| --- | --- |
| `table-missing-title` | No title or caption |
| `table-missing-source` | No source note, and no title, subtitle or caption that names a source |
| `table-flattened-heading-hierarchy` | Adjacent column headers that repeat a word, such as `Loans 2024` and `Loans 2025`, with no spanner above them |
| `table-total-not-set-apart` | A subtotal or total row with no heavier rule above it and no bold figures |
| `table-cramped-cells` | Data cells with less than 8 px of left plus right padding |

Start a new presentation table from the great-tables recipe with `xpd api xpd/recipe/great-table`, which draws a `GT` in the Warm Editorial theme and passes every check above.

## List all table principles

```console
$ xpd tables --questions --format json | jq '{workflow, questions: (.questions | length), findings: (.findings | length)}'
{
  "workflow": "tables",
  "questions": 45,
  "findings": 14
}
```
