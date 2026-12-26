//! Compiles rule documents one after the other into one program.

use std::collections::BTreeMap;

use rustc_hash::FxHashMap;
use serde_json::Value;
use xpd_python::SynKind;
use xpd_rule_ir::{
    AtomId, ClassificationReport, CompileTier, DocumentId, DocumentTier, OpId, PackId,
    RuleDocument, RuleProgram,
};
use xpd_wire::Severity;

use crate::lower::{Names, OpenUtility, Utility};
use crate::share::{Shared, number};

/// The utility files that the rules of a pack or a project share.
#[derive(Debug, Clone, Default)]
pub struct Utilities {
    documents: BTreeMap<String, Value>,
    /// Tells these utilities from others in the same compiler.
    identity: String,
}

impl Utilities {
    /// The utilities in `documents`, each under its `id`. `identity` is unique in one compiler.
    pub fn new(identity: &str, documents: impl IntoIterator<Item = Value>) -> Self {
        let documents = documents
            .into_iter()
            .filter_map(|document| {
                let id = document.get("id")?.as_str()?.to_owned();
                Some((id, document))
            })
            .collect();
        Self {
            documents,
            identity: identity.to_owned(),
        }
    }

    pub(crate) fn get(&self, id: &str) -> Option<&Value> {
        self.documents.get(id)
    }
}

/// One document of a rule file.
#[derive(Debug, Clone, Copy)]
pub struct RuleSource<'a> {
    pub pack: &'a str,
    pub rule: &'a str,
    /// The position of the document in its rule file, from 0.
    pub position: u32,
    pub document: &'a Value,
    pub utilities: &'a Utilities,
}

/// What became of a document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Compiled {
    Document(DocumentId),
    /// Rust code finds the matches.
    Native,
    /// The reason why ast-grep has to run the document.
    Unsupported(String),
}

/// Compiles rule documents. Equal parts of all documents share one operation.
#[derive(Default)]
pub struct Compiler {
    pub(crate) shared: Shared,
    pub(crate) open: Vec<OpenUtility>,
    pub(crate) utilities: BTreeMap<Utility, OpId>,
    scopes: u32,
    global_scopes: FxHashMap<String, u32>,
    packs: FxHashMap<String, PackId>,
    report: ClassificationReport,
}

/// Whether ast-grep reads `language` as Python.
fn is_python(language: &Value) -> bool {
    language
        .as_str()
        .is_some_and(|name| ["py", "python"].contains(&name.to_ascii_lowercase().as_str()))
}

fn severity(document: &Value) -> Severity {
    match document.get("severity").and_then(Value::as_str) {
        Some("error") => Severity::Error,
        Some("warning") => Severity::Warning,
        Some("info") => Severity::Info,
        Some("off") => Severity::Off,
        _ => Severity::Hint,
    }
}

impl Compiler {
    pub(crate) fn next_scope(&mut self) -> u32 {
        self.scopes += 1;
        self.scopes
    }

    pub(crate) fn global_scope(&mut self, utilities: &Utilities) -> u32 {
        if let Some(known) = self.global_scopes.get(&utilities.identity) {
            return *known;
        }
        let scope = self.next_scope();
        self.global_scopes.insert(utilities.identity.clone(), scope);
        scope
    }

    /// Adds a document to the program and to the report.
    pub fn add(&mut self, source: RuleSource<'_>) -> Compiled {
        let compiled = match self.compile(source) {
            Ok(compiled) => compiled,
            Err(reason) => Compiled::Unsupported(reason),
        };
        let (tier, reason) = match &compiled {
            Compiled::Document(_) => (CompileTier::Compiled, None),
            Compiled::Native => (CompileTier::Native, None),
            Compiled::Unsupported(reason) => (CompileTier::Interpreted, Some(reason.clone())),
        };
        self.report.documents.push(DocumentTier {
            rule: format!("{}/{}", source.pack, source.rule),
            document: source.position,
            tier,
            reason,
        });
        compiled
    }

    fn compile(&mut self, source: RuleSource<'_>) -> Result<Compiled, String> {
        let document = source.document;
        if !document.get("language").is_some_and(is_python) {
            return Err("the language is not Python".to_owned());
        }
        if document["metadata"]["rustAnalyzer"] == true {
            return Ok(Compiled::Native);
        }
        self.open.clear();
        let names = Names {
            scope: self.next_scope(),
            local: document.get("utils").and_then(Value::as_object),
            global: source.utilities,
            arguments: None,
        };
        let matcher = self.document_rule(document, &names)?;
        if self.shared.facts(matcher).kinds.is_none() {
            return Err("the rule does not say which kinds of nodes it matches".to_owned());
        }
        let (fix, rewriters) = self.document_fix(document, &names)?;
        let pack = self.pack(source.pack);
        let documents = &mut self.shared.program.documents;
        documents.push(RuleDocument {
            pack,
            rule: source.rule.to_owned(),
            position: source.position,
            severity: severity(document),
            matcher,
            required: Vec::new(),
            fix,
            rewriters,
        });
        Ok(Compiled::Document(DocumentId(number(documents.len() - 1))))
    }

    fn pack(&mut self, name: &str) -> PackId {
        if let Some(known) = self.packs.get(name) {
            return *known;
        }
        let packs = &mut self.shared.program.packs;
        let id = PackId(u16::try_from(packs.len()).expect("there are less than 65,536 packs"));
        packs.push(name.to_owned());
        self.packs.insert(name.to_owned(), id);
        id
    }

    /// The program of every compiled document, and the tier of every document.
    pub fn finish(mut self) -> (RuleProgram, ClassificationReport) {
        self.shared.dispatch();
        let program = &mut self.shared.program;
        let atoms = &program.atoms;
        program.token_atoms = SynKind::ALL
            .iter()
            .map(|kind| {
                if kind.is_named() {
                    AtomId::UNKNOWN
                } else {
                    atoms.get(kind.name())
                }
            })
            .collect();
        (self.shared.program, self.report)
    }
}
