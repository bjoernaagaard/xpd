# A pandas pipeline of step functions

A pandas pipeline in the house style is a set of step functions joined with `pipe`. Each step takes the frame and returns it with `assign`, and one function names the steps in order. `xpd map` reads which step needs which column, and it prints the `columns=` list for the read. `xpd check` reports a step that runs before the step that adds its column.

Check the `packages` inventory that `xpo workflow survey data-prep` (or the `xpo` MCP `workflow_survey` tool) returns (`pandas`, `polars`, `pyarrow`, `bottleneck`, `scikit-learn`, `skrub`, `feature-engine`, `scipy`); if a fitting optional package is missing, ask the user whether to install it before falling back to manual code.

## Asks

- build a robust pandas pipeline
- build a pandas pipeline for data processing
- write a data processing pipeline with pipe and assign
- clean and prepare a dataframe in steps
- make my pandas code more robust

## Code

```python
"""Orders made ready for a report, with one function for each step.

    prepared(orders)
    ├── valid_rows()        rows with a customer and a positive quantity
    ├── amounts()           gross and net amount of each order
    └── customer_shares()   each order's share of what its customer spent
"""

from pathlib import Path

import pandas as pd

COLUMNS = ["customer", "quantity", "unit_price", "discount"]


def valid_rows(orders: pd.DataFrame) -> pd.DataFrame:
    known = orders["customer"].notna()
    return orders.loc[known & (orders["quantity"] > 0)]


def amounts(orders: pd.DataFrame) -> pd.DataFrame:
    gross = orders["quantity"] * orders["unit_price"]
    return orders.assign(gross_amount=gross, net_amount=gross - orders["discount"])


def customer_shares(orders: pd.DataFrame) -> pd.DataFrame:
    spent = orders.groupby("customer")["net_amount"].transform("sum")
    return orders.assign(customer_share=orders["net_amount"] / spent)


def prepared(orders: pd.DataFrame) -> pd.DataFrame:
    return orders.pipe(valid_rows).pipe(amounts).pipe(customer_shares)


def load_orders(path: Path) -> pd.DataFrame:
    orders = pd.read_parquet(path, columns=COLUMNS)
    return prepared(orders)
```

## Commands

For model preparation (including `skrub` `Cleaner`/`TableReport`/`fuzzy_join`/`Joiner` and `feature_engine` imputers, cappers, and schema guards), survey the files with `xpo workflow survey data-prep <paths>`, start a recorded run with `xpo workflow start data-prep <paths>`, record each checklist answer with `xpo workflow answer <run-id> <question-id> "<reason>"`, and close the run with `xpo workflow status <run-id>` and `xpo workflow finish <run-id>`. The `xpo` MCP `workflow_survey`, `workflow_start`, `workflow_answer` and `workflow_finish` tools take the same `workflow="data-prep"`.

1. `xpd map <file> --format json` lists each pipeline under `pipelines[]`, with its steps and the columns each one reads and adds. `pipelines[].source` is the `columns=` list for the read, and `source_complete` is false when a step reads a computed column name.
2. `xpd check <file> --format json` reports what is left of the old style, and the code is done when it reports 0 issues. `pandas/step-reads-later-column` and `pandas/step-joins-existing-column` report a step that runs out of order.
3. `xpd equiv old.py new.py` proves that a rewrite gives the same `result` as the code it replaces.

## Rules

- pandas/frame-column-write
- pandas/filter-ladder
- pandas/reassign-ladder
- pandas/nested-step-calls
- pandas/lambda-in-assign
- pandas/no-inplace
- pandas/read-parquet-all-columns
- pandas/step-reads-later-column
- pandas/step-joins-existing-column
