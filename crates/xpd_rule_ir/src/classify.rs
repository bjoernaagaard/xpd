//! Which engine runs each rule document, and why.

/// The engine that runs one rule document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum CompileTier {
    /// The whole document compiles to a [`RuleProgram`](crate::RuleProgram).
    Compiled,
    /// The document uses something that does not compile, so ast-grep runs it.
    Interpreted,
    /// Rust code finds the matches, and the document holds only text and metadata.
    Native,
}

/// The tier of one rule document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentTier {
    /// The rule as `<pack>/<rule>`.
    pub rule: String,
    /// The position of the document in its rule file, from 0.
    pub document: usize,
    pub tier: CompileTier,
    /// What kept the document from compiling.
    pub reason: Option<String>,
}

/// The tier of every document that a compiler read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClassificationReport {
    pub documents: Vec<DocumentTier>,
}

impl ClassificationReport {
    pub fn count(&self, tier: CompileTier) -> usize {
        self.documents
            .iter()
            .filter(|document| document.tier == tier)
            .count()
    }
}
