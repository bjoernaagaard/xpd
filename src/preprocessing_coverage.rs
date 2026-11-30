//! Pinned upstream preprocessing expectations checked against the index and search.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use anyhow::{Context, Result, ensure};
use serde::Deserialize;

use crate::catalog;
use crate::category::{Categories, Category};
use crate::index::{self, CallableKind, Index, Kind, Library};

pub(crate) const INVENTORY: &str = "indexes/coverage/preprocessing.json";

#[derive(Deserialize)]
pub(crate) struct PreprocessingInventory(BTreeMap<String, LibraryCoverage>);

#[derive(Deserialize)]
struct LibraryCoverage {
    version: String,
    wheel: String,
    source: String,
    evidence: String,
    #[serde(default)]
    symbols: BTreeMap<String, SymbolCoverage>,
    #[serde(default)]
    excluded: BTreeMap<String, ExcludedSymbol>,
}

#[derive(Deserialize)]
struct SymbolCoverage {
    role: String,
    category: Category,
    callable: CallableKind,
    #[serde(default)]
    aliases: Vec<String>,
    #[serde(default)]
    parameters: Vec<String>,
    #[serde(default)]
    rules: Vec<String>,
    query: Option<String>,
}

#[derive(Deserialize)]
struct ExcludedSymbol {
    reason: String,
    evidence: Vec<String>,
    #[serde(default)]
    outside_features: bool,
    delegated_member: Option<String>,
}

#[derive(Default)]
struct CoverageReport {
    libraries: usize,
    symbols: usize,
    questions: usize,
    failures: Vec<String>,
}

impl CoverageReport {
    fn finish(self) -> Result<()> {
        ensure!(
            self.failures.is_empty(),
            "preprocessing coverage failed:\n{}",
            self.failures.join("\n")
        );
        println!(
            "Preprocessing coverage passed for {} libraries, {} symbols, and {} task queries",
            self.libraries, self.symbols, self.questions
        );
        Ok(())
    }

    fn fail(&mut self, package: &str, symbol: &str, stage: &str, expected: &str) {
        self.failures
            .push(format!("{package} {symbol} [{stage}]: expected {expected}"));
    }
}

impl PreprocessingInventory {
    pub(crate) fn read(path: &Path) -> Result<Self> {
        let read = || -> Result<Self> { Ok(serde_json::from_slice(&fs::read(path)?)?) };
        read().with_context(|| format!("cannot read preprocessing inventory {}", path.display()))
    }

    /// Verify the candidate before the index or project registration is written.
    pub(crate) fn check_generated(&self, candidate: &Index, categories: &Categories) -> Result<()> {
        let library = index::coverage_layer(candidate);
        let mut report = CoverageReport::default();
        self.check_candidate(candidate, &library, categories, &mut report)?;
        report.finish()
    }

    fn check_candidate(
        &self,
        candidate: &Index,
        library: &Library,
        categories: &Categories,
        report: &mut CoverageReport,
    ) -> Result<()> {
        let package = &candidate.package;
        let Some(coverage) = self.0.get(package) else {
            report.fail(
                package,
                "*",
                "inventory",
                "pinned upstream coverage for this library",
            );
            return Ok(());
        };
        report.libraries += 1;
        if candidate.version != coverage.version {
            report.fail(
                package,
                "*",
                "inventory",
                &format!("pinned upstream evidence for version {}", candidate.version),
            );
            return Ok(());
        }
        ensure!(
            [&coverage.wheel, &coverage.source, &coverage.evidence]
                .into_iter()
                .all(|evidence| !evidence.is_empty()),
            "{package} [inventory]: expected pinned wheel, source and evidence"
        );
        ensure!(
            !coverage.symbols.is_empty() || !coverage.excluded.is_empty(),
            "{package} [inventory]: expected eligible APIs or exclusions"
        );
        let entries: BTreeMap<_, _> = candidate
            .entries
            .iter()
            .filter(|entry| entry.kind == Kind::Symbol)
            .flat_map(|entry| {
                std::iter::once(&entry.name)
                    .chain(&entry.aliases)
                    .map(move |name| (name.as_str(), entry))
            })
            .collect();
        for (name, expected) in &coverage.symbols {
            report.symbols += 1;
            let indexed = entries.contains_key(name.as_str())
                || name
                    .rsplit_once('.')
                    .and_then(|(owner, member)| entries.get(owner).map(|entry| (entry, member)))
                    .is_some_and(|(entry, member)| entry.members.iter().any(|x| x.name == member));
            if !indexed {
                report.fail(package, name, "index", &expected.role);
                continue;
            }
            for alias in &expected.aliases {
                if !entries.contains_key(alias.as_str()) {
                    report.fail(package, alias, "index", &format!("an alias of {name}"));
                }
            }
            check_symbol(library, categories, report, package, name, expected)?;
        }
        check_exclusions(coverage, library, categories, report, package)
    }
}

fn check_symbol(
    library: &Library,
    categories: &Categories,
    report: &mut CoverageReport,
    package: &str,
    name: &str,
    expected: &SymbolCoverage,
) -> Result<()> {
    let Some(entry) = index::api(library, name)? else {
        report.fail(package, name, "exact lookup", &expected.role);
        return Ok(());
    };
    if entry.callable != Some(expected.callable)
        || !expected
            .parameters
            .iter()
            .all(|parameter| entry.parameters.contains(parameter))
    {
        report.fail(
            package,
            name,
            "exact lookup",
            &format!(
                "{:?} accepting {:?} ({})",
                expected.callable, expected.parameters, expected.role
            ),
        );
    }
    for alias in &expected.aliases {
        if index::api(library, alias)?.is_none_or(|found| found.name != entry.name) {
            report.fail(
                package,
                alias,
                "exact lookup",
                &format!("an alias of {name}"),
            );
        }
    }
    if !expected.rules.iter().all(|rule| entry.rules.contains(rule)) {
        report.fail(
            package,
            name,
            "static rules",
            &format!("rule links {:?}", expected.rules),
        );
    }
    if !library
        .entry_categories(categories, &entry)
        .contains(&expected.category)
    {
        report.fail(
            package,
            name,
            "discovery category",
            &format!("{} ({})", expected.category, expected.role),
        );
    }
    if let Some(query) = &expected.query {
        report.questions += 1;
        let found = search(library, categories, package, query, expected.category);
        if !found.iter().any(|result| result.name == entry.name) {
            report.fail(
                package,
                name,
                "task discovery",
                &format!("top five for {query:?} in {}", expected.category),
            );
        }
    }
    Ok(())
}

fn check_exclusions(
    coverage: &LibraryCoverage,
    library: &Library,
    categories: &Categories,
    report: &mut CoverageReport,
    package: &str,
) -> Result<()> {
    for (name, exclusion) in &coverage.excluded {
        ensure!(
            !exclusion.reason.is_empty() && !exclusion.evidence.is_empty(),
            "{package} {name} [inventory]: expected upstream evidence and an exclusion reason"
        );
        if exclusion.outside_features {
            let Some(entry) = index::api(library, name)? else {
                report.fail(
                    package,
                    name,
                    "exact lookup",
                    "the documented non-preprocessing API",
                );
                continue;
            };
            if let Some(member) = &exclusion.delegated_member
                && index::api(library, &format!("{name}.{member}"))?.is_none()
            {
                report.fail(
                    package,
                    name,
                    "exact lookup",
                    &format!("delegated member {member}"),
                );
            }
            if library
                .entry_categories(categories, &entry)
                .contains(&Category::Features)
                || search(library, categories, package, name, Category::Features)
                    .iter()
                    .any(|result| result.name == entry.name)
            {
                report.fail(package, name, "discovery exclusion", &exclusion.reason);
            }
        }
    }
    Ok(())
}

fn search(
    library: &Library,
    categories: &Categories,
    package: &str,
    query: &str,
    category: Category,
) -> Vec<index::Entry> {
    index::find_in_category(
        library,
        query,
        Some(package),
        Some(Kind::Symbol),
        Some(5),
        Some((categories, category)),
    )
    .symbols
}

/// Check each checked-in index and the corresponding bundled CLI lookup.
pub(crate) fn check_preprocessing(inventory: &Path, candidate: Option<&Path>) -> Result<()> {
    let coverage = PreprocessingInventory::read(inventory)?;
    let categories = catalog::current_categories()?;
    if let Some(candidate) = candidate {
        return coverage.check_generated(&index::read_index_file(candidate)?, &categories);
    }
    let library = index::load(None)?.keywords_only();
    let mut report = CoverageReport::default();
    let mut packages = BTreeSet::new();
    for folder in ["indexes", "indexes/specialized"] {
        for path in fs::read_dir(folder)? {
            let path = path?.path();
            if path.extension().is_none_or(|ext| ext != "json") || path.ends_with("questions.json")
            {
                continue;
            }
            let candidate = index::read_index_file(&path)?;
            let local;
            let lookup = if folder == "indexes/specialized" {
                local = index::coverage_layer(&candidate);
                &local
            } else {
                &library
            };
            packages.insert(candidate.package.clone());
            coverage.check_candidate(&candidate, lookup, &categories, &mut report)?;
        }
    }
    for package in coverage.0.keys() {
        if !packages.contains(package) {
            report.fail(
                package,
                "*",
                "index",
                "a checked-in index for the inventory",
            );
        }
    }
    report.failures.sort();
    report.finish()
}

/// Use the repository inventory for checked-in indexes, or a supplied inventory for local libraries.
pub(crate) fn check_generated(
    explicit_inventory: Option<&Path>,
    output: &Path,
    candidate: &Index,
    categories: &Categories,
) -> Result<()> {
    let bundled = output
        .parent()
        .into_iter()
        .flat_map(Path::ancestors)
        .filter(|folder| folder.ends_with("indexes"))
        .map(|folder| folder.join("coverage/preprocessing.json"))
        .find(|path| path.is_file());
    if let Some(path) = bundled.as_deref().or(explicit_inventory) {
        PreprocessingInventory::read(path)?.check_generated(candidate, categories)?;
    }
    Ok(())
}
