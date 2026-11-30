//! Runtime serialization, CLI parsing, and pinned coverage verification for `WorkflowRole`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use anyhow::{Context, Result, ensure};
use clap::builder::PossibleValue;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::index::{self, CallableKind};
use crate::workflow_role::WorkflowRole;

pub(crate) const INVENTORY: &str = "indexes/coverage/workflow-roles.json";

impl Serialize for WorkflowRole {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_slug())
    }
}

impl<'de> Deserialize<'de> for WorkflowRole {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text)
            .ok_or_else(|| serde::de::Error::custom(format!("unknown workflow role {text:?}")))
    }
}

impl clap::ValueEnum for WorkflowRole {
    fn value_variants<'a>() -> &'a [Self] {
        Self::ALL
    }

    fn to_possible_value(&self) -> Option<PossibleValue> {
        Some(PossibleValue::new(self.cli_name()))
    }
}

#[derive(Deserialize)]
struct WorkflowRolesManifest {
    schema_version: u32,
    packages: BTreeMap<String, PackageRoles>,
}

#[derive(Deserialize)]
struct PackageRoles {
    version: String,
    symbols: BTreeMap<String, SymbolRole>,
}

#[derive(Deserialize)]
struct SymbolRole {
    role: WorkflowRole,
    callable: CallableKind,
}

/// Verify `indexes/coverage/workflow-roles.json` against the bundled indexes and search layer.
pub(crate) fn check_workflow_roles(inventory_path: &Path) -> Result<()> {
    let raw = fs::read(inventory_path).with_context(|| {
        format!(
            "cannot read workflow-roles inventory {}",
            inventory_path.display()
        )
    })?;
    let manifest: WorkflowRolesManifest = serde_json::from_slice(&raw).with_context(|| {
        format!(
            "invalid workflow-roles inventory {}",
            inventory_path.display()
        )
    })?;
    ensure!(
        manifest.schema_version == 1,
        "unsupported workflow-roles schema version {}",
        manifest.schema_version
    );

    let library = index::load(None)?;
    let mut failures = Vec::new();
    let mut role_counts = BTreeMap::<WorkflowRole, usize>::new();
    let mut seen_symbols = BTreeSet::new();
    let mut total_symbols = 0usize;

    for (package, pkg_info) in &manifest.packages {
        let index_path = Path::new("indexes").join(format!("{package}.json"));
        let Ok(index_bytes) = fs::read(&index_path) else {
            failures.push(format!("{package}: missing {}", index_path.display()));
            continue;
        };
        let bundled: serde_json::Value = serde_json::from_slice(&index_bytes)
            .with_context(|| format!("invalid JSON in {}", index_path.display()))?;
        let bundled_version = bundled["version"].as_str().unwrap_or_default();
        if bundled_version != pkg_info.version {
            failures.push(format!(
                "{package}: manifest pins {} but {} has {}",
                pkg_info.version,
                index_path.display(),
                bundled_version
            ));
        }

        for (symbol, expected) in &pkg_info.symbols {
            total_symbols += 1;
            if !seen_symbols.insert(symbol.as_str()) {
                failures.push(format!(
                    "{package} {symbol}: duplicate entry across packages"
                ));
                continue;
            }
            match index::api(&library, symbol)? {
                None => failures.push(format!(
                    "{package} {symbol} [lookup]: missing from bundled index"
                )),
                Some(entry) => {
                    if entry.callable != Some(expected.callable) {
                        failures.push(format!(
                            "{package} {symbol} [callable]: expected {:?}, found {:?}",
                            expected.callable, entry.callable
                        ));
                    }
                    if entry.workflow_role != Some(expected.role) {
                        failures.push(format!(
                            "{package} {symbol} [role]: expected {}, found {:?}",
                            expected.role, entry.workflow_role
                        ));
                    }
                }
            }
            *role_counts.entry(expected.role).or_default() += 1;
        }
    }

    for &role in WorkflowRole::ALL {
        let count = role_counts.get(&role).copied().unwrap_or(0);
        if count == 0 {
            failures.push(format!("role {role}: contains 0 symbols"));
            continue;
        }
        let listed = index::list_by_role(&library, role, None, Some(count + 5));
        if listed.symbols.len() != count {
            failures.push(format!(
                "role {role} [list]: expected {count} symbols, found {}",
                listed.symbols.len()
            ));
        }
    }

    ensure!(
        failures.is_empty(),
        "workflow-roles coverage failed:\n{}",
        failures.join("\n")
    );
    println!(
        "Workflow-roles coverage passed for {} packages, {} symbols, and {} roles",
        manifest.packages.len(),
        total_symbols,
        WorkflowRole::ALL.len()
    );
    Ok(())
}
