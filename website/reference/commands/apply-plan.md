Atomically apply answered typed-hole fix plans via the rollback journal.

## Examples

```python title="merge.py"
import pandas as pd


def join_frames(a: pd.DataFrame, b: pd.DataFrame) -> pd.DataFrame:
    return pd.merge(a, b, on="k")
```

```console
$ uvx xpd@latest plan merge.py --format json | jq '{answers: [{plan_id: .plans[0].plan_id, file_sha256: .plans[0].file_sha256, params: .plans[0].candidates[0]}]}' | uvx xpd@latest apply-plan - merge.py --format json | jq -c '{applied}'
{"applied":1}
```

## Exit status

Exits `0` when all answered plans apply cleanly and `2` when an answer is invalid, stale, or fails rollback validation.
