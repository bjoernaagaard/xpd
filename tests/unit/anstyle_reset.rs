use std::path::PathBuf;

use super::{Applicability, Issue, Report, RuleCategory, RuleId, Severity};

#[test]
fn styled_summary_emits_ansi_reset_boundary_table() {
    let clean = Report {
        issues: Vec::new(),
        fixed: 0,
        skipped: 0,
    };
    let clean_summary = clean.styled_summary(Applicability::Safe);
    assert!(
        clean_summary.starts_with("\x1b["),
        "clean styled_summary must start with ANSI SGR: {clean_summary:?}"
    );
    assert!(
        clean_summary.contains("xpd:\x1b[0m 0 issues"),
        "clean styled_summary must emit SGR reset right after prefix: {clean_summary:?}"
    );

    let dirty = Report {
        issues: vec![Issue {
            id: RuleId::qualified("numpy", "test"),
            category: RuleCategory::Bundled,
            file: PathBuf::from("sample.py"),
            position: None,
            primary_span: None,
            severity: Severity::Error,
            message: "msg".to_owned(),
            fix: None,
            fix_plan: None,
            help: None,
            related: Vec::new(),
            symbol: None,
        }],
        fixed: 0,
        skipped: 0,
    };
    let dirty_summary = dirty.styled_summary(Applicability::Safe);
    assert!(
        dirty_summary.starts_with("\x1b["),
        "dirty styled_summary must start with ANSI SGR: {dirty_summary:?}"
    );
    assert!(
        dirty_summary.contains("xpd:\x1b[0m 1 issue"),
        "dirty styled_summary must emit SGR reset right after prefix: {dirty_summary:?}"
    );
}
