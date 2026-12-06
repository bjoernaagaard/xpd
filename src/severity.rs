//! Diagnostic severity levels (`error`, `warning`, `info`, `hint`) and ordering.

use std::fmt;

use clap::{ValueEnum, builder::PossibleValue};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) enum Severity {
    Off,
    Hint,
    Info,
    Warning,
    Error,
}

impl Severity {
    const SELECTABLE: [Self; 4] = [Self::Error, Self::Warning, Self::Info, Self::Hint];

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Info => "info",
            Self::Hint => "hint",
            Self::Off => "off",
        }
    }

    pub(crate) fn parse(text: &str) -> Result<Self, String> {
        Self::SELECTABLE
            .into_iter()
            .find(|severity| severity.as_str() == text)
            .ok_or_else(|| format!("{text} is not error, warning, info or hint"))
    }
}

impl ValueEnum for Severity {
    fn value_variants<'a>() -> &'a [Self] {
        &Self::SELECTABLE
    }

    fn to_possible_value(&self) -> Option<PossibleValue> {
        (*self != Self::Off).then(|| PossibleValue::new(self.as_str()))
    }
}

impl fmt::Display for Severity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl From<&ast_grep_config::Severity> for Severity {
    fn from(severity: &ast_grep_config::Severity) -> Self {
        match severity {
            ast_grep_config::Severity::Off => Self::Off,
            ast_grep_config::Severity::Hint => Self::Hint,
            ast_grep_config::Severity::Info => Self::Info,
            ast_grep_config::Severity::Warning => Self::Warning,
            ast_grep_config::Severity::Error => Self::Error,
        }
    }
}
