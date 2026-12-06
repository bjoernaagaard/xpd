//! Single-file non-Python discoverability analyzers backing gated JS/TS, Go, and Rust checks.

pub(crate) mod conventions;
mod javascript_discover;
mod native_discover;

use std::path::Path;

use ast_grep_language::SupportLang;

use crate::{javascript, native_code, syntax};

/// Discoverability finding kinds mirrored for non-Python languages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum Kind {
    GenericVerbName,
    VagueModuleName,
    ImportAlias,
    WildcardImport,
    InterpolatedKey,
    ErrorMessagePrefix,
}

/// Single-file non-Python discoverability diagnostics for `xpd check`.
pub(crate) fn check_non_python_file(
    path: &Path,
    language: SupportLang,
    root: &syntax::Root,
) -> Vec<(&'static str, usize, String)> {
    let items = if javascript::is_js_ts(language) {
        javascript_discover::findings(root, path)
    } else if native_code::is_go_rust(language) {
        let is_test = if language == SupportLang::Go {
            native_code::is_go_test(path)
        } else {
            path.components().any(|part| part.as_os_str() == "tests")
        };
        let scope = if is_test {
            native_discover::Scope::Test
        } else {
            native_discover::Scope::Production
        };
        native_discover::findings(root, path, language, scope)
    } else {
        return Vec::new();
    };
    items
        .into_iter()
        .map(|(kind, line, message)| {
            let rule = match kind {
                Kind::GenericVerbName => "generic-verb-name",
                Kind::VagueModuleName => "vague-module-name",
                Kind::ImportAlias => "import-alias",
                Kind::WildcardImport => "wildcard-import",
                Kind::InterpolatedKey => "interpolated-key",
                Kind::ErrorMessagePrefix => "error-message-prefix",
            };
            (rule, line, message)
        })
        .collect()
}
