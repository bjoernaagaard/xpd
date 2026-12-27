//! The rules that xpd ships, compiled when xpd is built.
//!
//! This crate is layer 7. Its build script compiles `rules/` and fails when a document needs
//! ast-grep, so every bundled document is either in [`bundled_program`] or found by Rust code.

pub mod bloat;
pub mod fixers;
pub mod harden;
pub mod import_side_effect;
pub mod lookalikes;
pub mod math_opt;
pub mod mock_echo;
pub mod optimize;
pub mod steps;
pub mod workspace;

use std::sync::OnceLock;

use xpd_lint::Linter;
use xpd_rule_ir::{ClassificationReport, CompileTier, DocumentId, RuleProgram};

const PROGRAM: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/program.bin"));
const CLASSIFICATION: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/classification.bin"));

/// Reads the embedded program. [`bundled_program`] does this once.
pub fn decode() -> RuleProgram {
    RuleProgram::from_bytes(PROGRAM).expect("the build script wrote this program")
}

/// The bundled rules, ready to run.
pub fn bundled_linter() -> &'static Linter {
    static LINTER: OnceLock<Linter> = OnceLock::new();
    LINTER.get_or_init(|| Linter::new(decode()))
}

/// The program of every bundled document that has a matcher.
pub fn bundled_program() -> &'static RuleProgram {
    bundled_linter().program()
}

/// Which engine runs each bundled document.
pub fn bundled_classification() -> &'static ClassificationReport {
    static REPORT: OnceLock<ClassificationReport> = OnceLock::new();
    REPORT.get_or_init(|| {
        ClassificationReport::from_bytes(CLASSIFICATION)
            .expect("the build script wrote this report")
    })
}

/// The document at `position` in `rules/<pack>/<rule>.yml`, unless Rust code finds its matches.
pub fn document(pack: &str, rule: &str, position: u32) -> Option<DocumentId> {
    let program = bundled_program();
    let found = program.documents.binary_search_by(|document| {
        (
            program.pack_name(document),
            &*document.rule,
            document.position,
        )
            .cmp(&(pack, rule, position))
    });
    found
        .ok()
        .and_then(|index| u32::try_from(index).ok())
        .map(DocumentId)
}

/// The engine of a bundled rule. Every document of a rule has the same one.
pub fn tier(rule: &str) -> Option<CompileTier> {
    let documents = &bundled_classification().documents;
    let first = documents.partition_point(|document| document.rule.as_str() < rule);
    documents
        .get(first)
        .filter(|document| document.rule == rule)
        .map(|document| document.tier)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_document_has_a_place() {
        let program = bundled_program();
        for (index, document) in (0..).zip(&program.documents) {
            let pack = program.pack_name(document);
            let found = super::document(pack, &document.rule, document.position);
            assert_eq!(found, Some(DocumentId(index)), "{pack}/{}", document.rule);
        }
        let report = bundled_classification();
        assert_eq!(report.count(CompileTier::Interpreted), 0);
        assert_eq!(report.count(CompileTier::Compiled), program.documents.len());
        for document in &report.documents {
            assert_eq!(
                tier(&document.rule),
                Some(document.tier),
                "{}",
                document.rule
            );
        }
    }
}
