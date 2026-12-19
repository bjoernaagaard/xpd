use std::collections::BTreeSet;

use super::{PythonString, extract_first_author_surnames, fold_ascii_letters};

type SurnameRow = (&'static str, &'static str, &'static [&'static str]);

const SURNAME_ROWS: &[SurnameRow] = &[
    (
        "bullet citations with ampersand and single author",
        "- Cramton & Stoft (2006), *Capacity Markets*.\n- Boiteux (1960), *Peak-Load Pricing*.",
        &["boiteux", "cramton"],
    ),
    (
        "star bullet and year letter suffix",
        "* Joskow (2008a), *Capacity Payments*.\n* Joskow (2008b), *Market Design*.",
        &["joskow"],
    ),
    (
        "initials and short surname filtered below four chars",
        "Newbery, D. (2023). 'Renewable Support.'\nZuo, J. et al. (2026). 'Investment.'",
        &["newbery"],
    ),
    (
        "hyphenated initials and multi-author comma and ampersand",
        "Borenstein, S., Bushnell, J.-B. & Wolak, F. A. (2002), *AER*.",
        &["borenstein"],
    ),
    (
        "accent folding sharp s and umlaut",
        "- Thomaßen & Brückner (2024), *The Energy Journal*.\n- Brückner (2022), *Working Paper*.",
        &["bruckner", "thomaen"],
    ),
    (
        "apostrophe curly quote and hyphen in surnames",
        "- O'Neill (2005), *Operations Research*.\n- D\u{2019}Aertrycke & Smeers (2013), *EJOR*.\n- Ruiz-Gomez and Conejo (2012), *IEEE TPS*.",
        &["daertrycke", "oneill", "ruizgomez"],
    ),
    (
        "rst numbered references",
        ".. [1] Weron, R. (2014). 'Electricity price forecasting.'\n.. [2] Ziel & Weron (2018), *Energy Economics*.",
        &["weron", "ziel"],
    ),
    (
        "option prefix citation",
        "``marginal``: Hogan (1992), *Contract Networks*.\n``nodal``: Schweppe et al. (1988), *Spot Pricing*.",
        &["hogan", "schweppe"],
    ),
    (
        "semicolon separated citations on one line",
        "Allaz & Vila (1993); Green (1999); Bessembinder and Lemmon (2002).",
        &["allaz", "bessembinder", "green"],
    ),
    (
        "paper title not treated as surname",
        "Alpha and Billion-Dollar Capacity in Gold Futures (2015).",
        &[],
    ),
    (
        "year outside 1900-2099 ignored",
        "- Cournot (1838), *Recherches*.",
        &[],
    ),
];

#[test]
fn extract_first_author_surnames_boundary_table() {
    for &(label, text, expected) in SURNAME_ROWS {
        let want: BTreeSet<String> = expected.iter().map(|&s| s.to_owned()).collect();
        assert_eq!(extract_first_author_surnames(text), want, "{label}");
    }
}

#[test]
fn fold_ascii_letters_boundary_table() {
    for &(label, raw, expected) in &[
        ("plain ascii", "Cramton", "cramton"),
        ("sharp s dropped after nfkd", "Thomaßen", "thomaen"),
        ("umlaut folded to base letter", "Brückner", "bruckner"),
        (
            "acute accent and hyphen stripped",
            "Gómez-Expósito",
            "gomezexposito",
        ),
        (
            "curly apostrophe stripped",
            "D\u{2019}Aertrycke",
            "daertrycke",
        ),
        ("ascii apostrophe stripped", "O'Neill", "oneill"),
    ] {
        assert_eq!(fold_ascii_letters(raw), expected, "{label}");
    }
}

#[test]
fn docstring_collection_matches_python_scopes() {
    let source = r#"
"""Module doc.

References
----------
- Boiteux (1960), *Peak-Load Pricing*.
"""


class Estimator:
    """Class doc.

    References
    ----------
    - Cramton & Stoft (2006), *Capacity Markets*.
    """

    async def fit(self):
        """Async method doc.

        References
        ----------
        - Weron (2014), *Forecasting*.
        """
        if True:
            """Not a docstring.

            References
            ----------
            - IgnoredAuthor (2020), *Ignored*.
            """
        return self


def helper():
    (
        "Concatenated doc.\n\n"
        "References\n"
        "----------\n"
        "- Hogan (1992), *Networks*.\n"
    )
    return 1
"#;
    let parsed = crate::syntax::parse(source);
    let docs: Vec<String> = parsed
        .root()
        .dfs()
        .filter(crate::python_ast::is_docstring)
        .filter_map(|node| PythonString::read(&node))
        .map(|doc| doc.value)
        .collect();
    assert_eq!(
        docs.len(),
        4,
        "module, class, async method, and parenthesized concatenated docstrings"
    );
    let combined = docs.join("\n");
    assert!(combined.contains("Boiteux"));
    assert!(combined.contains("Cramton"));
    assert!(combined.contains("Weron"));
    assert!(combined.contains("Hogan"));
    assert!(!combined.contains("IgnoredAuthor"));
}
