use super::{apply_one, check, file, only, plans, project, read, rows};
use serde_json::Value;
use serde_json::json;

const HELPER: &str = "untangle/single-use-helper";
const FORWARDER: &str = "untangle/dual-surface-forwarder";
const CONFIG: &str = "[project]\nname = \"shallow\"\nversion = \"0.1.0\"\n";

/// `(file, line, symbol)` of each issue of `rule`, sorted.
fn hits(data: &Value, rule: &str) -> Vec<(String, u64, String)> {
    let name = rule.split_once('/').unwrap().1;
    let mut hits: Vec<_> = rows(data, "issues")
        .iter()
        .filter(|issue| issue["rule"] == name)
        .map(|issue| {
            let message = issue["message"].as_str().unwrap();
            let symbol = message.split('`').nth(1).unwrap_or_default().to_owned();
            (
                file(issue).to_owned(),
                issue["line"].as_u64().unwrap(),
                symbol,
            )
        })
        .collect();
    hits.sort();
    hits
}

#[test]
fn single_use_helper_reports_only_shallow_unexported_single_callers() {
    let dir = project(
        CONFIG,
        &[
            (
                "pricing.py",
                r#"import functools

from helpers import shared_offset

__all__ = ["apply_all", "exported_once", "settle", "total"]


def ramp(levels: list[float], step: float) -> list[float]:
    """Shift each level by its rank."""
    shifted = [level + step * index for index, level in enumerate(levels)]
    return shifted


def settle(levels: list[float], step: float) -> float:
    return sum(ramp(levels, step))


def double(value: float) -> float:
    return value * 2


def apply_all(values: list[float]) -> list[float]:
    return list(map(double, values))


@functools.lru_cache
def cached_scale(value: int) -> int:
    return value * 3


def countdown(value: int) -> int:
    if value <= 0:
        return 0
    return countdown(value - 1)


def twice_used(value: int) -> int:
    return value + 1


def deep(value: int) -> int:
    first = value + 1
    second = first + 1
    third = second + 1
    fourth = third + 1
    fifth = fourth + 1
    return fifth


def tested(value: int) -> int:
    return value - 1


def counted(value: int):
    yield value


def exported_once(value: int) -> int:
    return value * 5


def total(value: int) -> int:
    parts = [cached_scale(value), countdown(value), twice_used(value), twice_used(1)]
    parts += [deep(value), tested(value), shared_offset(value), *counted(value)]
    return sum(parts) + exported_once(value)
"#,
            ),
            (
                "helpers.py",
                r"def shared_offset(value: int) -> int:
    return value + 7
",
            ),
            (
                "tests/test_pricing.py",
                r"from pricing import tested


def test_tested() -> None:
    assert tested(2) == 1
",
            ),
        ],
    );
    let root = dir.path();
    let data = check(root, &[".", "--rule", HELPER]);
    assert_eq!(
        hits(&data, HELPER),
        [("pricing.py".to_owned(), 15, "ramp".to_owned())]
    );
    let data = plans(root, ".", HELPER);
    let plan = only(&data, "plans");
    assert_eq!(plan["kind"], "replace-node");
    let inlined = "return sum(level + step * index for index, level in enumerate(levels))";
    assert!(apply_one(
        root,
        ".",
        HELPER,
        plan,
        &json!({"replacement": inlined})
    ));
    assert!(read(root, "pricing.py").contains(&format!("    {inlined}\n")));
    let data = check(
        root,
        &[".", "--rule", HELPER, "--rule", "untangle/unreferenced"],
    );
    assert!(hits(&data, HELPER).is_empty());
    assert_eq!(
        hits(&data, "untangle/unreferenced")
            .into_iter()
            .map(|(file, line, _)| (file, line))
            .collect::<Vec<_>>(),
        [("pricing.py".to_owned(), 8)]
    );
}

#[test]
fn dual_surface_forwarder_reports_both_directions_and_skips_added_work() {
    let dir = project(
        CONFIG,
        &[
            (
                "ladder.py",
                r#"from quotes import imported_bids

__all__ = [
    "Ladder",
    "Stateful",
    "build_and_bid",
    "build_then_bid",
    "imported_bids",
    "ladder_bids",
    "validated_build",
]


class BaseEstimator:
    pass


def ladder_bids(prices: list[float], step: float) -> list[float]:
    return [price - step for price in prices]


class Ladder(BaseEstimator):
    def __init__(self, step: float = 1.0) -> None:
        self.step = step

    def bids(self, prices: list[float]) -> list[float]:
        """Bid one step below each price."""
        return ladder_bids(prices, step=self.step)

    def checked(self, prices: list[float]) -> list[float]:
        if not prices:
            raise ValueError("empty")
        return ladder_bids(prices, self.step)

    def scaled(self, prices: list[float]) -> list[float]:
        return ladder_bids([2 * price for price in prices], self.step)

    def _private(self, prices: list[float]) -> list[float]:
        return ladder_bids(prices, self.step)

    @property
    def empty(self) -> list[float]:
        return ladder_bids([], self.step)

    def quoted(self, prices: list[float]) -> list[float]:
        return imported_bids(prices, self.step)


class Stateful:
    def __init__(self) -> None:
        self.calls = 0

    def bids(self, prices: list[float]) -> list[float]:
        self.calls += 1
        return ladder_bids(prices, 1.0)


def hidden_bids(prices: list[float]) -> list[float]:
    return prices


class Hidden:
    def bids(self, prices: list[float]) -> list[float]:
        return hidden_bids(prices)


def build_and_bid(prices: list[float], step: float = 1.0) -> list[float]:
    return Ladder(step).bids(prices)


def build_then_bid(prices: list[float]) -> list[float]:
    ladder = Ladder(step=0.5)
    return ladder.bids(prices)


def validated_build(prices: list[float], step: float) -> list[float]:
    return Ladder(abs(step)).bids(prices)
"#,
            ),
            (
                "quotes.py",
                r"def imported_bids(prices: list[float], step: float) -> list[float]:
    return [price + step for price in prices]
",
            ),
        ],
    );
    let data = check(dir.path(), &[".", "--rule", FORWARDER]);
    let ladder = |line: u64, symbol: &str| ("ladder.py".to_owned(), line, symbol.to_owned());
    assert_eq!(
        hits(&data, FORWARDER),
        [
            ladder(26, "Ladder.bids"),
            ladder(67, "build_and_bid"),
            ladder(71, "build_then_bid"),
        ]
    );
    for issue in rows(&data, "issues") {
        assert_eq!(issue["severity"], "warning");
        assert_eq!(issue["fix_plan"], "replace-node");
    }
}
