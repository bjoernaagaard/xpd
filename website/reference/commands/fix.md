Apply automatic safe or unsafe fixes to Python files.

## Examples

```python title="script.py"
import numpy as np


def check_all(x, y):
    return np.alltrue(x) and bool(y)
```

```console
$ uvx xpd@latest fix script.py --format json | jq -c '{fixed, remaining: (.issues | length)}'
{"fixed":1,"remaining":0}
```

## Exit status

Exits `0` when no `error` diagnostics remain, `1` when an `error` diagnostic remains after fixing, and `2` when `xpd` cannot read or process a target.
