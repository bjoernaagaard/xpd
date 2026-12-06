//! Single-file static optimization analyzers backing the `optimize` rule pack.

mod optimize_javascript;
mod optimize_native;
mod optimize_python;

use std::borrow::Cow;
use std::ops::Range;
use std::path::Path;

use ast_grep_language::SupportLang;
use serde::{Deserialize, Serialize};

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

/// Structured single-file optimization finding with exact AST spans when available.
#[derive(Debug, Clone)]
pub(crate) struct OptimizeFinding {
    pub(crate) rule: &'static str,
    pub(crate) lines: Vec<usize>,
    pub(crate) spans: Vec<Range<usize>>,
    pub(crate) message: String,
}

/// A source finding from a non-Python syntax analyzer.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct SourceFinding {
    kind: Kind,
    line: usize,
    function: Option<String>,
    expression: String,
    evidence: Cow<'static, str>,
}

/// Single-file static optimization diagnostics for `xpd check`.
pub(crate) fn check_file(
    path: &Path,
    language: SupportLang,
    root: &syntax::Root,
) -> Vec<OptimizeFinding> {
    let mut out = Vec::new();
    if language == SupportLang::Python {
        for local in optimize_python::facts(path, root).local {
            let rule = match local.kind {
                Kind::RepeatedCall => "repeated-call",
                Kind::RepeatedMask => "repeated-mask",
                Kind::MaterializedForOne => "materialized-for-one",
                Kind::LoopInvariantCall => "loop-invariant-call",
                Kind::LinearScanInLoop => "linear-scan-in-loop",
            };
            out.push(OptimizeFinding {
                rule,
                lines: local.lines,
                spans: local.spans,
                message: local.evidence,
            });
        }
        return out;
    }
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
        out.push(OptimizeFinding {
            rule,
            lines: vec![item.line],
            spans: Vec::new(),
            message: item.evidence.into_owned(),
        });
    }
    out
}
