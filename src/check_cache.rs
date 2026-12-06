//! Persistent pure-Rust content-addressed cache for per-file `xpd check` and `--review` scans.
//!
//! Entries live under `$XDG_CACHE_HOME/xpd/check-v1/`. Writes use an atomic temp-file rename and
//! every read error degrades cleanly to a cache miss.

use std::collections::HashMap;
use std::env;
use std::fmt::Write as _;
use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::catalog::Filters;
use crate::category::RuleCategory;
use crate::embed::cache_folder;
use crate::fix_safety::Applicability;
use crate::pack::{self, EMBEDDED_RULES_DIGEST};
use crate::package_check::{Calls, Seen};
use crate::report::{Issue, Position, RelatedLocation};
use crate::rule_id::RuleId;
use crate::scan::{Fix, Found, Linted};
use crate::settings::Settings;
use crate::severity::Severity;
use crate::venv::Distributions;

const CACHE_SUBDIR: &str = "check-v3";
const MAX_CHECK_ENTRIES: usize = 8192;

fn cache_disabled() -> bool {
    env::var_os("XPD_NO_CACHE").is_some_and(|val| !val.is_empty() && val != "0")
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(64);
    for byte in digest {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

fn atomic_write(path: &Path, bytes: &[u8]) {
    let Some(parent) = path.parent() else {
        return;
    };
    if fs::create_dir_all(parent).is_err() {
        return;
    }
    let tmp = parent.join(format!(
        ".{}.{}.tmp",
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("cache"),
        std::process::id()
    ));
    if fs::write(&tmp, bytes).is_ok() && fs::rename(&tmp, path).is_err() {
        let _ = fs::remove_file(&tmp);
    }
}

fn decode_fix_plan_kind(name: Option<&str>) -> Option<&'static str> {
    match name? {
        "inject-call-arg" => Some("inject-call-arg"),
        "choose-kwarg-enum" => Some("choose-kwarg-enum"),
        "replace-call-args" => Some("replace-call-args"),
        "insert-statement-before" => Some("insert-statement-before"),
        "inject-binding-arg" => Some("inject-binding-arg"),
        "chain-receiver-method" => Some("chain-receiver-method"),
        "rename-module" => Some("rename-module"),
        "rename-symbol" => Some("rename-symbol"),
        "extract-typed-schema" => Some("extract-typed-schema"),
        "add-new-types" => Some("add-new-types"),
        "replace-kwarg-enum-dtype" => Some("replace-kwarg-enum-dtype"),
        "cast-binary-operand" => Some("cast-binary-operand"),
        "prepend-string-prefix" => Some("prepend-string-prefix"),
        "extract-lookup-table" => Some("extract-lookup-table"),
        "scale-comparison-side" => Some("scale-comparison-side"),
        "route-sample-weight" => Some("route-sample-weight"),
        "rewrite-call-target" => Some("rewrite-call-target"),
        "defer-import-side-effect" => Some("defer-import-side-effect"),
        "migrate-scope-rng" => Some("migrate-scope-rng"),
        "add-project-dependency" => Some("add-project-dependency"),
        "replace-node" => Some("replace-node"),
        "refactor-brief" => Some("refactor-brief"),
        _ => None,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedIssue {
    id: RuleId,
    category: RuleCategory,
    file: PathBuf,
    position: Option<Position>,
    severity: Severity,
    message: String,
    fix: Option<Applicability>,
    fix_plan: Option<String>,
    help: Option<String>,
    #[serde(default)]
    related: Vec<RelatedLocation>,
}

impl From<&Issue> for CachedIssue {
    fn from(issue: &Issue) -> Self {
        Self {
            id: issue.id.clone(),
            category: issue.category,
            file: issue.file.clone(),
            position: issue.position,
            severity: issue.severity,
            message: issue.message.clone(),
            fix: issue.fix,
            fix_plan: issue.fix_plan.map(str::to_owned),
            help: issue.help.clone(),
            related: issue.related.clone(),
        }
    }
}

impl From<CachedIssue> for Issue {
    fn from(cached: CachedIssue) -> Self {
        Self {
            id: cached.id,
            category: cached.category,
            file: cached.file,
            position: cached.position,
            severity: cached.severity,
            message: cached.message,
            fix: cached.fix,
            fix_plan: decode_fix_plan_kind(cached.fix_plan.as_deref()),
            help: cached.help,
            related: cached.related,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedFound {
    issue: CachedIssue,
    range: Range<usize>,
    fix: Option<Fix>,
}

impl From<&Found> for CachedFound {
    fn from(found: &Found) -> Self {
        Self {
            issue: CachedIssue::from(found.raw_issue()),
            range: found.range.clone(),
            fix: found.fix.clone(),
        }
    }
}

impl From<CachedFound> for Found {
    fn from(cached: CachedFound) -> Self {
        Self::from_cached(Issue::from(cached.issue), cached.range, cached.fix)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedLinted {
    found: Vec<CachedFound>,
    calls: Vec<(String, String, Seen)>,
}

impl From<&Linted> for CachedLinted {
    fn from(linted: &Linted) -> Self {
        Self {
            found: linted.found.iter().map(CachedFound::from).collect(),
            calls: linted.calls.entries(),
        }
    }
}

impl From<CachedLinted> for Linted {
    fn from(cached: CachedLinted) -> Self {
        Self {
            found: cached.found.into_iter().map(Found::from).collect(),
            calls: Calls::from_entries(cached.calls),
            cross_file: false,
        }
    }
}

#[derive(Serialize, Deserialize)]
struct StoredCheckCache {
    rules_fingerprint: String,
    entries: HashMap<String, CachedLinted>,
}

/// Content-addressed per-project cache of full-report per-file lint results.
pub(crate) struct CheckCache {
    path: Option<PathBuf>,
    rules_fingerprint: String,
    entries: HashMap<String, CachedLinted>,
}

impl CheckCache {
    /// Opens an existing cache for `root`, or an inert cache when disabled or uncacheable.
    pub(crate) fn open(
        root: &Path,
        local_config: Option<&Path>,
        settings: &Settings,
        filters: &Filters,
        installed: Option<&Distributions>,
    ) -> Self {
        if cache_disabled() || local_config.is_some() {
            return Self::disabled();
        }
        let Ok(base) = cache_folder() else {
            return Self::disabled();
        };
        let canonical = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
        let project_key = sha256_hex(canonical.as_os_str().as_encoded_bytes());
        let rules_fingerprint = compute_fingerprint(settings, filters, installed);
        let path = base.join(CACHE_SUBDIR).join(format!("{project_key}.json"));
        let entries = fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<StoredCheckCache>(&bytes).ok())
            .filter(|stored| stored.rules_fingerprint == rules_fingerprint)
            .map_or_else(HashMap::new, |stored| stored.entries);
        Self {
            path: Some(path),
            rules_fingerprint,
            entries,
        }
    }

    fn disabled() -> Self {
        Self {
            path: None,
            rules_fingerprint: String::new(),
            entries: HashMap::new(),
        }
    }

    pub(crate) fn is_enabled(&self) -> bool {
        self.path.is_some()
    }

    pub(crate) fn key_for(path: &Path, source: &str) -> String {
        let mut hasher = Sha256::new();
        hasher.update(path.as_os_str().as_encoded_bytes());
        hasher.update([0]);
        hasher.update(source.as_bytes());
        let digest = hasher.finalize();
        let mut hex = String::with_capacity(64);
        for byte in digest {
            let _ = write!(hex, "{byte:02x}");
        }
        hex
    }

    pub(crate) fn get(&self, key: &str) -> Option<Linted> {
        self.entries.get(key).cloned().map(Linted::from)
    }

    pub(crate) fn save_updates(&mut self, updates: Vec<(String, &Linted)>) {
        let Some(path) = self.path.as_ref() else {
            return;
        };
        let to_store: Vec<(String, CachedLinted)> = updates
            .into_iter()
            .filter(|(_, linted)| !linted.cross_file)
            .map(|(key, linted)| (key, CachedLinted::from(linted)))
            .collect();
        if to_store.is_empty() {
            return;
        }
        if self.entries.len() + to_store.len() > MAX_CHECK_ENTRIES {
            let keep = MAX_CHECK_ENTRIES.saturating_sub(to_store.len());
            if keep == 0 {
                self.entries.clear();
            } else {
                let drop_count = self.entries.len().saturating_sub(keep);
                let doomed: Vec<String> = self.entries.keys().take(drop_count).cloned().collect();
                for key in doomed {
                    self.entries.remove(&key);
                }
            }
        }
        for (key, value) in to_store {
            self.entries.insert(key, value);
        }
        let stored = StoredCheckCache {
            rules_fingerprint: self.rules_fingerprint.clone(),
            entries: std::mem::take(&mut self.entries),
        };
        if let Ok(bytes) = serde_json::to_vec(&stored) {
            atomic_write(path, &bytes);
        }
        self.entries = stored.entries;
    }
}

fn compute_fingerprint(
    settings: &Settings,
    filters: &Filters,
    installed: Option<&Distributions>,
) -> String {
    let mut fp = format!(
        "v={}\0d={}\0s={settings:?}\0sev={:?}\0",
        env!("CARGO_PKG_VERSION"),
        EMBEDDED_RULES_DIGEST,
        filters.severity,
    );
    let mut rules = filters.rules.clone();
    rules.sort();
    for rule in &rules {
        let _ = write!(fp, "{rule},");
    }
    fp.push('\0');
    match installed {
        None => fp.push_str("env=none"),
        Some(dist) => {
            fp.push_str("env=some:");
            for version in pack::installed_versions(Some(dist)) {
                match version {
                    Some(ver) => {
                        let _ = write!(fp, "{ver};");
                    }
                    None => fp.push(';'),
                }
            }
            fp.push('|');
            pack::write_package_check_env_fingerprint(dist, &mut fp);
        }
    }
    sha256_hex(fp.as_bytes())
}
