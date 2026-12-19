use super::{check, project, rows};

#[test]
fn surname_reference_paths_flags_cited_surnames_and_respects_allowed_names() {
    let dir = project(
        r#"[project]
name = "surnamedemo"
version = "0.1.0"

[tool.xpd.references]
name-paths = ["src", "tests"]
title-acronym-paths = ["src"]
surname-reference-paths = ["src"]
allowed-names = ["boiteux_allowed", "newbery"]
"#,
        &[
            (
                "src/demo/models.py",
                r#"'''Capacity and pricing models.

References
----------
- Cramton & Stoft (2006), "MSTL: Market Structure."
- Boiteux (1960), *Peak-Load Pricing*.
- Thomaßen & Brückner (2024), *The Energy Journal*.
Bandara, K., Hyndman, R. J., & Bergmeir, C. (2021). 'MSTL.'
Newbery, D. (2023). 'Renewable Support.'
Zuo, J. et al. (2026). 'Investment.'
Alpha and Billion-Dollar Capacity in Gold Futures (2015).
'''

from typing import Literal


def cramton_bid(x: float) -> float:
    return x


def thomassen_spread(x: float) -> float:
    return x


def bandara_decomp(x: float) -> float:
    return x


def mstl_trend(x: float) -> float:
    return x


def boiteux_allowed(x: float) -> float:
    return x


def newbery_floor(x: float) -> float:
    return x


def zuo_short_name(x: float) -> float:
    return x


def alpha_clean(mode: Literal["boiteux", "clean"]) -> str:
    return mode
"#,
            ),
            (
                "tests/test_models.py",
                r"def test_cramton_behavior() -> None:
    assert True


def test_clean_behavior() -> None:
    assert True
",
            ),
        ],
    );
    let data = check(
        dir.path(),
        &["src", "tests", "--rule", "python/source-derived-name"],
    );
    let messages: Vec<&str> = rows(&data, "issues")
        .iter()
        .map(|issue| issue["message"].as_str().unwrap())
        .collect();
    for (needle, expected) in [
        ("`cramton_bid`", true),
        ("`thomassen_spread`", true),
        ("`bandara_decomp`", true),
        ("`mstl_trend`", true),
        ("`boiteux`", true),
        ("`test_cramton_behavior`", true),
        ("`boiteux_allowed`", false),
        ("`newbery_floor`", false),
        ("`zuo_short_name`", false),
        ("`alpha_clean`", false),
        ("`test_clean_behavior`", false),
    ] {
        assert_eq!(
            messages.iter().any(|msg| msg.contains(needle)),
            expected,
            "{needle}: {messages:?}"
        );
    }
}

#[test]
fn surname_reference_paths_omitted_keeps_backwards_compatibility() {
    let dir = project(
        r#"[project]
name = "compatdemo"
version = "0.1.0"

[tool.xpd.references]
name-paths = ["src"]
title-acronym-paths = ["src"]
"#,
        &[(
            "src/demo/models.py",
            r#"'''Models.

References
----------
- Cramton & Stoft (2006), "MSTL: Market Structure."
'''


def cramton_bid(x: float) -> float:
    return x


def mstl_trend(x: float) -> float:
    return x
"#,
        )],
    );
    let data = check(dir.path(), &["src", "--rule", "python/source-derived-name"]);
    let messages: Vec<&str> = rows(&data, "issues")
        .iter()
        .map(|issue| issue["message"].as_str().unwrap())
        .collect();
    assert!(
        messages.iter().any(|msg| msg.contains("`mstl_trend`")),
        "{messages:?}"
    );
    assert!(
        !messages.iter().any(|msg| msg.contains("`cramton_bid`")),
        "{messages:?}"
    );
}
