//! Internal repository pack-authoring helpers called by `cargo xtask`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::catalog;
use crate::index::{self, Index};
use crate::preprocessing_coverage;
use crate::workflow_roles;

/// Default path to the pinned upstream preprocessing inventory.
pub const PREPROCESSING_INVENTORY: &str = preprocessing_coverage::INVENTORY;
/// Default path to the pinned 15-role workflow taxonomy inventory.
pub const WORKFLOW_ROLES_INVENTORY: &str = workflow_roles::INVENTORY;

/// Options for building one library's static API index.
#[derive(Debug)]
pub struct IndexOptions {
    pub source: PathBuf,
    pub package: String,
    pub version: Option<String>,
    pub output: Option<PathBuf>,
    pub examples: Option<PathBuf>,
    pub source_url: Option<String>,
    pub license: Option<PathBuf>,
    pub preprocessing_inventory: Option<PathBuf>,
    pub category_report: bool,
}

/// Builds the static search index of one library from its source without importing it.
/// Re-links each symbol of the bundled index `path` to the rules of its pack that target it,
/// without parsing the library again. Run it after adding or changing a rule.
///
/// # Errors
///
/// Returns an error if the index cannot be read, parsed or written, or a pack fails to load.
pub fn link_rules(path: &Path) -> Result<()> {
    let bytes = fs::read(path).with_context(|| format!("cannot read {}", path.display()))?;
    let mut index: Index = serde_json::from_slice(&bytes)
        .with_context(|| format!("cannot parse index {}", path.display()))?;
    let package = index.package.clone();
    index::attach_rules(&mut index.entries, &[package.as_str()])?;
    let linked = index
        .entries
        .iter()
        .filter(|entry| !entry.rules.is_empty())
        .count();
    fs::write(path, serde_json::to_vec(&index)?)?;
    println!(
        "{package}: {linked} entries linked to rules in {}",
        path.display()
    );
    Ok(())
}

pub fn refresh_index(options: IndexOptions) -> Result<()> {
    let IndexOptions {
        source,
        package,
        version,
        output,
        examples,
        source_url: url,
        license,
        preprocessing_inventory,
        category_report,
    } = options;
    let version = version.map_or_else(|| index::source_version(&source, &package), Ok)?;
    let output = output.unwrap_or_else(|| PathBuf::from(format!("indexes/{package}.json")));
    let categories = catalog::current_categories()?;
    let mut index = index::generate(&source, &package, &version)?;
    index.classify(&categories);
    preprocessing_coverage::check_generated(
        preprocessing_inventory.as_deref(),
        &output,
        &index,
        &categories,
    )?;
    if let (Some(root), Some(url), Some(license)) =
        (examples.as_deref(), url.as_deref(), license.as_deref())
    {
        let stats = crate::recipe::harvest(
            &crate::recipe::Source { root, url, license },
            &package,
            &mut index.entries,
        )?;
        println!(
            "{package} recipes: {} candidates, {} clean, {} after fixes, {} dropped, {} capped, {} shipped",
            stats.candidates, stats.clean, stats.fixed, stats.dropped, stats.capped, stats.retained
        );
        index.recipes = Some(stats);
    } else {
        let previous = match fs::read(&output) {
            Ok(bytes) => Some(
                serde_json::from_slice::<Index>(&bytes)
                    .with_context(|| format!("cannot parse existing index {}", output.display()))?,
            ),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => {
                return Err(error)
                    .with_context(|| format!("cannot read existing index {}", output.display()));
            }
        };
        if let Some(previous) =
            previous.filter(|previous| previous.package == package && previous.version == version)
        {
            index.entries.extend(
                previous
                    .entries
                    .into_iter()
                    .filter(|entry| entry.kind == index::Kind::Recipe),
            );
            index.recipes = previous.recipes;
        }
    }
    fs::write(&output, serde_json::to_vec(&index)?)?;
    if category_report {
        let mut counts = BTreeMap::new();
        for (module, classification) in &index.categories.module_categories {
            eprintln!("{module}: {classification}");
            *counts.entry(classification.category).or_insert(0) += 1;
        }
        eprintln!(
            "xpd: {} public modules",
            index.categories.module_categories.len()
        );
        for (category, count) in counts {
            eprintln!("  {category}: {count}");
        }
    }
    println!(
        "{package} {version}: {} entries written to {}",
        index.entries.len(),
        output.display()
    );
    Ok(())
}

/// Checks pinned upstream preprocessing coverage in bundled or candidate indexes.
pub fn check_preprocessing(inventory: &Path, index: Option<&Path>) -> Result<()> {
    preprocessing_coverage::check_preprocessing(inventory, index)
}

/// Checks pinned 15-role workflow taxonomy coverage against bundled indexes.
pub fn check_workflow_roles(inventory: &Path) -> Result<()> {
    workflow_roles::check_workflow_roles(inventory)
}

/// Scans `sample_path` against `pack_module` and returns `(pack_eligible, matching_diagnostics)`
/// for `rule_id` (`<pack>/<slug>`).
///
/// # Errors
///
/// Returns an error if `sample_path` cannot be read or `pack_module` fails to compile.
pub fn scan_sample_for_rule(
    pack_module: &str,
    rule_id: &str,
    sample_path: &Path,
) -> Result<(bool, usize)> {
    let src = std::fs::read_to_string(sample_path)
        .with_context(|| format!("cannot read negative sample {}", sample_path.display()))?;
    let pack = crate::pack::embedded_pack(pack_module)?;
    let root = crate::syntax::parse_as(&src, ast_grep_language::SupportLang::Python);
    let imported = crate::python_ast::imported_python_modules(&root);
    let eligible = pack.applies(
        &root,
        &src,
        ast_grep_language::SupportLang::Python,
        &imported,
    );
    if !eligible {
        return Ok((false, 0));
    }
    let filters = crate::catalog::Filters {
        rules: vec![rule_id.to_owned()],
        severity: None,
    };
    let catalog = crate::catalog::Catalog::load_filtered(
        None,
        None,
        crate::style::Style::Default,
        crate::catalog::LocalRuleLanguages::All,
        &filters,
    )?;
    let cache = crate::scan::ScanCache::new(&catalog);
    let linted = cache.report(
        crate::source::File::on_disk(sample_path),
        &src,
        &crate::settings::Settings::default(),
    );
    let count = linted
        .found
        .iter()
        .filter(|found| format!("{}/{}", found.id().package(), found.id().name()) == rule_id)
        .count();
    Ok((true, count))
}
