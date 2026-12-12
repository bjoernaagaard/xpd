Extract typed-hole fix plans for domain-judgment findings without editing files.

## Examples

```python title="merge.py"
import pandas as pd


def join_frames(a: pd.DataFrame, b: pd.DataFrame) -> pd.DataFrame:
    return pd.merge(a, b, on="k")
```

```console
$ uvx xpd@latest plan merge.py --format json | jq -c '{total_plans, rule: .plans[0].rule}'
{"total_plans":1,"rule":"pandas/merge-without-validate"}
```

## Exit status

Exits `0` when plan extraction succeeds and `2` when `xpd` cannot run or read a target.
