//! Loads and prints YAML question and fact catalogs for ledger workflows.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::{LazyLock, OnceLock, RwLock};

use anyhow::{Context as _, Result};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::output::Format;

use super::gix_source::Listing;
use super::workflow_registry::WorkflowId;
use super::{
    ChecklistEntry, LedgerFinding, LedgerKind, SurveyOutput, Tree, WorkflowPackages, named,
};

/// Facts and review questions loaded from a `rules/xpd/<workflow>.yml` catalog.
#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct QuestionCatalog {
    facts: Vec<CatalogFact>,
    questions: Vec<CatalogQuestion>,
}

/// Shared YAML catalog layout for workflows that pair a [`QuestionCatalog`] with a rule-to-kind map.
#[derive(Debug, Deserialize, Serialize)]
pub(crate) struct DomainRuleCatalog<K> {
    #[serde(flatten)]
    pub(crate) checklist: QuestionCatalog,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) mcp_gates: Vec<String>,
    pub(crate) rules: BTreeMap<String, K>,
}

impl<K: DeserializeOwned> DomainRuleCatalog<K> {
    /// Parses one embedded domain rule catalog from YAML.
    pub(crate) fn load(source: &str) -> Result<Self> {
        Ok(serde_saphyr::from_str(source)?)
    }

    /// Parses and caches an embedded domain rule catalog in `slot`.
    pub(crate) fn cached(slot: &'static OnceLock<Self>, source: &str) -> Result<&'static Self> {
        if let Some(catalog) = slot.get() {
            return Ok(catalog);
        }
        let parsed = Self::load(source)?;
        Ok(slot.get_or_init(|| parsed))
    }
}

#[derive(Debug, Deserialize, Serialize)]
struct CatalogFact {
    id: String,
    text: String,
    how: String,
}

#[derive(Debug, Deserialize, Serialize)]
struct CatalogQuestion {
    id: String,
    text: String,
    look: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scope: Option<String>,
}

static CACHED_CATALOGS: LazyLock<RwLock<HashMap<usize, &'static QuestionCatalog>>> =
    LazyLock::new(|| RwLock::new(HashMap::new()));

impl QuestionCatalog {
    /// Parses a YAML question catalog string.
    pub(crate) fn load(source: &str) -> Result<Self> {
        serde_saphyr::from_str(source).context("the ledger question catalog does not parse")
    }

    /// Parses and caches an embedded static YAML question catalog once per process.
    pub(crate) fn cached(source: &'static str) -> Result<&'static Self> {
        let key = source.as_ptr().addr();
        if let Some(&cached) = CACHED_CATALOGS
            .read()
            .expect("question catalog cache read lock")
            .get(&key)
        {
            return Ok(cached);
        }
        let parsed = Box::leak(Box::new(Self::load(source)?));
        let mut guard = CACHED_CATALOGS
            .write()
            .expect("question catalog cache write lock");
        Ok(*guard.entry(key).or_insert(parsed))
    }

    /// Prints all catalog facts and questions in JSON or plain text.
    pub(crate) fn print(&self, format: Format) -> Result<ExitCode> {
        match format {
            Format::Json => println!("{}", serde_json::to_string(self)?),
            Format::Text => {
                println!("Facts");
                for fact in &self.facts {
                    println!("  {}  {} {}", fact.id, fact.text, fact.how);
                }
                println!("Questions");
                for question in &self.questions {
                    println!("  {}  {} {}", question.id, question.text, question.look);
                }
            }
        }
        Ok(ExitCode::SUCCESS)
    }

    /// Prints catalog facts, questions, and installed versus missing recommended packages for `workflow`.
    pub(crate) fn print_for_workflow(
        &self,
        workflow: WorkflowId,
        format: Format,
    ) -> Result<ExitCode> {
        let cwd = std::env::current_dir().unwrap_or_default();
        let packages = WorkflowPackages::probe(workflow, &cwd);
        let Some(packages) = packages else {
            return self.print(format);
        };
        match format {
            Format::Json => {
                #[derive(Serialize)]
                struct CatalogWithPackages<'a> {
                    facts: &'a [CatalogFact],
                    questions: &'a [CatalogQuestion],
                    packages: WorkflowPackages,
                }
                println!(
                    "{}",
                    serde_json::to_string(&CatalogWithPackages {
                        facts: &self.facts,
                        questions: &self.questions,
                        packages,
                    })?
                );
            }
            Format::Text => {
                let _ = self.print(Format::Text)?;
                let mut text = String::new();
                packages.write_text(&mut text);
                print!("{text}");
            }
        }
        Ok(ExitCode::SUCCESS)
    }

    /// Whether the catalog defines a fact with the identifier `id`.
    pub(crate) fn has_fact(&self, id: &str) -> bool {
        self.facts.iter().any(|fact| fact.id == id)
    }

    /// Expands catalog questions across `(entity, owner_file)` pairs for a checklist.
    pub(crate) fn checklist(
        &self,
        entities: BTreeSet<(String, String)>,
        kind: &str,
    ) -> Vec<ChecklistEntry> {
        self.checklist_for_scope(entities, kind, None)
    }

    /// Expands catalog questions matching `scope` across `(entity, owner_file)` pairs.
    pub(crate) fn checklist_for_scope(
        &self,
        entities: BTreeSet<(String, String)>,
        kind: &str,
        scope: Option<&str>,
    ) -> Vec<ChecklistEntry> {
        entities
            .into_iter()
            .flat_map(|(entity, file)| {
                self.questions
                    .iter()
                    .filter(move |question| question.scope.as_deref() == scope)
                    .map(move |question| ChecklistEntry {
                        requires_na: false,
                        answer: None,
                        id: format!("{entity}/{}", question.id),
                        file: file.clone(),
                        figure: entity.clone(),
                        kind: kind.to_owned(),
                        question: question.id.clone(),
                        book: None,
                        tier: None,
                        page: 0,
                        principle: question.id.clone(),
                        text: question.text.clone(),
                        look: question.look.clone(),
                    })
            })
            .collect()
    }

    /// Loads the bundled question catalog for a module-question workflow (`dspy`).
    pub(crate) fn for_module_workflow(workflow: WorkflowId) -> Option<Result<Self>> {
        let yaml = match workflow {
            WorkflowId::Dspy => include_str!("../../rules/xpd/dspy.yml"),
            _ => return None,
        };
        Some(Self::load(yaml))
    }

    /// Expands module-scoped checklist questions across every surveyed file in `paths`,
    /// merging into `checklist` without duplicating existing items.
    pub(crate) fn expand_all_modules(
        workflow: WorkflowId,
        paths: &[PathBuf],
        tree: Tree<'_>,
        top: Option<&Path>,
        commit: &str,
        checklist: &mut Vec<ChecklistEntry>,
    ) -> Result<()> {
        let Some(catalog) = Self::for_module_workflow(workflow) else {
            return Ok(());
        };
        let catalog = catalog?;
        let listing = Listing::of(paths, tree, top, commit)?;
        let mut entities = BTreeSet::new();
        for (path, language) in &listing.files {
            if workflow == WorkflowId::Dspy
                && (*language != ast_grep_language::SupportLang::Python
                    || !listing
                        .text(path)
                        .is_some_and(|text| crate::python_ast::imports_dspy(&text)))
            {
                continue;
            }
            let shown = tree.shown(path);
            let named = listing
                .absolute(path)
                .and_then(|absolute| tree.tracked(&absolute))
                .unwrap_or(shown);
            entities.insert((named.clone(), named));
        }
        let mut seen: HashSet<String> = checklist.iter().map(|item| item.id.clone()).collect();
        for entry in catalog.checklist(entities, "module") {
            if seen.insert(entry.id.clone()) {
                checklist.push(entry);
            }
        }
        checklist.sort_by(|left, right| left.id.cmp(&right.id));
        Ok(())
    }

    /// Builds a [`SurveyOutput`] attaching module-scoped checklist questions to files with findings.
    pub(crate) fn modules<K: LedgerKind, R>(
        &self,
        read: R,
        findings: Vec<LedgerFinding<K>>,
        tracked: impl Fn(&str) -> Option<String>,
    ) -> SurveyOutput<K, R> {
        let entities = findings
            .iter()
            .flat_map(|finding| &finding.places)
            .filter_map(|place| tracked(&place.path))
            .map(|path| (path.clone(), path))
            .collect();
        SurveyOutput::new(read, named(findings), self.checklist(entities, "module"))
    }
}
