//! Frozen boundary-table acceptance tests for skill-gap and shim rules (Slices 1–3).

use std::fs;
use std::process::Command;

use serde_json::Value;
use tempfile::TempDir;

const SLICE1_FILES: &[(&str, &str)] = &[
    (
        "pkg/__init__.py",
        "from pkg.capital import _check_limits\n__all__ = [\"_check_limits\"]\n",
    ),
    (
        "pkg/capital.py",
        "__version__ = \"1.0\"\n\ndef _check_limits(x: int) -> bool:\n    return x > 0\n",
    ),
    (
        "pkg/_capital_limits.py",
        "def _shared_limit(x: int) -> bool:\n    return x > 0\n",
    ),
    (
        "pkg/audit.py",
        "from pkg.capital import _check_limits, __version__\n\
         from pkg._capital_limits import _shared_limit\n\n\
         def run_audit(x: int) -> bool:\n    return _check_limits(x) and _shared_limit(x) and bool(__version__)\n",
    ),
    (
        "tests/test_capital.py",
        "from pkg.capital import _check_limits\n\ndef test_limits() -> None:\n    assert _check_limits(1)\n",
    ),
    (
        "pkg/errors.py",
        "def validate_bid(name: str, value: float) -> None:\n\
         \x20   if value <= 0:\n\
         \x20       msg = f\"{name} must be positive\"\n\
         \x20       raise ValueError(msg)\n\n\
         def validate_bid_clean(name: str, value: float) -> None:\n\
         \x20   if value <= 0:\n\
         \x20       msg = f\"Bid input {name} must be positive\"\n\
         \x20       raise ValueError(msg)\n\n\
         def validate_reassigned(name: str) -> None:\n\
         \x20   msg = f\"{name}\"\n\
         \x20   msg = \"Fixed error message\"\n\
         \x20   raise ValueError(msg)\n",
    ),
    (
        "pkg/adequacy.py",
        "from typing import overload\n\n\
         class Plan:\n    pass\n\n\
         @overload\n\
         def parse_plan(x: int) -> int: ...\n\
         @overload\n\
         def parse_plan(x: str) -> str: ...\n\
         def parse_plan(x: int | str) -> int | str:\n    return x\n\n\
         def main() -> None:\n    pass\n",
    ),
    (
        "pkg/bidding.py",
        "class Plan:\n    pass\n\n\
         def main() -> None:\n    pass\n",
    ),
    (
        "pkg/dal_tags.py",
        "def create_tag(name: str) -> str:\n    return name\n",
    ),
    (
        "pkg/router_tags.py",
        "class Router:\n    def post(self, path: str):\n        return lambda fn: fn\n\
         router = Router()\n\n\
         @router.post(\"/tags\")\n\
         def create_tag(name: str) -> str:\n    return name\n",
    ),
    (
        "alembic/versions/001_init.py",
        "def upgrade() -> None:\n    pass\n\ndef downgrade() -> None:\n    pass\n",
    ),
    (
        "alembic/versions/002_next.py",
        "def upgrade() -> None:\n    pass\n\ndef downgrade() -> None:\n    pass\n",
    ),
    (
        "pkg/estimators.py",
        "from dataclasses import dataclass\n\n\
         class LeakyEstimator:\n\
         \x20   def __init__(self, alpha: float = 0.1, dead_tol: float = 1e-6) -> None:\n\
         \x20       self.alpha = alpha\n\
         \x20       self.dead_tol = dead_tol\n\
         \x20   def fit_value(self, x: float) -> float:\n\
         \x20       return x * self.alpha\n\n\
         class ReflectiveEstimator:\n\
         \x20   def __init__(self, rate: float = 1.0, cap: float = 10.0) -> None:\n\
         \x20       self.rate = rate\n\
         \x20       self.cap = cap\n\
         \x20   def get_params(self) -> dict[str, float]:\n\
         \x20       return {\"rate\": self.rate}\n\
         \x20   def fit_value(self) -> dict[str, float]:\n\
         \x20       return self.get_params()\n\n\
         @dataclass\n\
         class ConfigHolder:\n\
         \x20   name: str\n\
         \x20   def label(self) -> str:\n\
         \x20       return self.name\n\n\
         class PlainBag:\n\
         \x20   def __init__(self, x: int, y: int) -> None:\n\
         \x20       self.x = x\n\
         \x20       self.y = y\n",
    ),
];

const SLICE2_FILES: &[(&str, &str)] = &[
    (
        "pkg/__init__.py",
        "from pkg.dal import fetch_items\n__all__ = [\"fetch_items\"]\n",
    ),
    (
        "pkg/dal.py",
        "def fetch_items() -> list[str]:\n    return []\n",
    ),
    (
        "pkg/service.py",
        "from pkg.dal import fetch_items\n\n__all__ = [\"fetch_items\"]\n",
    ),
    (
        "pkg/compat_ext.py",
        "from math import sin\n\n__all__ = [\"sin\"]\n",
    ),
    ("pkg/base.py", "class ConnectorContract:\n    pass\n"),
    ("pkg/models.py", "class AccountSchema:\n    pass\n"),
    (
        "pkg/telemetry_extract.py",
        "def parse_tool_call_row(item: str) -> str:\n    return item\n",
    ),
    (
        "pkg/telemetry.py",
        "from pkg import telemetry_extract\n\
         from alembic import context\n\
         from typing import TypeAlias\n\n\
         class BaseItem:\n    pass\n\n\
         parse_tool_call_row = telemetry_extract.parse_tool_call_row\n\
         config = context.config\n\
         OldAlias: TypeAlias = BaseItem\n\
         CompoundAlias: TypeAlias = list[BaseItem]\n\n\
         class LegacySub(telemetry_extract.MissingBase):\n    pass\n\n\
         class CustomError(telemetry_extract.BaseError):\n    pass\n",
    ),
    (
        "pkg/shims.py",
        "import os\n\
         import warnings\n\
         from contextlib import contextmanager\n\
         from typing import Iterator, Protocol, overload\n\n\
         __all__ = [\"old_deprecated\", \"public_facade\", \"target_fn\"]\n\n\
         def target_fn(x: int) -> int:\n    return x + 1\n\n\
         @warnings.deprecated(\"Use target_fn\")\n\
         def old_deprecated(x: int) -> int:\n    return target_fn(x)\n\n\
         def old_warn_wrapper(x: int) -> int:\n\
         \x20   warnings.warn(\"Use target_fn\", DeprecationWarning, stacklevel=2)\n\
         \x20   return target_fn(x)\n\n\
         def public_facade(x: int) -> int:\n    return target_fn(x)\n\n\
         class Breaker:\n\
         \x20   def reset(self, db: str) -> None:\n        pass\n\
         _breaker = Breaker()\n\n\
         def reset_breaker(db: str) -> None:\n    _breaker.reset(db)\n\n\
         class StatefulEstimator:\n\
         \x20   def __init__(self, scale: int) -> None:\n        self.scale = scale\n\
         \x20   def allocate(self, x: int) -> int:\n        return target_fn(x)\n\n\
         class EWMACovarianceModel:\n\
         \x20   @staticmethod\n\
         \x20   def alpha(x: float) -> float:\n        return x\n\
         \x20   @staticmethod\n\
         \x20   def beta(x: float) -> float:\n        return x\n\n\
         class SingleStaticOk:\n\
         \x20   @staticmethod\n\
         \x20   def only(x: float) -> float:\n        return x\n\n\
         class ProtoStatic(Protocol):\n\
         \x20   @staticmethod\n\
         \x20   def a(x: float) -> float: ...\n\
         \x20   @staticmethod\n\
         \x20   def b(x: float) -> float: ...\n\n\
         def dual_keys(inp: dict[str, str], other: dict[str, str]) -> tuple[str | None, ...]:\n\
         \x20   a = inp.get(\"questions\", inp.get(\"prompts\"))\n\
         \x20   b = os.environ.get(\"NEW_VAR\", os.environ.get(\"OLD_VAR\", \"5\"))\n\
         \x20   c = inp[\"notes\"] if \"notes\" in inp else inp.get(\"prev\", \"\")\n\
         \x20   d = inp[\"k1\"] if \"k1\" in inp else inp[\"k2\"]\n\
         \x20   ok1 = inp.get(\"same\", inp.get(\"same\"))\n\
         \x20   ok2 = inp.get(\"k1\", other.get(\"k2\"))\n\
         \x20   return a, b, c, d, ok1, ok2\n\n\
         @contextmanager\n\
         def run() -> Iterator[None]:\n    yield\n\n\
         @overload\n\
         def get(x: int) -> int: ...\n\
         @overload\n\
         def get(x: str) -> str: ...\n",
    ),
];

const SLICE3_FILES: &[(&str, &str)] = &[
    (
        "pkg/__init__.py",
        "from typing import Any\n\n\
         def __getattr__(name: str) -> Any:\n\
         \x20   if name == \"ingest_catalog\":\n\
         \x20       from pkg.ingest import ingest_catalog\n\
         \x20       return ingest_catalog\n\
         \x20   raise AttributeError(name)\n",
    ),
    (
        "pkg/lazy_importlib/__init__.py",
        "import importlib\nfrom typing import Any\n\n\
         def __getattr__(name: str) -> Any:\n\
         \x20   if name in {\"sub\"}:\n\
         \x20       return importlib.import_module(f\".{name}\", __name__)\n\
         \x20   raise AttributeError(name)\n",
    ),
    (
        "pkg/deprecated_init/__init__.py",
        "import warnings\nfrom typing import Any\n\n\
         def __getattr__(name: str) -> Any:\n\
         \x20   if name == \"OldApi\":\n\
         \x20       warnings.warn(\"OldApi is deprecated\", DeprecationWarning, stacklevel=2)\n\
         \x20       from pkg.ingest import ingest_catalog\n\
         \x20       return ingest_catalog\n\
         \x20   raise AttributeError(name)\n",
    ),
    (
        "pkg/legacy_mod.py",
        "from typing import Any\n\n\
         def __getattr__(name: str) -> Any:\n\
         \x20   if name == \"old_fn\":\n\
         \x20       return lambda x: x\n\
         \x20   raise AttributeError(name)\n",
    ),
    (
        "pkg/ingest.py",
        "def ingest_catalog() -> int:\n    return 1\n",
    ),
];

fn check_workspace(files: &[(&str, &str)], rules: &[&str]) -> Vec<Value> {
    let dir = TempDir::new().expect("create temp workspace");
    fs::write(
        dir.path().join("pyproject.toml"),
        "[tool.xpd]\nstyle = \"strict\"\n",
    )
    .expect("write pyproject.toml");
    for &(rel, content) in files {
        let path = dir.path().join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent directories");
        }
        fs::write(&path, content).expect("write fixture file");
    }
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_xpd"));
    cmd.current_dir(dir.path())
        .env("XPD_NO_CACHE", "1")
        .arg("check")
        .arg(".")
        .arg("--format")
        .arg("json");
    for rule in rules {
        cmd.arg("--rule").arg(rule);
    }
    let output = cmd.output().expect("run xpd check");
    assert!(
        output.status.code() != Some(2),
        "xpd check failed with exit 2: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let parsed: Value = serde_json::from_slice(&output.stdout).expect("parse xpd JSON report");
    parsed["issues"]
        .as_array()
        .expect("issues array in JSON report")
        .clone()
}

fn rule_hits(issues: &[Value], pkg: &str, rule: &str) -> Vec<(String, u64)> {
    issues
        .iter()
        .filter(|i| i["package"].as_str() == Some(pkg) && i["rule"].as_str() == Some(rule))
        .map(|i| {
            (
                i["file"]
                    .as_str()
                    .unwrap_or_default()
                    .replace('\\', "/")
                    .trim_start_matches("./")
                    .to_owned(),
                i["line"].as_u64().unwrap_or(0),
            )
        })
        .collect()
}

#[test]
fn slice1_tier1_rules_boundary_table() {
    let issues = check_workspace(
        SLICE1_FILES,
        &[
            "untangle/intra-package-private-import",
            "python/error-message-prefix",
            "untangle/colliding-export",
            "untangle/unread-init-param",
        ],
    );

    let priv_hits = rule_hits(&issues, "untangle", "intra-package-private-import");
    assert_eq!(
        priv_hits,
        vec![("pkg/audit.py".to_owned(), 1)],
        "expected only pkg/audit.py:1 intra-package-private-import, got {priv_hits:?}"
    );

    let err_hits = rule_hits(&issues, "python", "error-message-prefix");
    assert_eq!(
        err_hits,
        vec![("pkg/errors.py".to_owned(), 3)],
        "expected only pkg/errors.py:3 EM102 error-message-prefix, got {err_hits:?}"
    );

    let col_hits = rule_hits(&issues, "untangle", "colliding-export");
    assert_eq!(
        col_hits.len(),
        1,
        "expected exactly 1 colliding-export finding for Plan, got {col_hits:?}"
    );
    assert!(
        col_hits[0].0 == "pkg/adequacy.py" || col_hits[0].0 == "pkg/bidding.py",
        "unexpected colliding-export file: {col_hits:?}"
    );

    let init_hits = rule_hits(&issues, "untangle", "unread-init-param");
    assert_eq!(
        init_hits,
        vec![("pkg/estimators.py".to_owned(), 6)],
        "expected only LeakyEstimator.dead_tol unread-init-param at line 6, got {init_hits:?}"
    );
}

#[test]
fn slice2_tier2_rules_boundary_table() {
    let issues = check_workspace(
        SLICE2_FILES,
        &[
            "python/dual-key-fallback",
            "python/staticmethod-namespace-class",
            "python/generic-verb-name",
            "python/symbol-alias",
            "untangle/dotted-symbol-alias",
            "python/pass-through-function",
            "python/vague-module-name",
            "untangle/reexport-compat-module",
        ],
    );

    let dkf = rule_hits(&issues, "python", "dual-key-fallback");
    assert_eq!(
        dkf.len(),
        4,
        "expected 4 dual-key-fallback hits (nested .get x2 + conditional in x2), got {dkf:?}"
    );

    let sbag = rule_hits(&issues, "python", "staticmethod-namespace-class");
    assert_eq!(
        sbag.len(),
        1,
        "expected 1 staticmethod-namespace-class hit (EWMACovarianceModel), got {sbag:?}"
    );

    let gvn = rule_hits(&issues, "python", "generic-verb-name");
    assert_eq!(
        gvn.len(),
        1,
        "expected 1 decorated generic-verb-name hit (@contextmanager def run), got {gvn:?}"
    );

    let sa = rule_hits(&issues, "python", "symbol-alias");
    assert_eq!(
        sa.len(),
        2,
        "expected 2 python/symbol-alias hits (TypeAlias + dotted empty subclass), got {sa:?}"
    );

    let dsa = rule_hits(&issues, "untangle", "dotted-symbol-alias");
    assert_eq!(
        dsa,
        vec![("pkg/telemetry.py".to_owned(), 8)],
        "expected only workspace-resolved dotted-symbol-alias, got {dsa:?}"
    );

    let ptf = rule_hits(&issues, "python", "pass-through-function");
    assert_eq!(
        ptf.len(),
        2,
        "expected 2 pass-through-function hits (@deprecated in __all__ + warn;return), got {ptf:?}"
    );

    let vmn = rule_hits(&issues, "python", "vague-module-name");
    assert_eq!(
        vmn,
        vec![("pkg/base.py".to_owned(), 1)],
        "expected only pkg/base.py in vague-module-name, got {vmn:?}"
    );

    let rcm = rule_hits(&issues, "untangle", "reexport-compat-module");
    assert_eq!(
        rcm,
        vec![("pkg/service.py".to_owned(), 1)],
        "expected only pkg/service.py in reexport-compat-module, got {rcm:?}"
    );
}

#[test]
fn slice3_getattr_shim_boundary_table() {
    let issues = check_workspace(SLICE3_FILES, &["python/module-getattr-shim"]);

    let mut hits = rule_hits(&issues, "python", "module-getattr-shim");
    hits.sort();
    assert_eq!(
        hits,
        vec![
            ("pkg/deprecated_init/__init__.py".to_owned(), 4),
            ("pkg/legacy_mod.py".to_owned(), 3),
        ],
        "expected only deprecated __init__ and non-__init__ __getattr__ shims, got {hits:?}"
    );
}
