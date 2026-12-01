# A great-tables table that passes the table review

A presentation table in the house style is a great-tables `GT` in the **Warm Editorial** theme below (warm `#FFF7ED` parchment surface, serif title with a muted subtitle, horizontal rules only, and right-aligned formatted numbers). The table states its title, units and source, groups rows by topic, and sets totals apart. `xpd tables --adapter` renders the `GT` to HTML and measures what a reader sees. Use Plotly `go.Table` for a table inside an interactive Plotly page, and AG Grid for a data grid that a reader sorts and filters. A pandas `Styler` is measured the same way, and it needs its index hidden, its numbers formatted and its figures right-aligned by hand.

Check the `packages` inventory printed by `xpd tables` (`great-tables`, `plotly`, `dash-ag-grid`). If `great-tables` is missing, ask the user whether to install it before falling back to another library.

## Asks

- make a presentation table from a data frame
- make a summary table for a report or a memo
- format a table with great-tables
- improve my table
- style a pandas table for a notebook or a PDF
- add totals, a source note and column spanners to a table

## Code

```python
"""A summary table of quarterly revenue by region, drawn with great-tables in Warm Editorial.

The table states its title, units and source, groups the rows by market, formats every number,
right-aligns the figures and their headers, and sets the total apart with a heavier rule. It
draws horizontal rules only.
"""

from functools import partial

import pandas as pd
from great_tables import GT, loc, style, vals

WARM_EDITORIAL_SURFACE = "#FFF7ED"
WARM_EDITORIAL_INK = "#1C1917"
WARM_EDITORIAL_MUTED = "#57534E"
WARM_EDITORIAL_RULE = "#E7DDD2"


def warm_editorial_table(table: GT) -> GT:
    """Style a great-tables table in Warm Editorial, with horizontal rules only."""
    return (
        table.opt_table_font(font=["Inter", "system-ui", "sans-serif"])
        .opt_align_table_header(align="left")
        .tab_options(
            table_background_color=WARM_EDITORIAL_SURFACE,
            table_font_color=WARM_EDITORIAL_INK,
            table_font_size="14px",
            table_border_top_style="none",
            table_border_bottom_color=WARM_EDITORIAL_RULE,
            heading_title_font_size="20px",
            heading_subtitle_font_size="14px",
            heading_border_bottom_style="none",
            column_labels_font_weight="600",
            column_labels_border_top_style="none",
            column_labels_border_bottom_color=WARM_EDITORIAL_INK,
            column_labels_border_bottom_width="1px",
            column_labels_vlines_style="none",
            table_body_hlines_color=WARM_EDITORIAL_RULE,
            table_body_vlines_style="none",
            table_body_border_bottom_color=WARM_EDITORIAL_RULE,
            row_group_font_weight="600",
            row_group_border_top_color=WARM_EDITORIAL_RULE,
            row_group_border_bottom_color=WARM_EDITORIAL_RULE,
            stub_border_style="none",
            grand_summary_row_border_color=WARM_EDITORIAL_INK,
            source_notes_font_size="12px",
            data_row_padding="6px",
            data_row_padding_horizontal="10px",
        )
        .tab_style(
            style=style.text(font="Georgia, 'Times New Roman', serif", weight="600"),
            locations=loc.title(),
        )
        .tab_style(style=style.text(color=WARM_EDITORIAL_MUTED), locations=loc.subtitle())
        .tab_style(style=style.text(color=WARM_EDITORIAL_MUTED), locations=loc.source_notes())
    )


def total_revenue(revenue: pd.DataFrame) -> pd.Series:
    """Sum the revenue of each quarter over every region."""
    return revenue[["q1", "q2"]].sum()


def revenue_table(revenue: pd.DataFrame) -> GT:
    """Build the revenue table, with one row for each region and one group for each market."""
    table = (
        GT(revenue, rowname_col="region", groupname_col="market", id="revenue-by-region")
        .tab_header(
            title="North America leads revenue in both quarters",
            subtitle="Revenue by region, USD millions, fiscal 2025",
        )
        .tab_spanner(label="Revenue", columns=["q1", "q2"])
        .cols_label(q1="Q1", q2="Q2", change="Change")
        .fmt_number(columns=["q1", "q2"], decimals=1)
        .fmt_percent(columns="change", decimals=0)
        .sub_missing(missing_text="n/a")
        .grand_summary_rows(
            fns={"All regions": total_revenue},
            fmt=partial(vals.fmt_number, decimals=1),
            missing_text="",
        )
        .tab_source_note("Source: finance ledger, closed 30 June 2025.")
    )
    return warm_editorial_table(table)


revenue = pd.DataFrame(
    {
        "market": ["Americas", "Americas", "Europe", "Europe", "Europe"],
        "region": ["North America", "Latin America", "Western Europe", "Nordics", "Baltics"],
        "q1": [41.2, 12.8, 30.5, 9.4, 2.1],
        "q2": [44.9, 13.1, 29.8, 10.2, 2.6],
        "change": [0.09, 0.02, -0.02, 0.09, 0.24],
    }
)


def figures() -> dict[str, GT]:
    """Return the table for `xpd tables --adapter`."""
    return {"revenue": revenue_table(revenue)}
```

## Commands

1. `xpd present <paths> --format json` surveys `charts`, `tables`, `views`, and `animate` in parallel and recommends which tracks fit the files.
2. `xpd tables <file> --format json` reviews presentation tables in great-tables, pandas `Styler`, Plotly `go.Table` and AG Grid.
3. `xpd tables <file> --adapter <adapter.py> --format json` renders each `GT` and `Styler` that `figures()` returns to HTML, and measures rules, striping, alignment, number formats, headings, notes, totals and cell padding.
4. `xpd tables start <paths> --check "<tests>" --adapter <adapter.py>` starts a recorded review ledger so `plan`, `gate`, and `finish` verify every fix and every checklist item.
5. `xpd tables --questions --format json` lists the table principles with their book citations and the finding kinds that the adapter measures.
