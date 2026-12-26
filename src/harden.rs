//! Single-file reliability analyzers backing the `harden` rule pack.

mod harden_javascript;
mod harden_native;

use std::path::Path;

use ast_grep_language::SupportLang;

use crate::{javascript, native_code, syntax};

/// Static reliability finding kinds emitted by single-file harden analyzers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Kind {
    SleepOrRetry,
    DisabledTest,
}

/// What `xpd check` reports in a JavaScript, TypeScript, Go or Rust file.
pub(crate) fn check_file(
    path: &Path,
    language: SupportLang,
    root: &syntax::Root,
) -> Vec<(&'static str, usize, String)> {
    if javascript::is_js_ts(language) {
        return harden_javascript::findings(root, path)
            .into_iter()
            .map(|(kind, line, message)| (kind_to_rule(kind), line, message))
            .collect();
    }
    if native_code::is_go_rust(language) {
        return harden_native::findings(root, path, language)
            .into_iter()
            .map(|(kind, line, message)| (kind_to_rule(kind), line, message))
            .collect();
    }
    Vec::new()
}

fn kind_to_rule(kind: Kind) -> &'static str {
    match kind {
        Kind::DisabledTest => "disabled-test",
        Kind::SleepOrRetry => "sleep-or-retry",
    }
}
