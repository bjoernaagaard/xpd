Use a `NamedTuple` for a small frozen dataclass or attrs class when its fields also make sense as a tuple.

```diff lang="python"
-from dataclasses import dataclass
+from typing import NamedTuple
 
 
-@dataclass(frozen=True, slots=True)
-class Order:
+class Order(NamedTuple):
     price: float
     quantity: int = 1
```

## What the rule reports

The rule looks for frozen dataclasses and frozen attrs classes with one to four annotated
fields. It counts only fields declared directly on the class. You can use `slots=True` and
spell out defaults such as `eq=True`.

Keep the original class if it needs any of the following.

* Options such as `eq=False`, `kw_only=True`, `order=True`, `repr=False`, `match_args=False`,
  `unsafe_hash=True`, or `weakref_slot=True`. A `NamedTuple` cannot preserve those settings.
* A field name that starts with an underscore. Python rejects it when it creates the tuple.
* A base class, type parameters, `ClassVar`, `InitVar`, `KW_ONLY`, a field helper such as
  `field()` or `attr.ib()`, or a method such as `__post_init__` or `__attrs_post_init__`.
* An array, a data frame, a series, a list, a dictionary, or a set. Tuple comparisons can
  fail for arrays, and tuples with mutable containers cannot be hashed.

The rule checks the names in annotations, including quoted types and types inside other
types, such as `Optional[list[float]]`. It cannot tell what a custom type alias means.

## How to fix it

Run `xpd check --fix --unsafe-fixes` for a class that contains only fields and an optional
docstring. For a class with methods, use `xpd check --plan` or the MCP tool `fix_plan` to
review the change.

A `NamedTuple` comes from the standard library, holds the same fields, cannot be changed, and
keeps methods, class methods and properties. A JP Hutchins
[measurement](https://www.crumpledpaper.tech/2026-06-21-python-struct-profiling/) on one machine
found that Python defined a `NamedTuple` in 76.2 microseconds and a frozen dataclass in 373.4,
and built an instance in 138 nanoseconds and 224. An instance takes 88 bytes, and an instance
of a dataclass with slots takes 64. The table gives the `NamedTuple` name for each part of a
dataclass.

| dataclass | `NamedTuple` |
| --- | --- |
| `@dataclass(frozen=True, slots=True)` | `class Order(NamedTuple)` |
| `dataclasses.replace(order, price=3.0)` | `order._replace(price=3.0)` |
| `dataclasses.asdict(order)` | `order._asdict()` |
| `dataclasses.fields(Order)` | `Order._fields` |
| `Order(*row)` for a row from a file | `Order._make(row)` |

A `NamedTuple` is also a tuple. It iterates over its fields, has a length, unpacks, and is
equal to a plain tuple with the same values. Check each place that tests a record with
`isinstance(value, tuple)`, formats it with `%`, or passes a list of records to
`np.asarray`, which turns the fields into columns.
