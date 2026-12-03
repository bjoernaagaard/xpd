"""A table in the house style, as `xpd tables create` scaffolds it."""

# present: workflow=tables kind=table
# present: defects=
# present: require=right-numbers

import pandas as pd
from great_tables import GT

REVENUE = pd.DataFrame({"Region": ["North", "East", "West"], "Revenue": [6.4, 4.2052, 3.14159]})


def figures():
    table = (
        GT(REVENUE)
        .tab_header(title="North earns twice the revenue of West")
        .cols_label(Revenue="Revenue in million euro")
        .fmt_number(columns="Revenue", decimals=1)
        .cols_align(align="right", columns="Revenue")
        .tab_source_note("Source: finance ledger, 2026.")
    )
    return {"revenue": table}
