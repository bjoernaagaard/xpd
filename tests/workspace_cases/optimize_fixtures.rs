use std::fs;
use std::path::Path;

use serde_json::Value;

use super::{commit, python, report, write, xpd};

const FILES: &[(&str, &str)] = &[
    (
        "retry.py",
        r"import time


def retry(func, retry_on, max_retries=5, **kwargs):
    for try_count in range(max_retries):
        try:
            return func(**kwargs)
        except retry_on:
            time.sleep(2**try_count)
    return func(**kwargs)
",
    ),
    (
        "fallback.py",
        r#"def load(read, path):
    try:
        text = read(path)
    except OSError:
        text = ""
    return text or read(path)
"#,
    ),
    (
        "branches.py",
        r"def pick(compute, flag, value):
    if flag:
        result = compute(value)
    else:
        result = compute(value) * 2
    return result
",
    ),
    (
        "nonlocal_closure.py",
        r"def allocate(size):
    offset = 0

    def alloc(width):
        nonlocal offset
        start = offset
        offset += width
        return start

    first = alloc(size)
    second = alloc(size)
    return first, second
",
    ),
    (
        "rng_generator.py",
        r"import numpy as np


def draw_pair(shape, rng=None):
    gen = np.random.default_rng(0) if rng is None else rng
    z1 = gen.standard_normal(shape)
    z2 = gen.standard_normal(shape)
    return z1, z2
",
    ),
    (
        "disjoint_if.py",
        r#"def resolve(compute, kind, value):
    bound = None
    radius = None
    if kind == "ridge" and bound is None:
        bound = compute(value)
    elif kind != "ols" and bound is None:
        bound = 1.0
    if kind == "l1_l2" and radius is None and bound is not None:
        radius = compute(value)
    return bound, radius
"#,
    ),
    (
        "repeat.py",
        r#"def twice(compute, value):
    first = compute(value)
    second = compute(value)
    return first + second


def masked(frame):
    low = frame[frame["a"] > 1]["b"].sum()
    high = frame[frame["a"] > 1]["c"].sum()
    return low + high
"#,
    ),
    (
        "rng_loop.py",
        r"def paths(simulate, rng, n):
    out = []
    for _ in range(n):
        out.append(simulate(n, rng))
    return out
",
    ),
    (
        "with_loop.py",
        r#"def run(context, steps):
    for step in steps:
        with context(mode="xml"):
            step()
"#,
    ),
    (
        "closure_loop.py",
        r"def recurse(z, eps, phi, n):
    for t in range(1, n):

        def lag(k):
            return z[t - k] if t - k >= 0 else 0.0

        z[t] = phi * lag(1) + eps[t]
    return z


def recurse_outer(z, phi, n):
    t = 0

    def lag(k):
        return z[t - k]

    for t in range(1, n):
        z[t] = phi * lag(1)
    return z
",
    ),
    (
        "effectful_helper.py",
        r"def push(seen, value):
    seen.append(value)
    return len(seen)


def twice(seen, value):
    return push(seen, value) + push(seen, value)
",
    ),
    (
        "pure_helper.py",
        r"def cov(x, y):
    return (x * y) - (x + y)


def spread(a, b):
    return cov(a, b) / (1.0 + cov(a, b))
",
    ),
    (
        "pure_helper_loop.py",
        r"def cov(x, y):
    return (x * y) - (x + y)


def scale(xs, a):
    out = []
    for x in xs:
        out.append(x * cov(a, a))
    return out
",
    ),
    (
        "loader.py",
        r#"from sys import modules as _modules
from types import ModuleType as _ModuleType


def _load_section(stem, source):
    module = _ModuleType(f"{__name__}.{stem}")
    _modules[module.__name__] = module
    exec(source, module.__dict__)
    globals().update(vars(module))


_load_section("one", "VALUE = 1")
"#,
    ),
    (
        "announce.py",
        r#"def announce():
    print("loaded")


announce()
"#,
    ),
    (
        "stubbed.py",
        r"def area(width, height):
    return width * height


def perimeter(width, height):
    return 2 * (width + height)
",
    ),
    (
        "stubbed.pyi",
        r"def area(width: float, height: float) -> float: ...
def perimeter(width: float, height: float) -> float: ...
",
    ),
    (
        "bagging.py",
        r"import numpy as np
from sklearn.base import BaseEstimator, clone


def bootstrap_models(
    base: BaseEstimator, X: np.ndarray, y: np.ndarray, draws: np.ndarray
) -> list[BaseEstimator]:
    return [clone(base).fit(X[draw], y[draw]) for draw in draws]


def fresh_clones(base: BaseEstimator, n: int) -> list[BaseEstimator]:
    return [clone(base) for _ in range(n)]
",
    ),
    (
        "mutated_factory_loop.py",
        r"import copy


def chained_fit(make_estimator, cfg, xs, ys, draws):
    return [make_estimator(cfg).fit(xs[draw], ys[draw]) for draw in draws]


def assigned_fit(make_estimator, cfg, xs, ys, draws):
    fitted = []
    for draw in draws:
        est = make_estimator(cfg)
        est.fit(xs[draw], ys[draw])
        fitted.append(est)
    return fitted


def assigned_index_write(alloc_buffer, n, vals):
    out = []
    for val in vals:
        buf = alloc_buffer(n)
        buf[0] = val
        out.append(buf)
    return out


def copied_templates(template, n):
    return [copy.deepcopy(template) for _ in range(n)]
",
    ),
    (
        "loop_writes_soundness.py",
        r"import math

import numpy as np
from scipy.integrate import quad


def weighted_integrals(rates: list[float], end: float) -> float:
    total = 0.0
    for rate in rates:

        def integrand(s: float, r: float = rate) -> float:
            return math.exp(-r * s)

        value, _ = quad(integrand, 0.0, end)
        total += value
    return total


def deactivate(active: np.ndarray, done: np.ndarray) -> None:
    active[done] = False


def run(n: int, steps: int) -> int:
    active = np.ones(n, dtype=bool)
    total = 0
    for step in range(steps):
        idx = np.flatnonzero(active)
        total += idx.size
        deactivate(active, idx[: step % 2])
    return total


def drop_one_alias(costs: np.ndarray) -> list[float]:
    kept_all = np.ones(costs.size, dtype=bool)
    order = costs.argsort().tolist()
    out = []
    for kept in (kept_all,):
        for drop in order:
            kept[drop] = False
            out.append(np.where(kept_all, costs, 0.0).sum().item())
    return out


def drop_tuple_alias(up_costs: np.ndarray, down_costs: np.ndarray) -> list[float]:
    kept_up = np.ones(up_costs.size, dtype=bool)
    kept_down = np.ones(down_costs.size, dtype=bool)
    up_order = up_costs.argsort().tolist()
    down_order = down_costs.argsort().tolist()
    out = []
    for kept, order, upward in ((kept_up, up_order, True), (kept_down, down_order, False)):
        for drop in order:
            kept[drop] = False
            arr = np.where(kept_up, up_costs, 0.0) if upward else np.where(kept_down, down_costs, 0.0)
            out.append(arr.sum().item())
    return out
",
    ),
    (
        "factory_loop.py",
        r"import numpy as np


class Prior:
    def __init__(self, n: int) -> None:
        self.scale = np.ones(n)


def new_prior(n: int) -> Prior:
    return Prior(n)


def new_prior_via_local(n: int) -> Prior:
    state = Prior(n)
    return state


def priors(periods: list[int], n: int) -> list[Prior]:
    return [new_prior(n) for _ in periods]


def priors_local(periods: list[int], n: int) -> list[Prior]:
    return [new_prior_via_local(n) for _ in periods]
",
    ),
];
const NOT_REPEATED: &[&str] = &[
    "retry.py",
    "fallback.py",
    "branches.py",
    "nonlocal_closure.py",
    "rng_generator.py",
    "disjoint_if.py",
    "effectful_helper.py",
];
const NOT_INVARIANT: &[&str] = &[
    "rng_loop.py",
    "with_loop.py",
    "closure_loop.py",
    "bagging.py",
    "mutated_factory_loop.py",
    "loop_writes_soundness.py",
    "factory_loop.py",
];

fn issues(root: &Path, rule: &str) -> Vec<Value> {
    let mut result = report(xpd(root).args(["check", ".", "--rule", rule]));
    serde_json::from_value(result["issues"].take()).unwrap()
}

fn file(issue: &Value) -> &str {
    issue["file"].as_str().unwrap().trim_start_matches("./")
}

#[test]
fn repeated_calls_require_purity_and_matching_control_flow() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for &(name, source) in FILES {
        write(root, name, source);
    }
    commit(root);
    let optimize = issues(root, "optimize");
    let finding = |rule: &str, name: &str| {
        optimize
            .iter()
            .find(|i| i["rule"] == rule && file(i) == name)
    };
    for (rule, exceptions) in [
        ("repeated-call", NOT_REPEATED),
        ("loop-invariant-call", NOT_INVARIANT),
    ] {
        for &name in exceptions {
            assert!(finding(rule, name).is_none(), "{name}: spurious {rule}");
        }
    }
    for rule in ["repeated-call", "repeated-mask"] {
        assert!(finding(rule, "repeat.py").is_some(), "missing {rule}");
    }
    for (rule, name, expression) in [
        ("repeated-call", "pure_helper.py", "spread(3.0, 4.0)"),
        (
            "loop-invariant-call",
            "pure_helper_loop.py",
            "scale([1.0, 2.0], 3.0)",
        ),
    ] {
        assert_eq!(finding(rule, name).unwrap()["fix"], "unsafe", "{name}");
        let fixed = tempfile::tempdir().unwrap();
        let project = fixed.path();
        let before = fs::read_to_string(root.join(name)).unwrap();
        write(project, name, &before);
        report(xpd(project).args(["check", name, "--rule", rule, "--fix", "--unsafe-fixes"]));
        let after = fs::read_to_string(project.join(name)).unwrap();
        assert_ne!(before, after, "{name}");
        assert!(
            !issues(project, rule).iter().any(|i| i["rule"] == rule),
            "{name}: {rule} still fires"
        );
        let evaluate = |src: &str| {
            python(
                project,
                &["-c", &format!("{src}\nprint(repr({expression}))")],
            )
        };
        assert_eq!(evaluate(&before), evaluate(&after), "{name}: {expression}");
    }
    let effects = issues(root, "python/import-side-effect");
    for (name, expected) in [("loader.py", false), ("announce.py", true)] {
        assert_eq!(
            effects.iter().any(|issue| file(issue) == name),
            expected,
            "{name}"
        );
    }
    for findings in [optimize, issues(root, "harden"), issues(root, "untangle")] {
        for issue in findings {
            assert!(
                !Path::new(file(&issue))
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("pyi")),
                "stub diagnostic: {issue}"
            );
        }
    }
}
