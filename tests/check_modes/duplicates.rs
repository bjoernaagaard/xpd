use super::{DUPLICATE, check, file, project, read, report, rows, write, xpd};
use std::process::Command;

fn total(noun: &str, items: &str, tax: &str) -> String {
    format!(
        r#""""Totals for {noun}s."""


def {noun}_total({items}, {tax}_rate, discount, currency):
    """Sum the amounts, take off the discount and add {tax}."""
    subtotal = 0.0
    for entry in {items}:
        if entry["quantity"] <= 0:
            raise ValueError(f"bad quantity in {{entry['name']}}")
        subtotal += entry["price"] * entry["quantity"]
    subtotal -= min(discount, subtotal)
    {tax} = subtotal * {tax}_rate
    total = round(subtotal + {tax}, 2)
    return {{"currency": currency, "total": total, "{tax}": round({tax}, 2)}}
"#
    )
}

#[test]
fn plan_for_every_finding() {
    let dir = project(
        r#"[project]
name = "pkg"
version = "0.1.0"
"#,
        &[
            ("src/pkg/__init__.py", ""),
            ("src/pkg/a.py", &total("invoice", "lines", "tax")),
            ("src/pkg/b.py", &total("order", "items", "vat")),
            (
                "src/pkg/__main__.py",
                r#"from pkg.a import invoice_total
from pkg.b import order_total

print(invoice_total([], 0.2, 0.0, "EUR"), order_total([], 0.2, 0.0, "EUR"))
"#,
            ),
        ],
    );
    let root = dir.path();
    for args in [
        &["init", "-q"][..],
        &["add", "-A"],
        &["commit", "-q", "--no-gpg-sign", "-m", "x"],
    ] {
        let out = Command::new("git")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .current_dir(root)
            .args(["-c", "user.name=g", "-c", "user.email=g@example.invalid"])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
    }
    let data = check(root, &["."]);
    let plan_only = rows(&data, "issues")
        .iter()
        .filter(|i| i["fix"].is_null() && i["fix_plan"].as_str().is_some_and(|s| !s.is_empty()))
        .map(|i| {
            (
                format!(
                    "{}/{}",
                    i["package"].as_str().unwrap(),
                    i["rule"].as_str().unwrap()
                ),
                file(i),
                i["line"].as_u64().unwrap(),
            )
        })
        .collect::<Vec<_>>();
    assert!(
        plan_only.contains(&(DUPLICATE.to_owned(), "src/pkg/a.py", 4)),
        "{plan_only:?}"
    );
    let planned = report(xpd(root).args(["plan", "."]), &[0]);
    for (rule, path, line) in plan_only {
        assert!(
            rows(&planned, "plans")
                .iter()
                .any(|p| p["rule"] == rule && file(p) == path && p["line"] == line),
            "{rule} {path}:{line}"
        );
    }
    let audit = check(root, &[".", "--strict-clean"]);
    assert!(
        audit["next"]["command"]
            .as_str()
            .unwrap()
            .starts_with("uvx xpd@latest plan "),
        "{audit}"
    );
}

#[test]
fn untangle_file_mode() {
    let defaults = "src/demo/defaults.py";
    let dir = project(
        r#"[project]
name = "demo"
version = "0.1.0"
dependencies = ["numpy"]
"#,
        &[(
            defaults,
            r#"import numpy as np


def rank(values: np.ndarray, level: float) -> int:
    return np.searchsorted(np.sort(values), level, side="left").item()
"#,
        )],
    );
    let root = dir.path();
    let dups = "src/demo/dups.py";
    for (path, expected) in [
        (defaults, "default-argument"),
        (dups, "duplicate-definition"),
    ] {
        if path == dups {
            write(
                root,
                dups,
                &(total("invoice", "lines", "tax") + "\n" + &total("order", "items", "vat")),
            );
        }
        let data = check(root, &[path]);
        let has = |rule: &str| {
            rows(&data, "issues")
                .iter()
                .any(|i| i["package"] == "untangle" && i["rule"] == rule)
        };
        assert!(has(expected) && !has("unreferenced"), "{data}");
        if path == defaults {
            report(xpd(root).args(["check", defaults, "--fix"]), &[0]);
            assert!(!read(root, defaults).contains("side=\"left\""));
        }
    }
    let data = report(xpd(root).args(["plan", dups]), &[0]);
    assert!(rows(&data, "plans").iter().any(|p| p["rule"] == DUPLICATE));
}

#[test]
fn duplicate_definition_e_and_f() {
    let a = total("supplier", "lines", "tax").replace("def supplier_total", "def supplier_cost");
    let b = total("consumer", "items", "vat")
        .replace("def consumer_total", "def consumer_cost")
        .replace("subtotal + vat", "subtotal - vat")
        .replace(
            "subtotal -= min(discount, subtotal)",
            "subtotal += min(discount, subtotal)",
        );
    let exact = |name: &str| {
        format!(
            r#"def {name}(values: list[float], cap: float, floor: float) -> dict[str, float]:
    total = 0.0
    peak = 0.0
    count = 0
    for value in values:
        if value <= floor:
            continue
        bounded = value if value < cap else cap
        scaled = bounded * 1.5 - floor
        if scaled > peak:
            peak = scaled
        total += scaled
        count += 1
    mean = 0.0 if count == 0 else round(total / count, 4)
    return {{"mean": mean, "peak": round(peak, 4), "count": float(count)}}
"#
        )
    };
    let mirrors = [a, b, exact("exact_a"), exact("exact_b")].join("\n");
    let dir = project(
        r#"[project]
name = "dupdemo"
version = "0.1.0"

[tool.xpd.untangle]
allowed-duplicates = [
  { names = ["supplier_cost", "consumer_cost"], reason = "Eqs. 10a and 10b, mirrored signs" },
  { names = ["exact_a", "exact_b"], reason = "exact duplicate must still fail" },
]
"#,
        &[
            (
                "src/demo/formulas.py",
                r#"import numpy as np
from numpy.typing import ArrayLike


def plant_profit(price: ArrayLike, support: ArrayLike, cost: ArrayLike, output: ArrayLike) -> np.ndarray:
    p = np.asarray(price, dtype=np.float64)
    s = np.asarray(support, dtype=np.float64)
    c = np.asarray(cost, dtype=np.float64)
    q = np.asarray(output, dtype=np.float64)
    return (p + s - c) * q


def cournot_residual(price: ArrayLike, output: ArrayLike, obligation: ArrayLike, slope: ArrayLike, cost: ArrayLike) -> np.ndarray:
    p = np.asarray(price, dtype=np.float64)
    q = np.asarray(output, dtype=np.float64)
    r = np.asarray(obligation, dtype=np.float64)
    k = np.asarray(slope, dtype=np.float64)
    c = np.asarray(cost, dtype=np.float64)
    return p + (q - r) * k - c


def reserve_revenue(prob: ArrayLike, price: ArrayLike, accept: ArrayLike, volume: ArrayLike) -> float:
    total = np.einsum("i,lt,ilt,lit->", np.asarray(prob, dtype=np.float64), np.asarray(price, dtype=np.float64), np.asarray(accept, dtype=np.float64), np.asarray(volume, dtype=np.float64))
    return np.asarray(total, dtype=np.float64).item()


def energy_revenue(prob_i: ArrayLike, prob_j: ArrayLike, price: ArrayLike, trade: ArrayLike) -> float:
    total = np.einsum("i,j,jh,ijh->", np.asarray(prob_i, dtype=np.float64), np.asarray(prob_j, dtype=np.float64), np.asarray(price, dtype=np.float64), np.asarray(trade, dtype=np.float64))
    return np.asarray(total, dtype=np.float64).item()
"#,
            ),
            ("src/demo/mirrors.py", &mirrors),
        ],
    );
    let data = check(
        dir.path(),
        &[
            "src/demo/formulas.py",
            "src/demo/mirrors.py",
            "--rule",
            DUPLICATE,
        ],
    );
    let messages = rows(&data, "issues")
        .iter()
        .map(|i| i["message"].as_str().unwrap())
        .collect::<Vec<_>>();
    for forbidden in ["`plant_profit`", "`reserve_revenue`", "`supplier_cost`"] {
        assert!(
            !messages.iter().any(|m| m.contains(forbidden)),
            "{messages:?}"
        );
    }
    assert!(
        messages
            .iter()
            .any(|m| m.contains("`exact_a`") && m.contains("`exact_b`")),
        "{messages:?}"
    );
}

#[test]
fn duplicate_definition_g_and_h() {
    let dir = project(
        r#"[project]
name = "dupgh"
version = "0.1.0"
"#,
        &[
            (
                "src/demo/results.py",
                r#"from typing import NamedTuple

import numpy as np


class Clearing(NamedTuple):
    dispatch: np.ndarray
    demand: np.ndarray
    price: np.ndarray
    rt_price: np.ndarray
    supply_cost: float
    deficit: float
    uplift: np.ndarray
    success: bool


class Dispatch(NamedTuple):
    output: np.ndarray
    flow: np.ndarray
    price: np.ndarray
    energy_price: float
    congestion_price: np.ndarray
    shadow_price: np.ndarray
    cost: float
    success: bool


def failed_clearing(n_scen: int, n_gen: int, n_bus: int) -> Clearing:
    return Clearing(
        dispatch=np.zeros(n_gen),
        demand=np.zeros(n_bus),
        price=np.full(n_bus, np.nan),
        rt_price=np.full((n_scen, n_bus), np.nan),
        supply_cost=float("nan"),
        deficit=float("nan"),
        uplift=np.full(n_gen, np.nan),
        success=False,
    )


def failed_dispatch(n_unit: int, n_line: int, n_bus: int) -> Dispatch:
    return Dispatch(
        output=np.zeros(n_unit),
        flow=np.zeros(n_line),
        price=np.full(n_bus, np.nan),
        energy_price=float("nan"),
        congestion_price=np.full(n_bus, np.nan),
        shadow_price=np.full(n_line, np.nan),
        cost=float("nan"),
        success=False,
    )
"#,
            ),
            (
                "src/demo/law.py",
                r"import math
from typing import Any


class LogNormal:
    def __init__(self, shape: float) -> None:
        self.shape = shape

    def standard_logcdf(self, z: Any, eng: Any) -> Any:
        s, zero, ninf = eng.constant(self.shape), eng.constant(0.0), eng.constant(-math.inf)
        return eng.piecewise(
            z <= zero,
            z,
            low=lambda zp: zp * 0 + ninf,
            high=lambda zp: eng.log_normal_cdf(eng.log(zp) / s),
        )

    def standard_sf(self, z: Any, eng: Any) -> Any:
        s, zero, one = eng.constant(self.shape), eng.constant(0.0), eng.constant(1.0)
        return eng.piecewise(
            z <= zero,
            z,
            low=lambda zp: zp * 0 + one,
            high=lambda zp: eng.normal_cdf(-eng.log(zp) / s),
        )
",
            ),
        ],
    );
    let data = check(
        dir.path(),
        &[
            "src/demo/results.py",
            "src/demo/law.py",
            "--rule",
            DUPLICATE,
        ],
    );
    assert!(rows(&data, "issues").is_empty(), "{data}");
}

#[test]
fn duplicate_definition_qualified_allowed() {
    let allowed = |name: &str| {
        format!(
            r#"    def {name}(self, items, rate, discount, currency):
        subtotal = 0.0
        for entry in items:
            if entry["quantity"] <= 0:
                raise ValueError(f"bad quantity in {{entry['name']}}")
            subtotal += entry["price"] * entry["quantity"]
        subtotal -= min(discount, subtotal)
        tax = subtotal * rate
        total = round(subtotal + tax, 2)
        return {{"currency": currency, "total": total, "tax": round(tax, 2)}}
"#
        )
    };
    let other = |name: &str| {
        format!(
            r#"    def {name}(self, buckets, factor, limit, floor):
        total = 0.0
        peak = 0.0
        clipped = 0
        kept = 0
        for bucket in buckets:
            if bucket <= floor:
                continue
            part = (bucket - floor) * factor
            if part > limit:
                part = limit
                clipped += 1
            if part > peak:
                peak = part
            total += part
            kept += 1
        avg = 0.0 if kept == 0 else round(total / kept, 2)
        return {{"total": round(total, 2), "avg": avg, "peak": round(peak, 2), "clipped": clipped}}
"#
        )
    };
    let exact = |name: &str| {
        format!(
            r#"    def {name}(self, values, cap, floor):
        total = 0.0
        peak = 0.0
        count = 0
        for value in values:
            if value <= floor:
                continue
            bounded = value if value < cap else cap
            scaled = bounded * 1.5 - floor
            if scaled > peak:
                peak = scaled
            total += scaled
            count += 1
        mean = 0.0 if count == 0 else round(total / count, 4)
        return {{"mean": mean, "peak": round(peak, 4), "count": float(count)}}
"#
        )
    };
    let path = |name: &str| {
        format!(
            r"def {name}(xs, scale, offset, cap, bonus):
    acc = 0.0
    best = 0.0
    seen = 0
    capped = 0
    for idx, val in enumerate(xs):
        if val < offset:
            continue
        step = (val - offset) * scale + idx + bonus
        if step > cap:
            step = cap
            capped += 1
        if step > best:
            best = step
        acc += step
        seen += 1
    mean = 0.0 if seen == 0 else round(acc / seen, 3)
    return round(acc + best + mean + capped, 3)
"
        )
    };
    let module = |name: &str| {
        format!(
            r"def {name}(rows, weight, bias, floor, ceiling):
    out = []
    running = 1.0
    peak = 0.0
    dropped = 0
    for row in rows:
        if row <= floor:
            dropped += 1
            continue
        term = (row - floor) * weight + bias
        if term > ceiling:
            term = ceiling
        if term > peak:
            peak = term
        running = running + term
        out.append(round(running, 2))
    return tuple(out), round(peak, 2), dropped
"
        )
    };
    let source = [
        r"class AllowedClass:
"
        .to_owned(),
        allowed("compute_low"),
        "\n".to_owned(),
        allowed("compute_high")
            .replace("subtotal + tax", "subtotal - tax")
            .replace(
                "subtotal -= min(discount, subtotal)",
                "subtotal += min(discount, subtotal)",
            ),
        r"

class OtherClass:
"
        .to_owned(),
        other("compute_low"),
        "\n".to_owned(),
        other("compute_high").replace("total += part", "total -= part"),
        r"

class ExactClass:
"
        .to_owned(),
        exact("same_a"),
        "\n".to_owned(),
        exact("same_b"),
        "\n\n".to_owned(),
        path("path_left"),
        "\n".to_owned(),
        path("path_right").replace("acc += step", "acc -= step"),
        "\n".to_owned(),
        module("mod_left"),
        "\n".to_owned(),
        module("mod_right").replace("running = running + term", "running = running - term"),
    ]
    .concat();
    let dir = project(
        r#"[project]
name = "dupqual"
version = "0.1.0"

[tool.xpd.untangle]
allowed-duplicates = [
  { names = ["AllowedClass.compute_low", "AllowedClass.compute_high"], reason = "AllowedClass mirror" },
  { names = ["src/demo/qualified.py::path_left", "src/demo/qualified.py::path_right"], reason = "path-qualified mirror" },
  { names = ["demo.qualified:mod_left", "demo.qualified:mod_right"], reason = "module-qualified mirror" },
  { names = ["ExactClass.same_a", "ExactClass.same_b"], reason = "exact duplicate must still fail" },
]
"#,
        &[("src/demo/qualified.py", &source)],
    );
    let data = check(dir.path(), &["src/demo/qualified.py", "--rule", DUPLICATE]);
    let boundary = source
        .lines()
        .position(|l| l == "class OtherClass:")
        .unwrap() as u64
        + 1;
    let mut saw_other = false;
    let mut saw_exact = false;
    for item in rows(&data, "issues") {
        let msg = item["message"].as_str().unwrap();
        if msg.contains("`compute_low`") {
            let line = item["line"].as_u64().unwrap();
            assert!(line >= boundary, "{item}");
            saw_other |= line > boundary;
        }
        assert!(
            !msg.contains("`path_left`") && !msg.contains("`mod_left`"),
            "{msg}"
        );
        saw_exact |= msg.contains("`same_a`") && msg.contains("`same_b`");
    }
    assert!(saw_other && saw_exact, "{data}");
}

#[test]
fn algebraic_formulas_not_flagged_or_rewritten() {
    let formulas_src = r#"import numpy as np


def spot_proxy(average_forward, seasonal_premium):
    """Implied spot proxy."""
    fbar = np.asarray(average_forward, dtype=np.float64)
    prem = np.asarray(seasonal_premium, dtype=np.float64)
    return np.asarray(fbar * np.exp(prem), dtype=np.float64)


def cost_of_carry_forward(spot, rate, convenience_yield, maturity):
    """Cost-of-carry forward."""
    s = np.asarray(spot, dtype=np.float64)
    r = np.asarray(rate, dtype=np.float64)
    y = np.asarray(convenience_yield, dtype=np.float64)
    tau = np.asarray(maturity, dtype=np.float64)
    return np.asarray(s * np.exp((r - y) * tau), dtype=np.float64)


def generator_stationarity_residual(price, variable_cost, mu_lower, mu_upper):
    return price - variable_cost + mu_lower - mu_upper


def demand_stationarity_residual(marginal_utility, price, mu_lower, mu_upper):
    return marginal_utility - price + mu_lower - mu_upper


def generator_hourly_rent(a, mu_cap):
    return np.vdot(a, mu_cap).item()


def hadamard_quanto_series(rad, spot):
    return np.asarray(rad * spot, dtype=np.float64)
"#;
    let other_src = r"import numpy as np


def linear_lp_objective(c, x):
    return np.vdot(c, x).item()


def mvo_complementarity_residual(lam, slack):
    return np.asarray(lam * slack, dtype=np.float64)


def scale_shift_covariance(sigma, a, b):
    return a * sigma + b


def linear_trend(t, a0, a1):
    return a0 + a1 * t
";
    let dir = project(
        r#"[project]
name = "demo"
version = "0.1.0"
"#,
        &[
            ("src/demo/__init__.py", ""),
            ("src/demo/formulas.py", formulas_src),
            ("src/demo/other.py", other_src),
        ],
    );
    let root = dir.path();
    let rules = [
        "--rule",
        "untangle/inline-exported-expression",
        "--rule",
        DUPLICATE,
    ];
    let data = check(
        root,
        &[
            "src/demo",
            "--rule",
            "untangle/inline-exported-expression",
            "--rule",
            DUPLICATE,
        ],
    );
    assert!(rows(&data, "issues").is_empty(), "{data}");
    report(
        xpd(root)
            .args(["check", "src/demo", "--fix", "--unsafe-fixes"])
            .args(rules),
        &[0],
    );
    assert_eq!(read(root, "src/demo/formulas.py"), formulas_src);
    assert_eq!(read(root, "src/demo/other.py"), other_src);
}
