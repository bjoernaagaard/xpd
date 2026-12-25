//! Diagnostic severity levels, and how the levels of ast-grep map to them.

pub(crate) use xpd_wire::Severity;

pub(crate) fn from_ast_grep(severity: &ast_grep_config::Severity) -> Severity {
    match severity {
        ast_grep_config::Severity::Off => Severity::Off,
        ast_grep_config::Severity::Hint => Severity::Hint,
        ast_grep_config::Severity::Info => Severity::Info,
        ast_grep_config::Severity::Warning => Severity::Warning,
        ast_grep_config::Severity::Error => Severity::Error,
    }
}
