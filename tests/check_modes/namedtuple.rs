use super::{TempDir, behavior, check, file, project, rows, write};

const RULE: &str = "python/record-without-namedtuple";

fn incompatible_records() -> TempDir {
    let dir = project("", &[]);
    for (name, decorator) in [
        ("eq", "dataclass(frozen=True, eq=False)"),
        (
            "keywords",
            "dataclass(frozen=True, slots=True, kw_only=True)",
        ),
        ("order", "dataclass(frozen=True, order=True)"),
        ("repr", "dataclass(frozen=True, repr=False)"),
        ("match_args", "dataclass(frozen=True, match_args=False)"),
        ("hash", "dataclass(frozen=True, unsafe_hash=True)"),
        (
            "weakref",
            "dataclass(frozen=True, slots=True, weakref_slot=True)",
        ),
        (
            "multiline",
            "dataclasses.dataclass(\n    frozen=True,\n    eq = False,\n)",
        ),
        ("attrs_eq", "attrs.frozen(eq=False)"),
        ("attrs_keywords", "attrs.frozen(kw_only=True)"),
        ("attrs_order", "attrs.frozen(order=True)"),
        ("attrs_repr", "attrs.frozen(repr=False)"),
        ("define", "attrs.define(frozen=True, eq=False)"),
        ("dynamic", "dataclass(frozen=True, **options)"),
    ] {
        write(
            dir.path(),
            &format!("{name}.py"),
            &format!("@{decorator}\nclass Record:\n    x: int\n"),
        );
    }
    for (name, fields) in [
        ("private", "_secret: int"),
        ("classvar", "x: ClassVar[int]"),
        ("separator", "x: int\n    marker: KW_ONLY\n    y: str"),
        (
            "wide",
            "a: int\n    b: str\n    c: int\n    d: int\n    e: int",
        ),
        ("array", "x: NDArray[np.float64]"),
        ("union", "x: np.ndarray | None"),
        ("frame", "x: pd.DataFrame"),
        ("series", "x: 'pd.Series[float]'"),
        ("list", "x: list[float]"),
        ("typing", "x: typing.List[float]"),
        ("optional", "x: Optional[list[float]]"),
        ("dict", "x: dict[str, int]"),
        ("set", "x: set[int]"),
        ("quoted", "x: 'numpy.typing.NDArray[np.float64]'"),
        ("empty", "def method(self):\n        local: int = 0"),
    ] {
        write(
            dir.path(),
            &format!("{name}.py"),
            &format!("@dataclass(frozen=True)\nclass Record:\n    {fields}\n"),
        );
    }
    dir
}

#[test]
fn skips_incompatible_records() {
    let dir = incompatible_records();
    let data = check(dir.path(), &[".", "--rule", RULE]);
    let reported: Vec<_> = rows(&data, "issues").iter().map(file).collect();
    assert!(reported.is_empty(), "unexpected warnings: {reported:?}");
}

#[test]
fn rewriter_rechecks_records_matched_by_a_broader_rule() {
    let dir = incompatible_records();
    let root = dir.path();
    write(root, "sgconfig.yml", "ruleDirs: [rules]\n");
    write(
        root,
        "xpd.yml",
        "packs:\n  - module: team\n    ruleDirs: [rules]\n    everyFile: true\n",
    );
    write(
        root,
        "rules/record.yml",
        "id: record
language: python
severity: warning
message: Check the record.
rule: { kind: class_definition }
metadata:
  fix: unsafe
  structuralFix: dataclass-to-named-tuple
",
    );
    write(
        root,
        "plain.py",
        "@dataclass(frozen=True)\nclass Record:\n    x: int\n",
    );
    let data = check(root, &[".", "--rule", "team/record"]);
    let fixable: Vec<_> = rows(&data, "issues")
        .iter()
        .filter(|issue| !issue["fix"].is_null())
        .map(file)
        .collect();
    assert_eq!(fixable, ["plain.py"]);
}

#[test]
fn keeps_default_attrs_options() {
    let dir = project(
        "",
        &[(
            "records.py",
            r"@attrs.frozen
class One:
    value: int

@attrs.frozen(eq=True, kw_only=False)
class Two:
    value: 'str'

@attrs.define(frozen=True, repr=True, order=False)
class Three:
    value: frozenset[int]
",
        )],
    );
    let data = check(dir.path(), &[".", "--rule", RULE]);
    let issues = rows(&data, "issues");
    assert_eq!(issues.len(), 3);
    assert!(issues.iter().all(|issue| issue["fix"] == "unsafe"));
}

#[test]
fn counts_only_direct_fields() {
    let dir = project(
        "",
        &[(
            "outer.py",
            r"@dataclass(frozen=True)
class Outer:
    a: int
    b: str
    c: float
    d: int

    class Inner:
        _hidden: list[int]

    def method(self):
        local: dict[str, int] = {}
",
        )],
    );
    let data = check(dir.path(), &[".", "--rule", RULE]);
    assert_eq!(rows(&data, "issues").len(), 1);
}

#[test]
fn imports_namedtuple_for_a_single_record() {
    let dir = project(
        "",
        &[(
            "record.py",
            "from dataclasses import dataclass\n\n@dataclass(frozen=True)\nclass Record:\n    x: int\n",
        )],
    );
    check(
        dir.path(),
        &[".", "--rule", RULE, "--fix", "--unsafe-fixes"],
    );
    behavior(
        dir.path(),
        "from record import Record\nassert Record(1) == (1,)",
    );
}

#[test]
fn preserves_other_imports_and_values() {
    let dir = project(
        "",
        &[(
            "record.py",
            r"from typing import NamedTuple
from dataclasses import field, dataclass
start, end = 1, 2

@dataclass(frozen=True)
class Range:
    first: int = start
    last: int = end
",
        )],
    );
    check(
        dir.path(),
        &[".", "--rule", RULE, "--fix", "--unsafe-fixes"],
    );
    behavior(
        dir.path(),
        "from record import Range, field\nassert Range() == (1, 2)",
    );
}

#[test]
fn fixes_scalar_records() {
    let dir = project(
        "",
        &[(
            "records.py",
            r#"from dataclasses import dataclass

@dataclass(frozen=True)
class One:
    x: int

@dataclass(frozen=True, slots=True)
class Two:
    x: int
    y: str

@dataclass(
    frozen=True,
    eq=True,
    order=False,
)
class Three:
    x: int
    y: str
    z: float

@dataclass(frozen=True, slots=True, kw_only=False, repr=True)
class Four:
    """A four field record."""
    x: int
    y: str
    z: float
    active: bool = True
"#,
        )],
    );
    let root = dir.path();
    let data = check(root, &[".", "--rule", RULE]);
    assert_eq!(rows(&data, "issues").len(), 4);
    let data = check(root, &[".", "--rule", RULE, "--fix", "--unsafe-fixes"]);
    assert!(rows(&data, "issues").is_empty(), "{data}");
    behavior(
        root,
        r"from records import One, Two, Three, Four
assert One(1) == (1,)
assert Two(1, 'a') == (1, 'a')
assert Three(1, 'a', 2.0) == (1, 'a', 2.0)
assert Four(1, 'a', 2.0) == (1, 'a', 2.0, True)",
    );
}

#[test]
fn ignores_commas_in_import_comments() {
    let dir = project(
        "",
        &[(
            "record.py",
            r"from typing import NamedTuple
from dataclasses import (
    dataclass  # a, b
    , field
)

@dataclass(frozen=True)
class Record:
    x: int
",
        )],
    );
    check(
        dir.path(),
        &[".", "--rule", RULE, "--fix", "--unsafe-fixes"],
    );
    behavior(
        dir.path(),
        "from record import Record, field\nassert Record(1) == (1,)",
    );
}
