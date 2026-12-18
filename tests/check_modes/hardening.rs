use super::{
    MOCK, REEXPORT, RENAME, WRAPPER, advisory, apply_one, behavior, check, file, json, only, plans,
    project, read, rows, write,
};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const CONFIG: &str = r#"[project]
name = "wf71"
version = "0.1.0"
"#;

fn snapshot(root: &Path) -> BTreeMap<PathBuf, String> {
    ignore::WalkBuilder::new(root)
        .standard_filters(false)
        .build()
        .map(Result::unwrap)
        .filter(|e| e.path().is_file() && e.path().extension().is_some_and(|x| x == "py"))
        .map(|e| {
            (
                e.path().strip_prefix(root).unwrap().to_owned(),
                std::fs::read_to_string(e.path()).unwrap(),
            )
        })
        .collect()
}

#[test]
fn wrapper_evaluation_order_and_scope() {
    for (name, files, expr) in [
        (
            "attribute_callee_rebound_by_argument",
            &[(
                "billing.py",
                r"__all__ = ['checkout']


class Rates:
    def price(self, amount: int, currency: str) -> int:
        return amount


rates = Rates()


def quote(amount: int) -> int:
    return rates.price(amount, currency='USD')


def update() -> int:
    rates.price = lambda amount, currency: amount + 1
    return 100


def checkout() -> int:
    total = quote(update())
    return total
",
            )][..],
            "import billing; assert billing.checkout() == 101",
        ),
        (
            "call_argument_rebinds_target",
            &[(
                "mod.py",
                r"import sys


def price(amount: int, currency: str = 'EUR') -> tuple[int, str]:
    return (amount, currency)


def quote(amount: int) -> tuple[int, str]:
    return price(amount, currency='USD')


def swap() -> int:
    sys.modules[__name__].price = lambda amount, currency='': (amount + 1, currency)
    return 100


def checkout() -> tuple[int, str]:
    return quote(swap())
",
            )][..],
            "import mod; assert mod.checkout() == (101, 'USD')",
        ),
        (
            "class_body_shadows_target",
            &[(
                "mod.py",
                r"def price(amount: int, currency: str = 'EUR') -> tuple[int, str]:
    return (amount, currency)


def quote(amount: int) -> tuple[int, str]:
    return price(amount, currency='USD')


class Shop:
    price = staticmethod(lambda amount, currency='': (0, currency))
    total = quote(5)
",
            )][..],
            "import mod; assert mod.Shop.total == (5, 'USD')",
        ),
        (
            "cross_module_caller",
            &[
                (
                    "mod.py",
                    r"def price(amount: int, currency: str = 'EUR') -> tuple[int, str]:
    return (amount, currency)


def quote(amount: int) -> tuple[int, str]:
    return price(amount, currency='USD')
",
                ),
                (
                    "other.py",
                    r"from mod import quote


def run(amount: int) -> tuple[int, str]:
    return quote(amount)
",
                ),
            ][..],
            "import other; assert other.run(5) == (5, 'USD')",
        ),
    ] {
        let dir = project(CONFIG, files);
        let root = dir.path();
        let before = snapshot(root);
        for item in rows(&check(root, &[".", "--rule", WRAPPER]), "issues") {
            advisory(item, "refactor-brief");
            assert!(
                item["message"].as_str().unwrap().contains("confirm"),
                "{name}: {item}"
            );
        }
        check(root, &[".", "--rule", WRAPPER, "--fix", "--unsafe-fixes"]);
        assert_eq!(snapshot(root), before, "{name}");
        behavior(root, expr);
    }
    let dir = project(
        CONFIG,
        &[(
            "billing.py",
            r"def price(amount: float, currency: str = 'EUR') -> tuple[float, str]:
    return (amount, currency)


def quote(amount: float) -> tuple[float, str]:
    return price(amount, currency='USD')


def checkout(amount: float) -> tuple[float, str]:
    return quote(amount)
",
        )],
    );
    let data = check(dir.path(), &[".", "--rule", WRAPPER]);
    assert!(
        only(&data, "issues")["message"]
            .as_str()
            .unwrap()
            .contains("confirm")
    );
}

#[test]
fn mock_echo_false_positives() {
    let dir = project(
        CONFIG,
        &[
            (
                "tests/test_price.py",
                r"import pytest
from unittest.mock import Mock


def test_echo() -> None:
    price = Mock(return_value=80)
    assert price(100) == 80


def test_before_assignment() -> None:
    assert price(100) == 80
    price = Mock(return_value=80)


def test_property() -> None:
    price = Mock(return_value=80)
    assert price(order.total) == 80


def test_callback() -> None:
    price = Mock(return_value=80)
    assert price(calculate) == 80


def test_local_literal_argument() -> None:
    amount = 100
    price = Mock(return_value=80)
    assert price(amount) == 80


def test_rebound_literal_argument() -> None:
    amount = 100
    amount = 200
    price = Mock(return_value=80)
    assert price(amount) == 80


def test_reset() -> None:
    price = Mock(return_value=80)
    price.reset_mock()
    assert price(100) == 80


def test_fixture(tmp_path) -> None:
    price = Mock(return_value=80)
    assert price(100) == 80


@pytest.mark.slow
def test_decorated() -> None:
    price = Mock(return_value=80)
    assert price(100) == 80
",
            ),
            (
                "tests/test_ctor_conditional_assignment.py",
                r"from unittest.mock import Mock

if True:
    Mock = lambda return_value: (lambda *args: return_value + 1)


def test_echo() -> None:
    price = Mock(return_value=80)
    assert price(100) == 80
",
            ),
            (
                "tests/test_ctor_try_fallback.py",
                r"try:
    from unittest.mock import Mock
except ImportError:
    Mock = None


def test_echo() -> None:
    price = Mock(return_value=80)
    assert price(100) == 80
",
            ),
        ],
    );
    let data = check(dir.path(), &["tests", "--rule", MOCK]);
    let mut flagged = rows(&data, "issues")
        .iter()
        .map(|i| (file(i), i["line"].as_u64().unwrap()))
        .collect::<Vec<_>>();
    flagged.sort_unstable();
    assert_eq!(
        flagged,
        [("tests/test_price.py", 5), ("tests/test_price.py", 25)]
    );
}

#[test]
fn reexport_same_object_and_binding() {
    for (name, extra) in [
        (
            "facade_rebinds_by_second_import",
            &[
                (
                    "pkg/__init__.py",
                    r"from ._internal import total
from .other import total

__all__ = ['total']
",
                ),
                (
                    "pkg/other.py",
                    r"def total() -> int:
    return 200
",
                ),
            ][..],
        ),
        (
            "facade_rebinds_by_assignment",
            &[
                (
                    "pkg/__init__.py",
                    r"from ._internal import total
from .other import total as _other_total

total = _other_total

__all__ = ['total']
",
                ),
                (
                    "pkg/other.py",
                    r"def total() -> int:
    return 200
",
                ),
            ][..],
        ),
        (
            "facade_rebinds_conditionally",
            &[
                (
                    "pkg/__init__.py",
                    r"from ._internal import total

if True:
    from .other import total

__all__ = ['total']
",
                ),
                (
                    "pkg/other.py",
                    r"def total() -> int:
    return 200
",
                ),
            ][..],
        ),
        (
            "non_ancestor_facade_with_side_effects",
            &[
                ("pkg/__init__.py", ""),
                (
                    "noisy.py",
                    r"import sys

sys.modules.setdefault('noisy_loaded', sys)
",
                ),
                (
                    "facade.py",
                    r"import noisy
from pkg._internal import total

__all__ = ['total']
",
                ),
            ][..],
        ),
        (
            "caller_rebinds_imported_name",
            &[
                (
                    "pkg/__init__.py",
                    r"from ._internal import total

__all__ = ['total']
",
                ),
                (
                    "pkg/other.py",
                    r"def total() -> int:
    return 200
",
                ),
                (
                    "app.py",
                    r"from pkg._internal import total
from pkg.other import total


def run() -> int:
    return total()
",
                ),
            ][..],
        ),
        (
            "caller_imports_name_twice",
            &[
                (
                    "pkg/__init__.py",
                    r"from ._internal import total

__all__ = ['total']
",
                ),
                (
                    "app.py",
                    r"from pkg._internal import total, total as total_again


def run() -> int:
    return total() + total_again()
",
                ),
            ][..],
        ),
        (
            "same_package_internal_caller",
            &[
                (
                    "pkg/__init__.py",
                    r"from ._internal import total

__all__ = ['total']
",
                ),
                (
                    "pkg/api.py",
                    r"from ._internal import total


def run() -> int:
    return total()
",
                ),
                ("app.py", ""),
            ][..],
        ),
    ] {
        let dir = project(
            CONFIG,
            &[
                (
                    "pkg/_internal.py",
                    r"def total() -> int:
    return 100
",
                ),
                (
                    "app.py",
                    r"from pkg._internal import total


def run() -> int:
    return total()
",
                ),
            ],
        );
        let root = dir.path();
        for (path, source) in extra {
            write(root, path, source);
        }
        let data = check(root, &[".", "--rule", REEXPORT]);
        assert!(rows(&data, "issues").is_empty(), "{name}: {data}");
        let data = plans(root, ".", REEXPORT);
        assert!(rows(&data, "plans").is_empty(), "{name}: {data}");
    }
    let dir = project(
        CONFIG,
        &[
            (
                "pkg/_internal.py",
                r"def _total() -> int:
    return 100
",
            ),
            (
                "pkg/__init__.py",
                r"from ._internal import _total as total

__all__ = ['total']
",
            ),
            (
                "app.py",
                r"from pkg._internal import _total


def render(_total: int) -> int:
    return _total


def run() -> tuple[int, int]:
    return (_total(), render(_total=12))
",
            ),
        ],
    );
    let root = dir.path();
    let data = plans(root, ".", REEXPORT);
    let plan = only(&data, "plans");
    let candidate = only(plan, "candidates");
    assert_eq!(candidate["replacement"], "from pkg import total as _total");
    assert!(apply_one(root, ".", REEXPORT, plan, candidate));
    assert!(read(root, "app.py").contains("def render(_total: int)"));
    behavior(root, "import app; assert app.run() == (100, 12)");
    assert!(rows(&plans(root, ".", REEXPORT), "plans").is_empty());
}

#[test]
fn rename_guards_and_repeat() {
    let params = json!({"new_name": "load_orders"});
    for (name, files, expr) in [
        (
            "capture_collision",
            &[
                (
                    "orders.py",
                    r"def load(raw: str) -> str:
    return f'order:{raw}'
",
                ),
                (
                    "consumer.py",
                    r"from orders import load


def run(raw: str) -> tuple[str, int]:
    load_orders = 1
    return (load(raw), load_orders)
",
                ),
            ][..],
            "import consumer; assert consumer.run('x') == ('order:x', 1)",
        ),
        (
            "dynamic_string_reference",
            &[
                (
                    "orders.py",
                    r"def load(raw: str) -> str:
    return f'order:{raw}'
",
                ),
                (
                    "dyn.py",
                    r"import importlib


def run(raw: str) -> str:
    module = importlib.import_module('orders')
    return getattr(module, 'load')(raw)
",
                ),
            ][..],
            "import dyn; assert dyn.run('x') == 'order:x'",
        ),
        (
            "unresolved_star_import",
            &[
                (
                    "orders.py",
                    r"def load(raw: str) -> str:
    return f'order:{raw}'
",
                ),
                (
                    "star_caller.py",
                    r"from orders import *


def run(raw: str) -> str:
    return load(raw)
",
                ),
            ][..],
            "import star_caller; assert star_caller.run('x') == 'order:x'",
        ),
        (
            "decorated_definition",
            &[
                (
                    "orders.py",
                    r"import functools


@functools.cache
def load(raw: str) -> str:
    return f'order:{raw}'
",
                ),
                (
                    "consumer.py",
                    r"from orders import load


def run(raw: str) -> str:
    return load(raw)
",
                ),
            ][..],
            "import consumer; assert consumer.run('x') == 'order:x'",
        ),
    ] {
        let dir = project(CONFIG, files);
        let root = dir.path();
        let before = snapshot(root);
        let data = plans(root, "orders.py", RENAME);
        if name == "decorated_definition" && rows(&data, "plans").is_empty() {
            continue;
        }
        assert!(
            !apply_one(root, ".", RENAME, only(&data, "plans"), &params),
            "{name}"
        );
        assert_eq!(snapshot(root), before, "{name}");
        behavior(root, expr);
    }
    let dir = project(
        CONFIG,
        &[
            ("pkg/__init__.py", ""),
            (
                "pkg/orders.py",
                r"def load(raw: str) -> str:
    return f'order:{raw}'
",
            ),
            (
                "pkg/user.py",
                r"from pkg import orders


def run(raw: str) -> str:
    return orders.load(raw)
",
            ),
        ],
    );
    let root = dir.path();
    let before = snapshot(root);
    let data = plans(root, "pkg/orders.py", RENAME);
    let plan = only(&data, "plans");
    let applied = apply_one(root, ".", RENAME, plan, &params);
    let after = snapshot(root);
    if !applied {
        assert_eq!(after, before);
    }
    behavior(
        root,
        "from pkg import user; assert user.run('x') == 'order:x'",
    );
    if applied {
        assert!(rows(&plans(root, "pkg/orders.py", RENAME), "plans").is_empty());
        assert!(!apply_one(root, ".", RENAME, plan, &params));
        assert_eq!(snapshot(root), after);
    }
}
