use super::{
    DUPLICATE, MOCK, REEXPORT, RENAME, WRAPPER, XPD, advisory, apply_one, behavior, check, file,
    json, only, plans, project, python, read, report, rows, write,
};
use std::path::Path;
use std::process::Command;

#[test]
fn single_use_wrapper_proven_redirect_and_consent() {
    let dir = project(
        r#"[project]
name = "wrapperpos"
version = "0.1.0"
"#,
        &[(
            "billing.py",
            r"__all__ = ['checkout']


def price(amount: float, currency: str = 'EUR') -> tuple[float, str]:
    return (round(amount * 1.1, 2), currency)


def quote(amount: float) -> tuple[float, str]:
    return price(amount, currency='USD')


def checkout(amount: float) -> tuple[float, str]:
    total, unit = quote(amount)
    return (total, unit)
",
        )],
    );
    let root = dir.path();
    let expr = "import billing; assert billing.checkout(100.0) == (110.0, 'USD')";
    behavior(root, expr);
    let data = check(root, &[".", "--rule", WRAPPER]);
    let issue = only(&data, "issues");
    assert_eq!(issue["fix"], "unsafe");
    assert!(issue["fix_plan"].is_null());
    let args = [".", "--fix", "--unsafe-fixes"];
    let data = check(root, &args);
    let after = read(root, "billing.py");
    assert!(
        after
            .split_once("def checkout")
            .unwrap()
            .1
            .contains("total, unit = price(amount, currency='USD')")
    );
    assert!(after.contains("def quote("));
    let issues = rows(&data, "issues");
    assert!(issues.iter().all(|i| i["rule"] != "single-use-wrapper"));
    let mut unref = issues.iter().filter(|i| i["rule"] == "unreferenced");
    advisory(unref.next().unwrap(), "delete-unreferenced-def");
    assert!(unref.next().is_none());
    assert_eq!(check(root, &args)["fixed"], 0);
    assert_eq!(read(root, "billing.py"), after);
    behavior(root, expr);
    let rule = "untangle/unreferenced";
    let data = plans(root, ".", rule);
    let plan = only(&data, "plans");
    for consent in [false, true] {
        assert_eq!(
            apply_one(root, ".", rule, plan, &json!({"confirm_delete": consent})),
            consent
        );
        assert_eq!(read(root, "billing.py").contains("def quote("), !consent);
    }
    behavior(root, expr);
}

#[test]
fn single_use_wrapper_negative_boundaries() {
    for (name, source, expr) in [
        (
            "reordered_side_effects",
            r"events: list[str] = []


def first() -> int:
    events.append('first')
    return 1


def second() -> int:
    events.append('second')
    return 2


def target(b: int, a: int, tag: str = 'x') -> tuple[int, int, str]:
    return (b, a, tag)


def wrap_reordered(a: int, b: int) -> tuple[int, int, str]:
    return target(b, a, tag='ok')


def run() -> tuple[tuple[int, int, str], list[str]]:
    events.clear()
    res = wrap_reordered(first(), second())
    return res, list(events)
",
            "import mod; assert mod.run() == ((2, 1, 'ok'), ['first', 'second'])",
        ),
        (
            "repeated_side_effects",
            r"calls: list[int] = []


def tick() -> int:
    calls.append(1)
    return len(calls)


def pair(left: int, right: int) -> tuple[int, int]:
    return (left, right)


def wrap_repeated(x: int) -> tuple[int, int]:
    return pair(x, x)


def run() -> tuple[tuple[int, int], int]:
    calls.clear()
    return wrap_repeated(tick()), len(calls)
",
            "import mod; assert mod.run() == ((1, 1), 1)",
        ),
        (
            "default_parameter",
            r"def price(amount: int, currency: str = 'EUR') -> tuple[int, str]:
    return (amount, currency)


def wrap_default(amount: int = 10) -> tuple[int, str]:
    return price(amount, currency='USD')


def run() -> tuple[int, str]:
    return wrap_default()
",
            "import mod; assert mod.run() == (10, 'USD')",
        ),
        (
            "non_literal_addition",
            r"def current_currency() -> str:
    return 'USD'


def price(amount: int, currency: str = 'EUR') -> tuple[int, str]:
    return (amount, currency)


def wrap_dynamic(amount: int) -> tuple[int, str]:
    return price(amount, currency=current_currency())


def run() -> tuple[int, str]:
    return wrap_dynamic(5)
",
            "import mod; assert mod.run() == (5, 'USD')",
        ),
        (
            "shadowed_target_at_caller",
            r"def price(amount: int, currency: str = 'EUR') -> tuple[int, str]:
    return (amount, currency)


def wrap_shadow(amount: int) -> tuple[int, str]:
    return price(amount, currency='USD')


def run() -> tuple[int, str]:
    price = lambda v, currency='': (0, currency)
    _ = price(1)
    return wrap_shadow(5)
",
            "import mod; assert mod.run() == (5, 'USD')",
        ),
        (
            "async_wrapper",
            r"import asyncio


async def fetch(item: int, mode: str = 'slow') -> tuple[int, str]:
    return (item, mode)


async def wrap_async(item: int) -> tuple[int, str]:
    return await fetch(item, mode='fast')


def run() -> tuple[int, str]:
    return asyncio.run(wrap_async(7))
",
            "import mod; assert mod.run() == (7, 'fast')",
        ),
    ] {
        let dir = project(
            r#"[project]
name = "wrapperneg"
version = "0.1.0"
"#,
            &[("mod.py", source)],
        );
        let root = dir.path();
        for item in rows(&check(root, &[".", "--rule", WRAPPER]), "issues") {
            advisory(item, "refactor-brief");
        }
        check(root, &[".", "--rule", WRAPPER, "--fix", "--unsafe-fixes"]);
        assert_eq!(read(root, "mod.py"), source, "{name}");
        behavior(root, expr);
    }
}

#[test]
fn duplicate_distinct_globals_stays_advisory() {
    let body = r"def compute_invoice(items: list[dict[str, float]], discount: float, cap: float) -> dict[str, float]:
    subtotal = 0.0
    peak = 0.0
    count = 0
    for entry in items:
        if entry['quantity'] <= 0:
            continue
        line_total = entry['price'] * entry['quantity']
        if line_total > cap:
            line_total = cap
        if line_total > peak:
            peak = line_total
        subtotal += line_total
        count += 1
    net = max(0.0, subtotal - discount)
    tax = round(net * RATE, 2)
    return {'net': round(net, 2), 'tax': tax, 'peak': round(peak, 2), 'count': float(count)}
";
    let us = format!("RATE = 0.08\n\n\n{body}");
    let eu = format!("RATE = 0.20\n\n\n{body}");
    let dir = project(
        r#"[project]
name = "dupglobals"
version = "0.1.0"
"#,
        &[("us_tax.py", &us), ("eu_tax.py", &eu)],
    );
    let root = dir.path();
    let expr = r"import us_tax, eu_tax
rows = [{'price': 50.0, 'quantity': 2.0}]
assert us_tax.compute_invoice(rows, 0.0, 500.0)['tax'] == 8.0
assert eu_tax.compute_invoice(rows, 0.0, 500.0)['tax'] == 20.0
";
    behavior(root, expr);
    let data = check(root, &[".", "--rule", DUPLICATE, "--fix", "--unsafe-fixes"]);
    assert_eq!(data["fixed"], 0);
    for item in rows(&data, "issues") {
        advisory(item, "refactor-brief");
    }
    assert_eq!(read(root, "us_tax.py"), us);
    assert_eq!(read(root, "eu_tax.py"), eu);
    behavior(root, expr);
}

#[test]
fn mock_return_echo_and_mutation_proof() {
    let target = "tests/test_pricing.py";
    let dir = project(
        r#"[project]
name = "mockecho"
version = "0.1.0"
"#,
        &[
            (
                "pricing.py",
                r"def apply_discount(amount: int) -> int:
    return int(amount * 0.8)


def checkout_with_fee(pricer, amount: int) -> int:
    return int(pricer(amount)) + 10
",
            ),
            (
                target,
                r"from unittest.mock import Mock, patch
from pricing import apply_discount, checkout_with_fee


def test_price_mock_echo() -> None:
    price = Mock(return_value=80)
    assert price(100) == 80


def test_real_consumer_uses_mock() -> None:
    price = Mock(return_value=80)
    assert checkout_with_fee(price, 100) == 90
    price.assert_called_once_with(100)


def test_mock_reassigned() -> None:
    price = Mock(return_value=80)
    price = apply_discount
    assert price(100) == 80


def test_mock_side_effect() -> None:
    price = Mock(return_value=80, side_effect=lambda x: int(x * 0.8))
    assert price(100) == 80


def test_mock_alias_escape() -> None:
    price = Mock(return_value=80)
    alias = price
    assert alias(100) == 80


def test_mock_wraps() -> None:
    price = Mock(wraps=apply_discount, return_value=80)
    assert price(100) == 80


def test_mock_patch_context() -> None:
    with patch('pricing.apply_discount', return_value=80) as patched:
        assert patched(100) == 80


def test_mock_different_literal() -> None:
    price = Mock(return_value=80)
    assert price(100) != 90
",
            ),
        ],
    );
    let root = dir.path();
    let args = [target, "--rule", MOCK];
    let data = check(root, &args);
    let issue = only(&data, "issues");
    assert_eq!(issue["line"], 5);
    advisory(issue, "replace-node");
    let data = plans(root, target, MOCK);
    let plan = only(&data, "plans");
    assert_eq!(plan["candidates"], json!([]));
    assert!(rows(plan, "holes")[0]["default"].is_null());
    assert!(apply_one(
        root,
        target,
        MOCK,
        plan,
        &json!({"replacement": r"def test_price_mock_echo() -> None:
    assert apply_discount(100) == 80"})
    ));
    assert!(rows(&check(root, &args), "issues").is_empty());
    assert!(rows(&plans(root, target, MOCK), "plans").is_empty());
    let expr = "import tests.test_pricing as t; t.test_price_mock_echo()";
    behavior(root, expr);
    write(
        root,
        "pricing.py",
        r"def apply_discount(amount: int) -> int:
    return int(amount * 0.9)


def checkout_with_fee(pricer, amount: int) -> int:
    return int(pricer(amount)) + 10
",
    );
    let out = python(root, expr);
    assert!(
        !out.status.success() && String::from_utf8_lossy(&out.stderr).contains("AssertionError"),
        "{out:?}"
    );
}

#[test]
fn behavioral_review_replay_preserved() {
    let target = "tests/test_replay.py";
    let dir = project(
        r#"[project]
name = "replaydemo"
version = "0.1.0"
"#,
        &[(
            target,
            r"def compute_total(amount: int) -> int:
    return int(amount * 0.8)


def normalize_label(text: str) -> str:
    return ' '.join(text.split())


def test_replay_and_boundary() -> None:
    assert compute_total(100) == compute_total(100)
    assert normalize_label(normalize_label('  a  ')) == normalize_label('  a  ')
    assert compute_total(100) == 80
",
        )],
    );
    let data = check(dir.path(), &[target]);
    assert!(rows(&data, "issues").is_empty(), "{data}");
}

#[test]
fn generic_name_workspace_ambiguity_and_rename() {
    let dir = project(
        r#"[project]
name = "namedemo"
version = "0.1.0"
"#,
        &[
            (
                "pkg/__init__.py",
                r"from .orders import load

__all__ = ['load']
",
            ),
            (
                "pkg/orders.py",
                r"__all__ = ['load']


def load(raw: str) -> str:
    return f'order:{raw}'
",
            ),
            (
                "pkg/prices.py",
                r"__all__ = ['load', 'existing_target']


def load(raw: str) -> str:
    return f'price:{raw}'


def existing_target(raw: str) -> str:
    return raw
",
            ),
            (
                "pkg/consumer.py",
                r"from pkg.orders import load


def read_order_payload(raw: str) -> str:
    return load(raw)


def shadowed_local() -> int:
    load = 99
    return load + 1
",
            ),
            (
                "pkg/aliased_consumer.py",
                r"from pkg.orders import load as read_orders


def run_alias(raw: str) -> str:
    return read_orders(raw)
",
            ),
            (
                "pkg/attr_consumer.py",
                r"import pkg.orders
import pkg.prices


def run_attrs(raw: str) -> tuple[str, str]:
    return (pkg.orders.load(raw), pkg.prices.load(raw))
",
            ),
            (
                "pkg/facade_consumer.py",
                r"from pkg import load


def run_facade(raw: str) -> str:
    return load(raw)
",
            ),
        ],
    );
    let root = dir.path();
    let expr = r"from pkg import consumer, aliased_consumer, attr_consumer, facade_consumer
assert consumer.read_order_payload('x') == 'order:x'
assert consumer.shadowed_local() == 100
assert aliased_consumer.run_alias('x') == 'order:x'
assert attr_consumer.run_attrs('x') == ('order:x', 'price:x')
assert facade_consumer.run_facade('x') == 'order:x'
";
    behavior(root, expr);
    let data = check(root, &[".", "--rule", RENAME]);
    let mut orders = rows(&data, "issues")
        .iter()
        .filter(|i| file(i) == "pkg/orders.py");
    let related = rows(orders.next().unwrap(), "related")
        .iter()
        .map(file)
        .collect::<Vec<_>>();
    assert!(orders.next().is_none());
    assert!(related.contains(&"pkg/prices.py") && !related.contains(&"pkg/__init__.py"));
    let data = plans(root, ".", RENAME);
    let mut orders = rows(&data, "plans")
        .iter()
        .filter(|p| file(p) == "pkg/orders.py");
    let plan = orders.next().unwrap();
    assert!(orders.next().is_none());
    assert_eq!(plan["candidates"], json!([]));
    let evidence = &plan["evidence"];
    assert!(rows(evidence, "suggested_names").contains(&json!("load_orders")));
    let collisions = rows(evidence, "colliding_definitions")
        .iter()
        .map(file)
        .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(collisions, ["pkg/prices.py"].into());
    assert!(!apply_one(
        root,
        ".",
        RENAME,
        plan,
        &json!({"new_name": "existing_target"})
    ));
    let params = json!({"new_name": "load_orders"});
    assert!(apply_one(root, ".", RENAME, plan, &params));
    for (name, a, b) in [
        ("orders", "def load_orders(", "'load_orders'"),
        (
            "__init__",
            "from .orders import load_orders",
            "'load_orders'",
        ),
        (
            "consumer",
            "return load_orders(raw)",
            r"load = 99
    return load + 1",
        ),
        (
            "aliased_consumer",
            "from pkg.orders import load_orders as read_orders",
            "return read_orders(raw)",
        ),
        (
            "attr_consumer",
            "pkg.orders.load_orders(raw)",
            "pkg.prices.load(raw)",
        ),
        (
            "facade_consumer",
            "from pkg import load_orders",
            "return load_orders(raw)",
        ),
    ] {
        let text = read(root, &format!("pkg/{name}.py"));
        assert!(text.contains(a) && text.contains(b), "{name}: {text}");
    }
    assert!(read(root, "pkg/prices.py").contains("def load("));
    behavior(root, expr);
    assert!(rows(&check(root, &["pkg/orders.py", "--rule", RENAME]), "issues").is_empty());
    let star = project(
        r#"[project]
name = "stardemo"
version = "0.1.0"
"#,
        &[
            (
                "orders.py",
                r"def load(raw: str) -> str:
    return raw
",
            ),
            (
                "star_caller.py",
                r"from orders import *


def run(raw: str) -> str:
    return load(raw)
",
            ),
        ],
    );
    let data = plans(star.path(), ".", RENAME);
    if let [plan] = rows(&data, "plans") {
        assert!(!apply_one(star.path(), ".", RENAME, plan, &params));
    }
}

#[test]
fn public_reexport_import_plan_vs_private_state() {
    let app = r"from pkg._internal import compute_total
from pkg._internal import _secret_only


def run(items: list[int]) -> int:
    return compute_total(items) + _secret_only(1)
";
    let dir = project(
        r#"[project]
name = "reexportdemo"
version = "0.1.0"
"#,
        &[
            (
                "pkg/_internal.py",
                r"def compute_total(items: list[int]) -> int:
    return sum(items)


def _secret_only(value: int) -> int:
    return value + 1
",
            ),
            (
                "pkg/_cycle_peer.py",
                r"from ._internal import compute_total


def peer_total(items: list[int]) -> int:
    return compute_total(items)
",
            ),
            (
                "pkg/__init__.py",
                r"from ._cycle_peer import peer_total
from ._internal import compute_total

__all__ = ['compute_total', 'peer_total']
",
            ),
            ("app.py", app),
            (
                "tests/test_cart.py",
                r"class Cart:
    def __init__(self) -> None:
        self._items: list[int] = []


def test_cart_private_state() -> None:
    cart = Cart()
    assert cart._items == []
",
            ),
        ],
    );
    let root = dir.path();
    let expr = "import app; assert app.run([10, 20]) == 32";
    behavior(root, expr);
    let args = [".", "--rule", REEXPORT];
    let data = check(root, &args);
    let issue = only(&data, "issues");
    assert_eq!(file(issue), "app.py");
    assert_eq!(issue["line"], 1);
    advisory(issue, "replace-node");
    let fixed = check(root, &[".", "--rule", REEXPORT, "--fix", "--unsafe-fixes"]);
    assert_eq!(fixed["fixed"], 0);
    assert_eq!(read(root, "app.py"), app);
    let data = plans(root, ".", REEXPORT);
    let plan = only(&data, "plans");
    let candidate = &rows(plan, "candidates")[0];
    assert_eq!(candidate["replacement"], "from pkg import compute_total");
    assert!(apply_one(root, ".", REEXPORT, plan, candidate));
    let after = read(root, "app.py");
    assert!(
        after.contains("from pkg import compute_total")
            && after.contains("from pkg._internal import _secret_only")
    );
    assert!(rows(&check(root, &args), "issues").is_empty());
    assert!(rows(&plans(root, ".", REEXPORT), "plans").is_empty());
    behavior(root, expr);
}

#[test]
fn verify_fixes_all_candidates_and_workspace_replay() {
    let xtask = Path::new(XPD).parent().unwrap().join("examples/xtask");
    assert!(xtask.is_file(), "run cargo build --example xtask");
    let dir = project(
        r#"[project]
name = "vfixdemo"
version = "0.1.0"
"#,
        &[
            (
                "pkg/_internal.py",
                r"def compute_total(items: list[int]) -> int:
    return sum(items)
",
            ),
            (
                "pkg/__init__.py",
                r"from ._internal import compute_total

__all__ = ['compute_total']
",
            ),
            (
                "merge_sample.py",
                r"import pandas as pd
from pkg._internal import compute_total


def join_frames(left: pd.DataFrame, right: pd.DataFrame) -> pd.DataFrame:
    _ = compute_total([1, 2])
    return pd.merge(left, right, on='k')
",
            ),
        ],
    );
    let data = report(
        Command::new(xtask)
            .current_dir(dir.path())
            .env("XPD_NO_CACHE", "1")
            .args(["verify-fixes", ".", "--unsafe-fixes", "--verify-plans"]),
        &[0],
    );
    assert!(rows(&data, "failures").is_empty(), "{data}");
    assert!(data["plans_verified"].as_u64().unwrap() >= 4, "{data}");
    assert!(
        data["workspace_plans_verified"].as_u64().unwrap() >= 1,
        "{data}"
    );
}
