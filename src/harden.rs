//! Single-file reliability analyzers backing the `harden` rule pack.

mod harden_javascript;
mod harden_native;
mod harden_python;

use std::collections::HashSet;
use std::path::Path;

use ast_grep_language::SupportLang;

use crate::{javascript, native_code, source, syntax};

/// Static reliability finding kinds emitted by single-file harden analyzers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Kind {
    SleepOrRetry,
    DisabledTest,
    FlakyTest,
}

/// Single-file reliability diagnostics for `xpd check`.
pub(crate) fn check_file(
    path: &Path,
    language: SupportLang,
    root: &syntax::Root,
) -> Vec<(&'static str, usize, String)> {
    if javascript::is_js_ts(language) {
        return harden_javascript::findings(root, path)
            .into_iter()
            .filter_map(|(kind, line, message)| Some((kind_to_rule(kind)?, line, message)))
            .collect();
    }
    if native_code::is_go_rust(language) {
        return harden_native::findings(root, path, language)
            .into_iter()
            .filter_map(|(kind, line, message)| Some((kind_to_rule(kind)?, line, message)))
            .collect();
    }
    if language != SupportLang::Python {
        return Vec::new();
    }
    let in_test = source::is_test(path);
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for (line, (kind, evidence, _), pattern) in harden_python::findings(root, path) {
        let rule = match kind {
            Kind::SleepOrRetry => "sleep-or-retry",
            Kind::FlakyTest => "flaky-test-heuristic",
            Kind::DisabledTest => continue,
        };
        let scope = if kind == Kind::FlakyTest && in_test {
            harden_python::test_scope(root, line)
        } else {
            line
        };
        if seen.insert((rule, pattern, scope)) {
            out.push((rule, line, evidence));
        }
    }
    out
}

fn kind_to_rule(kind: Kind) -> Option<&'static str> {
    match kind {
        Kind::DisabledTest => Some("disabled-test"),
        Kind::SleepOrRetry => Some("sleep-or-retry"),
        Kind::FlakyTest => None,
    }
}
