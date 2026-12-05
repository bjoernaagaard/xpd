//! Typed `StrictCore` specification synthesized from the Ruff, `ty`, pytest, and packaging standards.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use super::config::Overlay;

/// Pinned Ruff release matching `mise.toml`.
pub const RUFF_RELEASE: &str = "0.17.6";
/// Pinned `ty` release matching `mise.toml`.
pub const TY_RELEASE: &str = "1.1.0";
/// Pinned `pytest` release.
pub const PYTEST_RELEASE: &str = "9.2.0";
/// Minimum `uv` release matching `mise.toml`.
pub const UV_RELEASE: &str = "0.13.12";

/// Bounded Ruff version specification written to `[tool.ruff].required-version` and `[dependency-groups].dev`.
pub const RUFF_VERSION_SPEC: &str = ">=0.17.6,<0.18";
/// Bounded `ty` version specification written to `[dependency-groups].dev`.
pub const TY_VERSION_SPEC: &str = ">=1.1.0";
/// Bounded `pytest` version specification written to `[dependency-groups].dev`.
pub const PYTEST_VERSION_SPEC: &str = ">=9.2.0";

/// External Python checkers managed by `xpd doctor` and `xpd fix`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Tool {
    Ruff,
    Ty,
    Pytest,
}

impl Tool {
    /// Lowercase CLI and configuration table name.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Ruff => "ruff",
            Self::Ty => "ty",
            Self::Pytest => "pytest",
        }
    }

    /// Target release version verified for this tool.
    pub const fn pinned(self) -> &'static str {
        match self {
            Self::Ruff => RUFF_RELEASE,
            Self::Ty => TY_RELEASE,
            Self::Pytest => PYTEST_RELEASE,
        }
    }
}

/// Canonical Ruff configuration synthesized from `definitive_ruff.toml` plus `ty` and pytest seams.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "mirrors distinct Ruff TOML boolean configuration keys"
)]
pub struct RuffSpec {
    pub line_length: i64,
    pub indent_width: i64,
    pub required_version: String,
    pub fix: bool,
    pub unsafe_fixes: bool,
    pub force_exclude: bool,
    pub respect_gitignore: bool,
    pub select: Vec<String>,
    pub preview: bool,
    pub explicit_preview_rules: bool,
    pub dummy_variable_rgx: String,
    pub extend_select: Vec<String>,
    pub ignore: Vec<String>,
    pub unfixable: Vec<String>,
    pub pydocstyle_convention: String,
    pub mypy_init_return: bool,
    pub ignore_variadic_names: bool,
    pub ban_relative_imports: String,
    pub banned_api: BTreeMap<String, String>,
    pub per_file_ignores: BTreeMap<String, Vec<String>>,
    pub format_preview: bool,
    pub quote_style: String,
    pub indent_style: String,
    pub nested_string_quote_style: String,
    pub skip_magic_trailing_comma: bool,
    pub line_ending: String,
    pub docstring_code_format: bool,
    pub docstring_code_line_length: String,
}

/// One scoped `[[tool.ty.overrides]]` entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TyOverride {
    pub include: Vec<String>,
    pub rules: BTreeMap<String, String>,
}

/// Canonical `ty 1.1.0` configuration synthesized from `universal-core.ty.toml` and overlays.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TySpec {
    pub error_on_warning: bool,
    pub respect_type_ignore_comments: bool,
    pub return_type_inference: Option<String>,
    pub strict_generic_narrowing: Option<bool>,
    pub strict_equality_semantics: Option<bool>,
    pub project_manager_project: Option<String>,
    pub project_manager_script: Option<String>,
    pub baseline: Option<String>,
    pub rules: BTreeMap<String, String>,
    pub overrides: Vec<TyOverride>,
}

/// Canonical `pytest 9.2.0` configuration synthesized from the testing standard plus Rev-7 `F1`/`F2`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PytestSpec {
    pub minversion: String,
    pub strict: bool,
    pub empty_parameter_set_mark: String,
    pub filterwarnings_required: Vec<String>,
    pub markers_required: Vec<String>,
    pub default_testpaths: Vec<String>,
    pub required_addopts: Vec<String>,
    pub forbidden_addopts: Vec<String>,
    pub forbidden_settings: Vec<String>,
    pub forbidden_false_settings: Vec<String>,
    pub forbidden_empty_param_marks: Vec<String>,
    pub forbidden_plugins: Vec<String>,
    pub test_sleep_banned_api: BTreeMap<String, String>,
    pub conftest_guard_source: String,
}

/// Canonical `uv` packaging and dependency-group policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "mirrors independent packaging requirement switches across overlays"
)]
pub struct PackagingSpec {
    pub backend: Option<Overlay>,
    pub python_floor: String,
    pub exclude_newer: String,
    pub index_strategy: String,
    pub default_groups: Vec<String>,
    pub dev_requirements: BTreeMap<String, String>,
    pub extra_groups: BTreeMap<String, Vec<String>>,
    pub require_pep639_license: bool,
    pub require_urls: bool,
    pub require_py_typed: bool,
    pub uv_source_include: Vec<String>,
    pub uv_environments: Vec<String>,
    pub tool_only_pyproject: bool,
    pub require_container_files: bool,
}

/// Complete composed specification evaluated against a repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct EffectiveSpec {
    pub pins: BTreeMap<String, String>,
    pub overlays: BTreeSet<Overlay>,
    pub ruff: RuffSpec,
    pub ty: TySpec,
    pub pytest: PytestSpec,
    pub packaging: PackagingSpec,
    pub bench_hints: Vec<String>,
    pub advice_notes: Vec<String>,
}

/// Expands to the managed monkeypatch guard functions appended after merged `conftest.py` imports.
macro_rules! conftest_guard_body {
    () => {
        "\
def forbid_monkeypatch(target: str) -> NoReturn:
    message = f\"{target}: test policy forbids the monkeypatch fixture\"
    raise pytest.UsageError(message)


def pytest_collection_modifyitems(items: list[pytest.Item]) -> None:
    for item in items:
        if isinstance(item, pytest.Function) and \"monkeypatch\" in item.fixturenames:
            forbid_monkeypatch(item.nodeid)


def pytest_fixture_setup(fixturedef: pytest.FixtureDef[object]) -> None:
    if fixturedef.argname == \"monkeypatch\":
        forbid_monkeypatch(fixturedef.argname)
"
    };
}

/// Managed guard functions (public `forbid_monkeypatch` plus both pytest hooks) without imports.
pub const CONFTEST_GUARD_BODY: &str = conftest_guard_body!();

/// Baseline `tests/conftest.py` `monkeypatch` blocker from the testing standard.
pub const CONFTEST_MONKEYPATCH_GUARD: &str = concat!(
    "from typing import NoReturn\n\nimport pytest\n\n\n",
    conftest_guard_body!()
);

/// Required marker strings checked inside `<test_dir>/conftest.py`.
pub const CONFTEST_REQUIRED_MARKERS: &[&str] = &[
    "def forbid_monkeypatch",
    "pytest_collection_modifyitems",
    "pytest_fixture_setup",
];

/// Builds the base `StrictCore` specification before any composable overlays are applied.
pub fn strict_core() -> EffectiveSpec {
    let mut pins = BTreeMap::new();
    pins.insert("ruff".to_owned(), RUFF_RELEASE.to_owned());
    pins.insert("ty".to_owned(), TY_RELEASE.to_owned());
    pins.insert("pytest".to_owned(), PYTEST_RELEASE.to_owned());
    pins.insert("uv".to_owned(), UV_RELEASE.to_owned());

    EffectiveSpec {
        pins,
        overlays: BTreeSet::new(),
        ruff: strict_ruff(),
        ty: strict_ty(),
        pytest: strict_pytest(),
        packaging: strict_packaging(),
        bench_hints: Vec::new(),
        advice_notes: Vec::new(),
    }
}

fn strict_ruff_banned_api() -> BTreeMap<String, String> {
    let mut banned_api = BTreeMap::new();
    for (api, msg) in [
        (
            "unittest",
            "Use pytest for a real end-to-end, property, or differential test.",
        ),
        (
            "unittest.mock",
            "Test policy forbids mocks; exercise the real code and dependencies.",
        ),
        (
            "mock",
            "Test policy forbids mocks; exercise the real code and dependencies.",
        ),
        (
            "pytest_mock",
            "Test policy forbids mocks; exercise the real code and dependencies.",
        ),
        (
            "pytest.MonkeyPatch",
            "Test policy forbids monkeypatch; pass explicit args or env.",
        ),
        (
            "_pytest.monkeypatch",
            "Test policy forbids monkeypatch; pass explicit args or env.",
        ),
        (
            "pytest_socket",
            "Exercise the real configured service when a flow needs the network.",
        ),
        ("flaky", "Fix the flaky test or remove it and record why."),
        (
            "pytest.mark.flaky",
            "Fix the flaky test or remove it and record why.",
        ),
        (
            "pytest.mark.repeat",
            "Run the test once and fix the cause of any instability.",
        ),
        (
            "pytest.mark.skip",
            "Fix or remove the test, or use skipif for platform gaps.",
        ),
        (
            "pytest.skip",
            "Fix or remove the test, or use skipif for platform gaps.",
        ),
        (
            "pytest.importorskip",
            "Fix or remove the test; never skip silently on missing imports.",
        ),
        (
            "pytest.xfail",
            "Fix or remove the failing test; never xfail imperatively.",
        ),
        (
            "typing.cast",
            "Fix the type at its source or narrow at runtime instead of cast.",
        ),
        (
            "typing_extensions.cast",
            "Fix the type at its source or narrow at runtime instead of cast.",
        ),
        ("toml", "Use stdlib tomllib for TOML reads."),
        ("tomli", "Use stdlib tomllib for TOML reads."),
    ] {
        banned_api.insert(api.to_owned(), msg.to_owned());
    }
    banned_api
}

fn strict_ruff() -> RuffSpec {
    let extend_select = [
        "B901", "B909", "PLC2701", "PLE0211", "PLE1141", "PLE4703", "PLW0244", "PYI033", "RUF027",
        "RUF029", "RUF045", "RUF066", "RUF073", "RUF074", "RUF075", "RUF077", "RUF202",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();

    let ignore = [
        "COM812", "E501", "CPY", "D1", "D401", "EM", "TRY003", "TD", "C901", "PLR0912", "PLR0913",
        "PLR0915", "PLR0917", "PLR2004", "ANN401", "TC001", "TC002", "TC003", "FBT003", "S603",
        "S607",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();

    let banned_api = strict_ruff_banned_api();

    let mut per_file_ignores = BTreeMap::new();
    per_file_ignores.insert(
        "{tests,e2e}/**/*.py".to_owned(),
        vec!["S101".to_owned(), "INP001".to_owned()],
    );
    per_file_ignores.insert("test_*.py".to_owned(), vec!["S101".to_owned()]);
    per_file_ignores.insert("*_test.py".to_owned(), vec!["S101".to_owned()]);
    per_file_ignores.insert(
        "scripts/**/*.py".to_owned(),
        vec!["INP001".to_owned(), "T20".to_owned()],
    );

    RuffSpec {
        line_length: 100,
        indent_width: 4,
        required_version: RUFF_VERSION_SPEC.to_owned(),
        fix: false,
        unsafe_fixes: false,
        force_exclude: true,
        respect_gitignore: true,
        select: vec!["ALL".to_owned()],
        preview: true,
        explicit_preview_rules: true,
        dummy_variable_rgx: "^_$".to_owned(),
        extend_select,
        ignore,
        unfixable: vec!["E711".to_owned()],
        pydocstyle_convention: "pep257".to_owned(),
        mypy_init_return: true,
        ignore_variadic_names: true,
        ban_relative_imports: "all".to_owned(),
        banned_api,
        per_file_ignores,
        format_preview: false,
        quote_style: "double".to_owned(),
        indent_style: "space".to_owned(),
        nested_string_quote_style: "alternating".to_owned(),
        skip_magic_trailing_comma: false,
        line_ending: "auto".to_owned(),
        docstring_code_format: true,
        docstring_code_line_length: "dynamic".to_owned(),
    }
}

fn strict_ty() -> TySpec {
    let mut rules = BTreeMap::new();
    for (rule, level) in [
        ("blanket-ignore-comment", "error"),
        ("unused-ignore-comment", "error"),
        ("invalid-ignore-comment", "error"),
        ("unknown-rule-in-ignore-comment", "error"),
        ("renamed-rule-in-ignore-comment", "error"),
        ("unused-awaitable", "error"),
        ("suspicious-type-is-narrowing", "error"),
        ("redundant-cast", "error"),
        ("disjoint-cast", "error"),
        ("missing-type-argument", "warn"),
        ("possibly-unresolved-reference", "warn"),
        ("missing-direct-dependency", "warn"),
    ] {
        rules.insert(rule.to_owned(), level.to_owned());
    }

    let mut stub_rules = BTreeMap::new();
    stub_rules.insert("useless-overload-body".to_owned(), "ignore".to_owned());
    let overrides = vec![TyOverride {
        include: vec!["*.pyi".to_owned(), "**/*.pyi".to_owned()],
        rules: stub_rules,
    }];

    TySpec {
        error_on_warning: false,
        respect_type_ignore_comments: false,
        return_type_inference: None,
        strict_generic_narrowing: None,
        strict_equality_semantics: None,
        project_manager_project: Some("uv".to_owned()),
        project_manager_script: None,
        baseline: None,
        rules,
        overrides,
    }
}

fn strict_pytest() -> PytestSpec {
    let mut test_sleep_banned_api = BTreeMap::new();
    for api in ["time.sleep", "asyncio.sleep", "anyio.sleep", "trio.sleep"] {
        test_sleep_banned_api.insert(
            api.to_owned(),
            "Test policy forbids sleep in tests; wait on a real condition or event.".to_owned(),
        );
    }

    PytestSpec {
        minversion: "9.2".to_owned(),
        strict: true,
        empty_parameter_set_mark: "fail_at_collect".to_owned(),
        filterwarnings_required: vec!["error".to_owned()],
        markers_required: vec![
            "e2e: drives a full user flow".to_owned(),
            "differential: compares outputs against an independent reference".to_owned(),
        ],
        default_testpaths: vec!["tests".to_owned()],
        required_addopts: vec![
            "-ra".to_owned(),
            "--import-mode=importlib".to_owned(),
            "-p".to_owned(),
            "no:doctest".to_owned(),
        ],
        forbidden_addopts: [
            "--reruns",
            "--reruns-delay",
            "--count",
            "--repeat-scope",
            "--allow-hosts",
            "--cov",
            "--cov-fail-under",
            "-n",
            "--numprocesses",
            "--dist",
            "--doctest-glob",
            "--doctest-modules",
            "--disable-socket",
            "--force-enable-socket",
            "--allow-unix-socket",
            "--disable-warnings",
            "--disable-pytest-warnings",
            "-W",
            "--pythonwarnings",
            "--strict-markers",
            "--strict-config",
            "--snapshot-update",
            "--noconftest",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect(),
        forbidden_settings: [
            "reruns",
            "reruns_delay",
            "doctest_optionflags",
            "doctest_encoding",
            "disable_test_id_escaping_and_forfeit_all_rights_to_community_support",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect(),
        forbidden_false_settings: [
            "strict",
            "strict_config",
            "strict_markers",
            "strict_parametrization_ids",
            "strict_xfail",
            "xfail_strict",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect(),
        forbidden_empty_param_marks: vec!["skip".to_owned(), "xfail".to_owned()],
        forbidden_plugins: [
            "pytest-rerunfailures",
            "flaky",
            "pytest-mock",
            "pytest-repeat",
            "pytest-socket",
            "mock",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect(),
        test_sleep_banned_api,
        conftest_guard_source: CONFTEST_MONKEYPATCH_GUARD.to_owned(),
    }
}

fn strict_packaging() -> PackagingSpec {
    let mut dev_requirements = BTreeMap::new();
    dev_requirements.insert("ruff".to_owned(), format!("ruff{RUFF_VERSION_SPEC}"));
    dev_requirements.insert("ty".to_owned(), format!("ty{TY_VERSION_SPEC}"));
    dev_requirements.insert("pytest".to_owned(), format!("pytest{PYTEST_VERSION_SPEC}"));

    PackagingSpec {
        backend: Some(Overlay::UvBuild),
        python_floor: ">=3.14".to_owned(),
        exclude_newer: "3 days".to_owned(),
        index_strategy: "first-index".to_owned(),
        default_groups: vec!["dev".to_owned()],
        dev_requirements,
        extra_groups: BTreeMap::new(),
        require_pep639_license: false,
        require_urls: false,
        require_py_typed: false,
        uv_source_include: Vec::new(),
        uv_environments: Vec::new(),
        tool_only_pyproject: false,
        require_container_files: false,
    }
}

/// Minimal Python snippet exercising one API banned by `xpd doctor` strict core.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DoctorApiProbe {
    pub api: &'static str,
    pub reason: &'static str,
    pub path: &'static str,
    pub source: &'static str,
    pub target_line: usize,
}

const DOCTOR_BANNED_API_PROBES: &[DoctorApiProbe] = &[
    DoctorApiProbe {
        api: "unittest",
        reason: "Use pytest for a real end-to-end, property, or differential test.",
        path: "tests/test_probe.py",
        source: "import unittest\nclass T(unittest.TestCase):\n    pass\n",
        target_line: 1,
    },
    DoctorApiProbe {
        api: "unittest.mock",
        reason: "Test policy forbids mocks; exercise the real code and dependencies.",
        path: "tests/test_probe.py",
        source: "from unittest.mock import patch\n",
        target_line: 1,
    },
    DoctorApiProbe {
        api: "mock",
        reason: "Test policy forbids mocks; exercise the real code and dependencies.",
        path: "tests/test_probe.py",
        source: "import mock\n",
        target_line: 1,
    },
    DoctorApiProbe {
        api: "pytest_mock",
        reason: "Test policy forbids mocks; exercise the real code and dependencies.",
        path: "tests/test_probe.py",
        source: "import pytest_mock\n",
        target_line: 1,
    },
    DoctorApiProbe {
        api: "pytest.MonkeyPatch",
        reason: "Test policy forbids monkeypatch; pass explicit args or env.",
        path: "tests/test_probe.py",
        source: "import pytest\ndef test_x(mp: pytest.MonkeyPatch) -> None:\n    pass\n",
        target_line: 2,
    },
    DoctorApiProbe {
        api: "_pytest.monkeypatch",
        reason: "Test policy forbids monkeypatch; pass explicit args or env.",
        path: "tests/test_probe.py",
        source: "import _pytest.monkeypatch\n",
        target_line: 1,
    },
    DoctorApiProbe {
        api: "pytest_socket",
        reason: "Exercise the real configured service when a flow needs the network.",
        path: "tests/test_probe.py",
        source: "import pytest_socket\n",
        target_line: 1,
    },
    DoctorApiProbe {
        api: "flaky",
        reason: "Fix the flaky test or remove it and record why.",
        path: "tests/test_probe.py",
        source: "from flaky import flaky\n@flaky\ndef test_x() -> None:\n    pass\n",
        target_line: 2,
    },
    DoctorApiProbe {
        api: "pytest.mark.flaky",
        reason: "Fix the flaky test or remove it and record why.",
        path: "tests/test_probe.py",
        source: "import pytest\n@pytest.mark.flaky(reruns=2)\ndef test_x() -> None:\n    pass\n",
        target_line: 2,
    },
    DoctorApiProbe {
        api: "pytest.mark.repeat",
        reason: "Run the test once and fix the cause of any instability.",
        path: "tests/test_probe.py",
        source: "import pytest\n@pytest.mark.repeat(3)\ndef test_x() -> None:\n    pass\n",
        target_line: 2,
    },
    DoctorApiProbe {
        api: "pytest.mark.skip",
        reason: "Fix or remove the test, or use skipif for platform gaps.",
        path: "tests/test_probe.py",
        source: "import pytest\n@pytest.mark.skip(reason='later')\ndef test_x() -> None:\n    pass\n",
        target_line: 2,
    },
    DoctorApiProbe {
        api: "pytest.skip",
        reason: "Fix or remove the test, or use skipif for platform gaps.",
        path: "tests/test_probe.py",
        source: "import pytest\ndef test_x() -> None:\n    pytest.skip('later')\n",
        target_line: 3,
    },
    DoctorApiProbe {
        api: "pytest.importorskip",
        reason: "Fix or remove the test; never skip silently on missing imports.",
        path: "tests/test_probe.py",
        source: "import pytest\ndef test_x() -> None:\n    pytest.importorskip('foo')\n",
        target_line: 3,
    },
    DoctorApiProbe {
        api: "pytest.xfail",
        reason: "Fix or remove the failing test; never xfail imperatively.",
        path: "tests/test_probe.py",
        source: "import pytest\ndef test_x() -> None:\n    pytest.xfail('broken')\n",
        target_line: 3,
    },
    DoctorApiProbe {
        api: "typing.cast",
        reason: "Fix the type at its source or narrow at runtime instead of cast.",
        path: "probe.py",
        source: "import typing\ndef f(x: object) -> int:\n    return typing.cast(int, x)\n",
        target_line: 3,
    },
    DoctorApiProbe {
        api: "typing.cast",
        reason: "Fix the type at its source or narrow at runtime instead of cast.",
        path: "probe.py",
        source: "from typing import cast\ndef f(x: object) -> int:\n    return cast(int, x)\n",
        target_line: 3,
    },
    DoctorApiProbe {
        api: "typing_extensions.cast",
        reason: "Fix the type at its source or narrow at runtime instead of cast.",
        path: "probe.py",
        source: "import typing_extensions\ndef f(x: object) -> int:\n    return typing_extensions.cast(int, x)\n",
        target_line: 3,
    },
    DoctorApiProbe {
        api: "toml",
        reason: "Use stdlib tomllib for TOML reads.",
        path: "probe.py",
        source: "import toml\ndata = toml.loads('a = 1')\n",
        target_line: 1,
    },
    DoctorApiProbe {
        api: "toml",
        reason: "Use stdlib tomllib for TOML reads.",
        path: "probe.py",
        source: "import toml\ndata = toml.loads('a = 1')\n",
        target_line: 2,
    },
    DoctorApiProbe {
        api: "tomli",
        reason: "Use stdlib tomllib for TOML reads.",
        path: "probe.py",
        source: "import tomli\ndata = tomli.loads('a = 1')\n",
        target_line: 1,
    },
    DoctorApiProbe {
        api: "time.sleep",
        reason: "Test policy forbids sleep in tests; wait on a real condition or event.",
        path: "tests/test_probe.py",
        source: "import time\ndef test_x() -> None:\n    time.sleep(0.1)\n",
        target_line: 3,
    },
    DoctorApiProbe {
        api: "asyncio.sleep",
        reason: "Test policy forbids sleep in tests; wait on a real condition or event.",
        path: "tests/test_probe.py",
        source: "import asyncio\nasync def test_x() -> None:\n    await asyncio.sleep(0.1)\n",
        target_line: 3,
    },
    DoctorApiProbe {
        api: "anyio.sleep",
        reason: "Test policy forbids sleep in tests; wait on a real condition or event.",
        path: "tests/test_probe.py",
        source: "import anyio\nasync def test_x() -> None:\n    await anyio.sleep(0.1)\n",
        target_line: 3,
    },
    DoctorApiProbe {
        api: "trio.sleep",
        reason: "Test policy forbids sleep in tests; wait on a real condition or event.",
        path: "tests/test_probe.py",
        source: "import trio\nasync def test_x() -> None:\n    await trio.sleep(0.1)\n",
        target_line: 3,
    },
];

/// Shared probe table for every API banned by `strict_core().ruff.banned_api` and
/// `strict_core().pytest.test_sleep_banned_api`, reused by `xtask check-rule-admission`
/// and `xpd rules new`.
#[must_use]
pub fn doctor_banned_api_probes() -> &'static [DoctorApiProbe] {
    DOCTOR_BANNED_API_PROBES
}
