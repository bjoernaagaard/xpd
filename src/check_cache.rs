//! Persistent pure-Rust content-addressed cache for per-file `xpd check` and `--review` scans.
//!
//! Entries live under `$XDG_CACHE_HOME/xpd/check-v3/`. Writes use an atomic temp-file rename and
//! every read error degrades cleanly to a cache miss. `trim_cache` limits the total size.

use std::collections::HashMap;
use std::env;
use std::fmt::Write as _;
use std::fs;
use std::io::Write as _;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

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
use crate::scan::{FileFix, Found, Linted};
use crate::settings::Settings;
use crate::severity::Severity;
use crate::venv::Distributions;

const CACHE_SUBDIR: &str = "check-v3";
const MAX_CHECK_ENTRIES: usize = 8192;
const VERSIONED_CACHE_PREFIXES: [&str; 2] = ["check-v", "workspace-facts-v"];
pub(crate) const MAX_CACHE_BYTES: u64 = 5 * 1024 * 1024 * 1024;

/// Whether `XPD_NO_CACHE` turns the persistent caches off.
pub(crate) fn cache_disabled() -> bool {
    env::var_os("XPD_NO_CACHE").is_some_and(|val| !val.is_empty() && val != "0")
}

/// Writes `bytes` to a private temporary file beside `path` and renames it over `path`, so a
/// reader sees the old or the new entry. A cache that cannot be written is a later miss.
pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) {
    let Some(parent) = path.parent() else {
        return;
    };
    if fs::create_dir_all(parent).is_err() {
        return;
    }
    let Ok(mut file) = tempfile::NamedTempFile::new_in(parent) else {
        return;
    };
    if file.write_all(bytes).is_ok() {
        let _ = file.persist(path);
    }
}

/// Marks a cache file as used, so `trim_cache` removes it after files that no run has read.
pub(crate) fn mark_used(path: &Path) {
    if let Ok(file) = fs::File::options().append(true).open(path) {
        let _ = file.set_modified(SystemTime::now());
    }
}

/// Deletes the least recently used check and workspace files under `base` until the rest fit in
/// `max_bytes`. It covers every schema version, because each project path has its own files and
/// nothing else removes them when the project or the version is gone. The newest file always stays.
pub(crate) fn trim_cache(base: &Path, max_bytes: u64) {
    let Ok(folders) = fs::read_dir(base) else {
        return;
    };
    let mut files: Vec<(SystemTime, u64, PathBuf)> = folders
        .flatten()
        .filter(|folder| {
            let name = folder.file_name();
            VERSIONED_CACHE_PREFIXES
                .iter()
                .any(|prefix| name.to_string_lossy().starts_with(prefix))
        })
        .filter_map(|folder| fs::read_dir(folder.path()).ok())
        .flat_map(Iterator::flatten)
        .filter_map(|entry| {
            let meta = entry.metadata().ok().filter(fs::Metadata::is_file)?;
            Some((meta.modified().ok()?, meta.len(), entry.path()))
        })
        .collect();
    files.sort_unstable_by(|left, right| right.cmp(left));
    let mut kept = 0_u64;
    for (index, (_, len, path)) in files.iter().enumerate() {
        kept = kept.saturating_add(*len);
        if index > 0 && kept > max_bytes {
            let _ = fs::remove_file(path);
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedIssue {
    id: RuleId,
    category: RuleCategory,
    file: PathBuf,
    position: Option<Position>,
    #[serde(default)]
    primary_span: Option<Range<usize>>,
    severity: Severity,
    message: String,
    fix: Option<Applicability>,
    fix_plan: Option<crate::fix_spec::FixPlanKind>,
    help: Option<String>,
    #[serde(default)]
    related: Vec<RelatedLocation>,
    #[serde(default)]
    symbol: Option<String>,
}

impl From<&Issue> for CachedIssue {
    fn from(issue: &Issue) -> Self {
        Self {
            id: issue.id.clone(),
            category: issue.category,
            file: issue.file.clone(),
            position: issue.position,
            primary_span: issue.primary_span.clone(),
            severity: issue.severity,
            message: issue.message.clone(),
            fix: issue.fix,
            fix_plan: issue.fix_plan,
            help: issue.help.clone(),
            related: issue.related.clone(),
            symbol: issue.symbol.clone(),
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
            primary_span: cached.primary_span,
            severity: cached.severity,
            message: cached.message,
            fix: cached.fix,
            fix_plan: cached.fix_plan,
            help: cached.help,
            related: cached.related,
            symbol: cached.symbol,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedFound {
    issue: CachedIssue,
    range: Range<usize>,
    fix: Option<FileFix>,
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
            optimize_deferred: false,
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
        let project_key =
            crate::fix_plan::plan::sha256_hex(canonical.as_os_str().as_encoded_bytes());
        let rules_fingerprint = compute_fingerprint(settings, filters, installed);
        let path = base.join(CACHE_SUBDIR).join(format!("{project_key}.json"));
        let entries = fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<StoredCheckCache>(&bytes).ok())
            .filter(|stored| stored.rules_fingerprint == rules_fingerprint)
            .map_or_else(HashMap::new, |stored| stored.entries);
        mark_used(&path);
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
        faster_hex::hex_string(&hasher.finalize())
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

/// Appends the xpd build to a cache fingerprint: the git SHA the binary was built from, plus the
/// running executable's size and mtime. The SHA changes on every dev commit; the size and mtime
/// change on every rebuild, including one from uncommitted edits. A release binary keeps all
/// three until it is replaced, so its caches stay warm.
pub(crate) fn append_binary_stamp(fp: &mut String) {
    let _ = write!(fp, "sha={}\0", env!("XPD_BUILD_SHA"));
    if let Ok(meta) = env::current_exe().and_then(|path| fs::metadata(&path)) {
        let mtime_nanos = meta
            .modified()
            .ok()
            .and_then(|ts| ts.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |dur| dur.as_nanos());
        let _ = write!(fp, "exe={}:{mtime_nanos}\0", meta.len());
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
    append_binary_stamp(&mut fp);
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
    crate::fix_plan::plan::sha256_hex(fp.as_bytes())
}

#[cfg(test)]
#[path = "../tests/unit/cache_trim.rs"]
mod tests;
