//! Generic token and rule-pack naming helpers shared between `build.rs` and runtime search.

pub(crate) const OWN_PACK: &str = "xpd";

pub(crate) type RuleSymbol<'a> = (&'a str, &'a str, &'a str, TransformerMethods);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum TransformerMethods {
    Present,
    Absent,
}

/// Pack names become Python identifiers in the import gate.
pub(crate) fn is_module_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// The public module containing an indexed function or class.
pub(crate) fn public_module<'a>(package: &'a str, symbol: &'a str) -> &'a str {
    symbol
        .rsplit_once('.')
        .map_or(package, |(module, _)| module)
}

pub(crate) fn transformer_methods<'a>(
    methods: impl Iterator<Item = &'a str>,
) -> TransformerMethods {
    let mut fits = false;
    let mut transforms = false;
    let mut fit_transforms = false;
    let mut updates = false;
    for method in methods {
        match method {
            "fit" => fits = true,
            "transform" | "transform_train" => transforms = true,
            "fit_transform" => fit_transforms = true,
            "update" => updates = true,
            _ => {}
        }
    }
    if fit_transforms || (transforms && (fits || updates)) {
        TransformerMethods::Present
    } else {
        TransformerMethods::Absent
    }
}

/// Whether a token occurs in nearly every Python file, so a group of only it filters nothing.
pub(crate) fn is_generic_token(token: &str) -> bool {
    matches!(
        token,
        "in" | "is"
            | "or"
            | "as"
            | "if"
            | "for"
            | "not"
            | "and"
            | "def"
            | "from"
            | "import"
            | "return"
            | "with"
            | "True"
            | "False"
            | "None"
            | "self"
            | "df"
            | "np"
            | "pd"
            | "plt"
            | "fig"
            | "ax"
            | "fit"
            | "get"
            | "set"
            | "len"
            | "str"
            | "int"
            | "list"
            | "dict"
            | "range"
    )
}
