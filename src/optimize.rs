//! Single-file static optimization analyzers backing the `optimize` rule pack.

mod optimize_javascript;
mod optimize_native;
#[expect(dead_code, reason = "pending owner-confirmed deletion")]
mod optimize_python;

use std::borrow::Cow;

use ast_grep_language::SupportLang;
use serde::{Deserialize, Serialize};
use xpd_rules::optimize::Finding;

use crate::syntax;
use crate::{javascript, native_code};

/// Static performance finding kinds detected by single-file optimize analyzers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Kind {
    RepeatedCall,
    RepeatedMask,
    LoopInvariantCall,
    MaterializedForOne,
    LinearScanInLoop,
}

/// A source finding from a non-Python syntax analyzer.
#[derive(Debug, Clone)]
struct SourceFinding {
    kind: Kind,
    line: usize,
    evidence: Cow<'static, str>,
}

/// What `xpd check` reports in a JavaScript, TypeScript, Go or Rust file.
pub(crate) fn check_file(language: SupportLang, root: &syntax::Root) -> Vec<Finding> {
    let mut out = Vec::new();
    let items = if javascript::is_js_ts(language) {
        optimize_javascript::findings(root)
    } else if native_code::is_go_rust(language) {
        optimize_native::findings(root, language)
    } else {
        Vec::new()
    };
    for item in items {
        let rule = match item.kind {
            Kind::MaterializedForOne => "materialized-for-one",
            Kind::LinearScanInLoop => "linear-scan-in-loop",
            Kind::RepeatedCall | Kind::RepeatedMask | Kind::LoopInvariantCall => continue,
        };
        out.push(Finding {
            rule,
            lines: vec![item.line],
            spans: Vec::new(),
            message: item.evidence.into_owned(),
        });
    }
    out
}
