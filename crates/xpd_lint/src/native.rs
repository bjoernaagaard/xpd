//! Rules that Rust code checks.

use xpd_python::{SynKind, SyntaxView};

/// What every rule says about itself, however it finds its matches.
pub trait Rule {
    /// The rule as `<pack>/<rule>`.
    fn id(&self) -> &str;
}

/// A rule that Rust code checks. [`Linter::scan_with`](crate::Linter::scan_with) calls it in the
/// same pass that runs the compiled documents.
pub trait NativeRule: Rule + Sync {
    /// The kinds of the nodes that [`NativeRule::check`] wants to see.
    fn kinds(&self) -> &[SynKind];

    /// Whether the rule matches at `node`.
    fn check(&self, node: u32, view: &SyntaxView, source: &str) -> bool;
}

/// A node where a [`NativeRule`] matches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NativeMatch {
    /// The position of the rule in the list that the scan got.
    pub rule: usize,
    pub node: u32,
}
