# xpd: module-too-large
"""Style that xpd reports in any Python file, and the same code without it.

A line that xpd reports ends with a comment that names the rule.
"""

import logging
import os
import json
import time
import tomllib
import warnings
from collections import Counter, defaultdict, deque
from dataclasses import dataclass
from datetime import date, datetime
from functools import cache
from pathlib import *  # xpd: wildcard-import
from typing import Any, NamedTuple, NewType, TypeVar, cast
from unittest.mock import patch  # xpd: mock-import

import toml
import tomli  # xpd: toml-without-tomllib

import numpy as np
import orjson

__all__ = ["rows", "rows_with_loop"]

_LIMIT = 10  # xpd: module-private-name
LIMIT = 10
_ = LIMIT
_T = TypeVar("_T")

logging.basicConfig(level=logging.INFO)  # xpd: import-side-effect
REGION = os.environ.get("REGION", "eu")  # xpd: import-side-effect
NAMES = ["id"]
NAMES.append("name")
log = logging.getLogger(__name__)


def main() -> None:
    logging.basicConfig(level=os.environ.get("LOG_LEVEL", "INFO"))


def _prices(item: dict) -> dict:  # xpd: module-private-name
    return {"price": item["price"]}


@cache
def _cached() -> int:  # xpd: module-private-name
    return LIMIT


class _Row:  # xpd: module-private-name
    def _total(self) -> int:
        return 0


class Row:
    _count = 0

    def _total(self) -> int:
        _local = 1
        return _local


def prices(item: dict) -> dict:
    def _inner() -> dict:
        return {"price": item["price"]}

    return _inner()


def rows(items: list[dict]) -> dict:
    return {  # xpd: comprehension-merges-dicts, comprehension-multi-line
        item["id"]: {"name": item["name"], **prices(item)} for item in items
    }


def flat(item: dict) -> dict:
    return {
        "id": item["id"],
        **{f"tag_{name}": value for name, value in item["tags"].items()},  # xpd: unpacked-comprehension
    }


def merged(item: dict, extra: dict) -> dict:
    return {"id": item["id"], **extra}


def names(items: list[dict]) -> list[str]:
    return [item["name"] for item in items if item["name"]]


def rows_with_loop(items: list[dict]) -> dict:
    found = {}
    for item in items:
        row = {"name": item["name"]}
        row.update(prices(item))
        for name, value in item["tags"].items():
            row[f"tag_{name}"] = value
        found[item["id"]] = row
    return found


def flatten(lists: list[list[int]]) -> list[int]:
    return [x for xs in lists for x in xs]  # xpd: comprehension-two-fors


def flatten_with_loop(lists: list[list[int]]) -> list[int]:
    found = []
    for xs in lists:
        found.extend(xs)
    return found


def price(payload: dict[str, Any]) -> float:  # xpd: dict-str-any
    return cast(float, payload["price"])  # xpd: typing-cast


@dataclass(frozen=True, slots=True, kw_only=True)
class Record:  # xpd: record-without-namedtuple
    price: float


class Item(NamedTuple):
    price: float


def load(body: bytes) -> float:  # xpd: generic-verb-name
    return json.loads(body)["price"]  # xpd: json-without-type


def decode(body: bytes) -> Item:
    return Item(**json.loads(body))


def by_length(words: list[str]) -> dict[int, list[str]]:
    found: dict[int, list[str]] = {}
    for word in words:
        found.setdefault(len(word), []).append(word)  # xpd: setdefault-without-defaultdict
    return found


def by_length_with_defaultdict(words: list[str]) -> dict[int, list[str]]:
    found: defaultdict[int, list[str]] = defaultdict(list)
    for word in words:
        found[len(word)].append(word)
    return found


def add_word(found: dict[int, list[str]], word: str) -> None:
    found.setdefault(len(word), []).append(word)


def word_counts(words: list[str]) -> dict[str, int]:
    counts: dict[str, int] = {}
    for word in words:  # xpd: counting-loop-without-counter
        counts[word] = counts.get(word, 0) + 1
    return counts


def most_common_word(words: list[str]) -> str:
    return Counter(words).most_common(1)[0][0]


def length_counts(words: list[str]) -> dict[int, int]:
    counts: dict[int, int] = {}
    for word in words:
        counts[len(word)] = counts.get(len(word), 0) + 1
    return counts


def trading_day(text: str) -> date:
    return datetime.strptime(text, "%Y-%m-%d").date()  # xpd: strptime-without-fromisoformat


def trading_day_from_iso(text: str) -> date:
    return date.fromisoformat(text.strip())


def danish_day(text: str) -> date:
    return datetime.strptime(text, "%d-%m-%Y").date()


def timed(words: list[str]) -> float:
    start = time.time()
    word_counts(words)
    return time.time() - start  # xpd: elapsed-without-perf-counter


def timed_with_perf_counter(words: list[str]) -> float:
    start = time.perf_counter()
    word_counts(words)
    return time.perf_counter() - start


def age(modified: float) -> float:
    return time.time() - modified


def region(path: str) -> str:
    return toml.load(path)["region"]  # xpd: toml-without-tomllib


def region_with_tomllib(text: str) -> str:
    return tomllib.loads(text)["region"]


def region_as_toml(name: str) -> str:
    return toml.dumps({"region": name}) + tomli.__name__


def newest_first(events: list[str]) -> list[str]:
    found: list[str] = []
    for event in events:
        found.insert(0, event)  # xpd: front-insert-in-loop
    return found


def newest_first_with_reverse(events: list[str]) -> list[str]:
    found: list[str] = []
    for event in events:
        found.append(event)
    found.reverse()
    return found


def newest_first_with_deque(events: list[str]) -> deque[str]:
    found: deque[str] = deque()
    for event in events:
        found.appendleft(event)
    return found


def with_header(events: list[str], found: list[str]) -> list[str]:
    for event in events:
        found.insert(0, event)
    found.insert(0, "header")
    return found


def after_header(events: list[str]) -> list[str]:
    found = ["header"]
    for event in events:
        found.insert(0, event)
        found.insert(1, event)
    return found


def read_item(body: bytes) -> Item:
    return Item(**orjson.loads(body.decode("utf-8")))  # xpd: orjson-loads-decoded


def read_item_from_bytes(body: bytes) -> Item:
    return Item(**orjson.loads(body))


def read_latin_item(body: bytes) -> Item:
    return Item(**orjson.loads(body.decode("latin-1")))


def read_lenient_item(body: bytes) -> Item:
    return Item(**orjson.loads(body.decode("utf-8", errors="replace")))


def read_item_with_json(body: bytes) -> Item:
    return Item(**json.loads(body.decode()))


class Quote:
    __slots__ = ("symbol", "price")

    def __init__(self, symbol: str, price: float) -> None:
        self.symbol = symbol
        self.price = price


class SizedQuote(Quote):  # xpd: slotted-base-without-slots
    def __init__(self, symbol: str, price: float, size: int) -> None:
        super().__init__(symbol, price)
        self.size = size


class SizedQuoteWithSlots(Quote):
    __slots__ = ("size",)

    def __init__(self, symbol: str, price: float, size: int) -> None:
        super().__init__(symbol, price)
        self.size = size


class LabeledQuote(Quote):
    __slots__ = ()

    def label(self) -> str:
        return f"{self.symbol} {self.price}"


@dataclass(slots=True)
class TradedQuote(Quote):
    volume: int


class QuoteError(ValueError):
    pass


def spread(values: np.ndarray):
    return float(values.std())  # xpd: same-type-conversion


def spread_without_float(values: np.ndarray) -> float:
    return values.std()


def spread_for_ty(values: np.ndarray) -> float:
    return float(values.std())


def spread_typed_assignment(values: np.ndarray) -> float:
    width: float = float(values.std())
    return width


def ratio_for_ty(values: np.ndarray, denom: float) -> float:
    return float(values[0] / denom)


def ratio_typed_assignment(values: np.ndarray, denom: float) -> float:
    ratio: float = float(values[0] / denom)
    return ratio


def ratio_untyped(values: np.ndarray, denom: float):
    return float(values[0] / denom)  # xpd: same-type-conversion


def series_scalar_stats(values: Any) -> tuple[float, float, float]:
    sem_val = float(values.sem())
    skew_val = float(values.skew())
    kurt_val = float(values.kurt())
    return sem_val, skew_val, kurt_val


def by_column(values: np.ndarray) -> list[float]:
    return list(values.mean(axis=0))


def first_value(values: np.ndarray):
    return float(values[0])  # xpd: float-around-number


def first_value_for_ty(values: np.ndarray) -> float:
    return float(values[0])


def first_value_typed_assignment(values: np.ndarray) -> float:
    first: float = float(values[0])
    return first


def parsed(fields: list[str]) -> float:
    return float(fields[0])


def shape(values: np.ndarray, name: str, day: object):
    return (
        int(values.size),  # xpd: same-type-conversion
        str(f"{name}:{day}"),  # xpd: same-type-conversion
        bool(name.startswith("a")),  # xpd: same-type-conversion
        float(np.sqrt(values[0])),  # xpd: same-type-conversion
    )


def counts(values: np.ndarray) -> tuple[int, bool]:
    return int(values.argmax()), bool(values[0] < 1)


def decoded(body: bytes) -> Item:  # xpd: pass-through-function
    return decode(body)


def total(items: list[Item]) -> float:
    return sum(item.price for item in items)


def long_names(items: list[dict]) -> list[str]:
    return [  # xpd: comprehension-multi-line
        item["name"].strip().lower()
        for item in items
        if item["name"] and len(item["name"]) > LIMIT
    ]


def joined(items: list[dict], sep: str) -> str:
    return print([item["name"] for item in items], sep=sep)  # xpd: comprehension-among-arguments


def first(values: list[_T]) -> _T:
    with patch("os.getcwd"):
        return values[0]


def nested(items: list[dict]) -> list[str]:
    found = []
    found.append(
        "{name}:{price}".format(  # xpd: multi-line-call-argument
            name=items[0]["name"],
            price=items[0]["price"],
        )
    )
    return found


def flat_calls(items: list[dict]) -> list[str]:
    label = "{name}:{price}".format(name=items[0]["name"], price=items[0]["price"])
    return [label]


def require_column(columns: list[str], column: str) -> None:
    if column not in columns:
        raise KeyError(f"{column}: missing from the frame")  # xpd: error-message-prefix


def require_column_named(columns: list[str], column: str) -> None:
    if column not in columns:
        raise KeyError(f"Column missing from the frame: {column}")


UserId = NewType("UserId", str)
OrgId = NewType("OrgId", str)


def transfer_owner(user_id: str, org_id: str = "") -> None:  # xpd: id-without-newtype
    log.info("Transfer owner %s to org %s", user_id, org_id)


def transfer_owner_typed(user_id: UserId, org_id: OrgId) -> None:
    log.info("Transfer owner %s to org %s", user_id, org_id)


def load_orders_csv(path: str) -> str:
    warnings.warn("Use load_orders_parquet", DeprecationWarning, stacklevel=2)  # xpd: deprecated-without-decorator
    return path


@warnings.deprecated("Use load_orders_parquet")
def load_orders_tsv(path: str) -> str:
    return path


def load_orders(path: str, sep: str | None = None) -> str:
    if sep is not None:
        warnings.warn("The sep argument is ignored", DeprecationWarning, stacklevel=2)
    return path


def clean(text: str) -> str:  # xpd: generic-verb-name
    return " ".join(text.split())


def clean_title(text: str) -> str:
    return " ".join(text.split())


EVENT_NAMES = {("pr", "merged"): "github.pr.merged", ("pr", "closed"): "github.pr.closed"}


def event_name(entity: str, action: str) -> str:
    return f"github.{entity}.{action}"  # xpd: interpolated-key


def event_name_whole(entity: str, action: str) -> str:
    return EVENT_NAMES[entity, action]


def loader_of(module: object, kind: str) -> object:
    return getattr(module, f"load_{kind}")  # xpd: interpolated-key


def column_of(zone: str) -> str:
    return f"{zone}_mw"


def fetch_orders(*args: object, **kwargs: object) -> str:  # xpd: pass-through-function
    return load_orders(*args, **kwargs)


def load_orders_for(file_path: str) -> str:  # xpd: pass-through-function
    return load_orders(path=file_path)


@warnings.deprecated("Use load_orders")
def old_load_orders(path: str) -> str:  # xpd: pass-through-function
    return load_orders(path)


def load_tab_orders(path: str) -> str:
    return load_orders(path, sep="\t")


class OrderService:
    def __init__(self, rate: float) -> None:
        self.rate = rate
        self._secret = rate

    def fetch_rate(self) -> float:
        return self.rate

    def get_rate(self) -> float:  # xpd: pass-through-function
        return self.fetch_rate()

    def __len__(self) -> int:
        return int(self.rate)

    @property  # xpd: symbol-alias
    def price_rate(self) -> float:
        return self.rate

    @property
    def secret_rate(self) -> float:
        return self._secret


def default_service() -> OrderService:
    return OrderService(1.0)


MAX_LIMIT = LIMIT
LegacyService = OrderService  # xpd: symbol-alias
fetch_orders_alias = load_orders  # xpd: symbol-alias
type OldService = OrderService  # xpd: symbol-alias
type ServicePair = tuple[OrderService, OrderService]


class LegacyOrderService(OrderService):  # xpd: symbol-alias
    pass


class OrderMissingError(Exception):
    pass


def alias_import_examples() -> tuple[object, object, object]:
    from pathlib import Path as FilePath  # xpd: import-alias
    from pathlib import PurePath as PurePath  # xpd: import-alias
    import json as json_lib  # xpd: import-alias

    return FilePath, PurePath, json_lib


def fallback_import_bad() -> object:
    try:  # xpd: import-fallback
        import tomllib as reader_mod  # xpd: import-alias
    except ImportError:
        import tomli as reader_mod  # xpd: import-alias
    return reader_mod


def fallback_import_guard() -> object:
    try:
        import tomllib
    except ImportError as error:
        raise ImportError("Install Python 3.11+ for tomllib") from error
    return tomllib


def read_customer_key(payload: dict[str, str]) -> str | None:
    return payload.get("customer_id") or payload.get("cust_id")  # xpd: dual-key-fallback


def read_layered_host(overrides: dict[str, str], defaults: dict[str, str]) -> str | None:
    return overrides.get("host") or defaults.get("host")


def read_customer_attr(record: object) -> object:
    return getattr(record, "customer_id", getattr(record, "cust_id", None))  # xpd: dual-key-fallback


def read_customer_attr_or(record: object) -> object:
    return getattr(record, "customer_id", None) or getattr(record, "cust_id", None)  # xpd: dual-key-fallback


def __getattr__(name: str) -> object:  # xpd: getattr-shim
    if name == "LegacyOrder":
        return OrderService
    raise AttributeError(name)


class ProxyClient:
    def __init__(self, inner: OrderService) -> None:
        self._inner = inner

    def __getattr__(self, name: str) -> object:  # xpd: getattr-shim
        return getattr(self._inner, name)


class ValidatedClient:
    def __getattr__(self, name: str) -> object:
        if name.startswith("legacy_"):
            raise AttributeError(name)
        return name


def load_with_alias(path: str | None = None, *, old_path: str | None = None, **kwargs: str) -> str:
    path = path or old_path  # xpd: parameter-alias
    path = path if path is not None else old_path  # xpd: parameter-alias
    if path is None:  # xpd: parameter-alias
        path = old_path
    path = path or kwargs.pop("legacy_path", "")  # xpd: parameter-alias
    extra = kwargs.pop("new_k", None) or kwargs.pop("old_k", "")  # xpd: parameter-alias
    timeout = kwargs.pop("timeout", "30")
    return f"{path}:{extra}:{timeout}"


def compute_with_fallback(path: str) -> str:
    try:  # xpd: fallback-on-exception
        return load_orders(path)
    except Exception:
        return load_orders_tsv(path)


def compute_with_logged_error(path: str) -> str:
    try:
        return load_orders(path)
    except Exception as error:
        log.warning("Failed to load orders: %s", error)
        return load_orders_tsv(path)


def read_invoice_coerced(path: str | Path) -> str:
    if isinstance(path, str):
        path = Path(path)  # xpd: defensive-type-coercion
    return path.name


def read_invoice_ternary_coerced(path: str | Path) -> str:
    path = Path(path) if isinstance(path, str) else path  # xpd: defensive-type-coercion
    return path.name


def format_value_dispatch(value: int | str) -> str:
    if isinstance(value, int):
        return str(value)
    return value.strip()


def read_stat_with_hasattr(result: object) -> object:
    return result.tstats if hasattr(result, "tstats") else result.tvalues  # xpd: hasattr-probe


def close_if_hasattr(client: object) -> None:
    if hasattr(client, "close"):  # xpd: hasattr-probe
        client.close()
