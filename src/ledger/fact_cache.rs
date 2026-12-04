//! Persistent pure-Rust content-addressed cache for per-file enhancement facts and git diffs.
//!
//! Entries live under `$XDG_CACHE_HOME/xpd/survey-v1/` (or the platform cache folder). Every
//! write uses an atomic temp-file rename and every read error degrades cleanly to a cache miss,
//! so a corrupt or unwritable cache never fails a survey.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::catalog::Catalog;
use crate::embed::cache_folder;
use crate::ledger::{FindingPlace, LedgerFinding, Tree, WorkflowId};
use crate::pack::{self, EMBEDDED_RULES_DIGEST, TrackRuleSet};
use crate::settings::Settings;
use crate::venv::Venv;

const CACHE_SUBDIR: &str = "survey-v1";
const MAX_TRACK_ENTRIES: usize = 4096;
const MAX_HISTORY_ENTRIES: usize = 4096;

/// Serializable copy of [`LedgerFinding`] preserving `key` and `weight` for cache round-trips.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct CachedFinding<K> {
    pub(crate) kind: K,
    pub(crate) key: String,
    pub(crate) places: Vec<FindingPlace>,
    pub(crate) evidence: String,
    pub(crate) weight: usize,
}

impl<K> From<&LedgerFinding<K>> for CachedFinding<K>
where
    K: Copy,
{
    fn from(finding: &LedgerFinding<K>) -> Self {
        Self {
            kind: finding.kind,
            key: finding.key.clone(),
            places: finding.places.clone(),
            evidence: finding.evidence.clone(),
            weight: finding.weight,
        }
    }
}

impl<K> From<CachedFinding<K>> for LedgerFinding<K> {
    fn from(cached: CachedFinding<K>) -> Self {
        Self {
            kind: cached.kind,
            key: cached.key,
            places: cached.places,
            evidence: cached.evidence,
            weight: cached.weight,
        }
    }
}

fn cache_disabled() -> bool {
    env::var_os("XPD_NO_CACHE").is_some_and(|val| !val.is_empty() && val != "0")
}

fn cache_root() -> Option<PathBuf> {
    if cache_disabled() {
        return None;
    }
    cache_folder().ok().map(|dir| dir.join(CACHE_SUBDIR))
}

/// Computes a lowercase hex SHA-256 digest of `bytes`.
pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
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

/// Whether a recorded review snapshot expands the checklist to all modules or active findings only.
#[derive(Debug, Clone, Copy)]
pub(crate) enum ChecklistScope {
    Active,
    AllModules,
}

impl ChecklistScope {
    fn tag(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::AllModules => "all",
        }
    }
}

/// Whether installed virtual-environment package versions contribute to a workflow's cache key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum VenvFingerprint {
    Included,
    Ignored,
}

fn workflow_venv_fingerprint(workflow: WorkflowId) -> VenvFingerprint {
    if matches!(workflow, WorkflowId::Discover | WorkflowId::Untangle) {
        VenvFingerprint::Ignored
    } else {
        VenvFingerprint::Included
    }
}

/// Resolves the canonical project root key and rules fingerprint for a workflow's persistent cache.
/// Returns `None` when caching is disabled or a local `xpd.yml` config overrides embedded rules.
pub(crate) fn workflow_cache_context(
    paths: &[PathBuf],
    tree: Tree<'_>,
    workflow: WorkflowId,
    venv_fingerprint: VenvFingerprint,
    extra_fingerprint: &str,
) -> Option<(PathBuf, String)> {
    let root = cache_root()?;
    let project_root = tree
        .top
        .map(Path::to_path_buf)
        .or_else(|| {
            let first = paths.first()?;
            let absolute = fs::canonicalize(first).ok()?;
            Some(if absolute.is_dir() {
                absolute
            } else {
                absolute.parent().unwrap_or(&absolute).to_path_buf()
            })
        })
        .unwrap_or_else(|| PathBuf::from("."));
    if Catalog::config(&project_root, None)
        .ok()
        .flatten()
        .is_some()
    {
        return None;
    }
    let settings = Settings::find(&project_root).ok()?;
    let mut fp = format!(
        "v={}\0g={}\0d={}\0w={}\0s={:?}\0e={extra_fingerprint}\0",
        env!("CARGO_PKG_VERSION"),
        env!("XPD_BUILD_SHA"),
        EMBEDDED_RULES_DIGEST,
        workflow.as_str(),
        settings.style,
    );
    if venv_fingerprint == VenvFingerprint::Included {
        let venv = Venv::find_from(&project_root);
        let installed = venv.as_ref().map(Venv::distributions);
        for version in pack::installed_versions(installed.as_ref()) {
            match version {
                Some(ver) => {
                    let _ = write!(fp, "{ver};");
                }
                None => fp.push(';'),
            }
        }
    }
    let project_key = sha256_hex(project_root.as_os_str().as_encoded_bytes());
    let file_path = root
        .join("tracks")
        .join(format!("{project_key}-{}.json", workflow.as_str()));
    Some((file_path, sha256_hex(fp.as_bytes())))
}

#[derive(Serialize, Deserialize)]
struct StoredTrackCache<V> {
    rules_fingerprint: String,
    entries: HashMap<String, V>,
}

/// Loaded per-project, per-track content-addressed cache of file facts.
pub(crate) struct TrackFileCache<V> {
    path: Option<PathBuf>,
    rules_fingerprint: String,
    entries: HashMap<String, V>,
}

impl<V: Serialize + DeserializeOwned> TrackFileCache<V> {
    /// Opens an existing cache matching `rules_fingerprint`, or an empty cache on miss/mismatch.
    pub(crate) fn open(paths: &[PathBuf], tree: Tree<'_>, track: TrackRuleSet) -> Self {
        let workflow = track.workflow();
        Self::open_workflow(
            paths,
            tree,
            workflow,
            workflow_venv_fingerprint(workflow),
            "",
        )
    }

    /// Opens an existing per-workflow cache matching its rules and extra configuration fingerprint.
    pub(crate) fn open_workflow(
        paths: &[PathBuf],
        tree: Tree<'_>,
        workflow: WorkflowId,
        venv_fingerprint: VenvFingerprint,
        extra_fingerprint: &str,
    ) -> Self {
        let Some((path, rules_fingerprint)) =
            workflow_cache_context(paths, tree, workflow, venv_fingerprint, extra_fingerprint)
        else {
            return Self {
                path: None,
                rules_fingerprint: String::new(),
                entries: HashMap::new(),
            };
        };
        let entries = fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<StoredTrackCache<V>>(&bytes).ok())
            .filter(|stored| stored.rules_fingerprint == rules_fingerprint)
            .map_or_else(HashMap::new, |stored| stored.entries);
        Self {
            path: Some(path),
            rules_fingerprint,
            entries,
        }
    }

    /// Looks up cached facts for `key`.
    pub(crate) fn get(&self, key: &str) -> Option<&V> {
        self.entries.get(key)
    }

    /// Merges newly computed `updates` and persists the cache atomically when non-empty.
    pub(crate) fn save_updates(&mut self, updates: Vec<(String, V)>) {
        if updates.is_empty() {
            return;
        }
        let Some(path) = self.path.as_ref() else {
            return;
        };
        if self.entries.len() + updates.len() > MAX_TRACK_ENTRIES {
            let keep = MAX_TRACK_ENTRIES.saturating_sub(updates.len());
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
        for (key, value) in updates {
            self.entries.insert(key, value);
        }
        let stored = StoredTrackCache {
            rules_fingerprint: self.rules_fingerprint.clone(),
            entries: std::mem::take(&mut self.entries),
        };
        if let Ok(bytes) = serde_json::to_vec(&stored) {
            atomic_write(path, &bytes);
        }
        self.entries = stored.entries;
    }
}

/// Builds a stable cache key for one file entry across working-tree and commit surveys.
pub(crate) fn file_cache_key(content_key: &str, shown: &str, named: &str) -> String {
    format!("{content_key}\0{shown}\0{named}")
}

/// Loads cached immutable `commit_oid -> changed_files` entries for repository `top`.
pub(crate) fn load_history_cache(top: &Path) -> (Option<PathBuf>, HashMap<String, Vec<String>>) {
    let Some(root) = cache_root() else {
        return (None, HashMap::new());
    };
    let repo_key = sha256_hex(top.as_os_str().as_encoded_bytes());
    let path = root.join("history").join(format!("{repo_key}.tsv"));
    let mut map = HashMap::new();
    if let Ok(text) = fs::read_to_string(&path) {
        for line in text.lines() {
            let mut parts = line.split('\t');
            let Some(oid) = parts.next() else {
                continue;
            };
            if oid.is_empty() {
                continue;
            }
            let files: Vec<String> = parts
                .filter(|part| !part.is_empty())
                .map(str::to_owned)
                .collect();
            map.insert(oid.to_owned(), files);
        }
    }
    (Some(path), map)
}

/// Persisted finding IDs, checklist owners, and optional stage evidence for one immutable git commit.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct CommitSurveySnapshot {
    pub(super) findings: BTreeSet<String>,
    pub(super) checklist_owners: BTreeMap<String, (String, bool)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) feature_evidence: Option<super::feature_evidence::FeatureEvidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) model_evidence: Option<super::model_evidence::ModelEvidence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) chart_evidence: Option<super::chart_evidence::ChartEvidence>,
    /// The ids in `findings` that are advice.
    pub(super) advice: BTreeSet<String>,
}

fn commit_snapshot_path(
    top: &Path,
    workflow: WorkflowId,
    commit_oid: &str,
    paths: &[PathBuf],
    scope: ChecklistScope,
    adapter: Option<&str>,
) -> Option<PathBuf> {
    let root = cache_root()?;
    let tree = Tree {
        top: Some(top),
        shown_from: None,
    };
    let (_, rules_fp) = workflow_cache_context(
        paths,
        tree,
        workflow,
        workflow_venv_fingerprint(workflow),
        "",
    )?;
    let mut key_buf = format!(
        "advice\0{}\0{}\0{commit_oid}\0{}\0{rules_fp}\0{}",
        top.display(),
        workflow.as_str(),
        scope.tag(),
        adapter.unwrap_or(""),
    );
    for path in paths {
        key_buf.push('\0');
        key_buf.push_str(&path.to_string_lossy());
    }
    let digest = sha256_hex(key_buf.as_bytes());
    Some(root.join("commits").join(format!("{digest}.json")))
}

/// Loads a cached commit-level finding, checklist, and evidence snapshot for any ledger workflow.
pub(super) fn load_commit_snapshot(
    top: &Path,
    workflow: WorkflowId,
    commit_oid: &str,
    paths: &[PathBuf],
    scope: ChecklistScope,
    adapter: Option<&str>,
) -> Option<CommitSurveySnapshot> {
    let path = commit_snapshot_path(top, workflow, commit_oid, paths, scope, adapter)?;
    let bytes = fs::read(&path).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Atomically persists a commit-level finding, checklist, and evidence snapshot for any ledger workflow.
pub(super) fn save_commit_snapshot(
    top: &Path,
    workflow: WorkflowId,
    commit_oid: &str,
    paths: &[PathBuf],
    scope: ChecklistScope,
    adapter: Option<&str>,
    snapshot: &CommitSurveySnapshot,
) {
    let Some(path) = commit_snapshot_path(top, workflow, commit_oid, paths, scope, adapter) else {
        return;
    };
    if let Ok(bytes) = serde_json::to_vec(snapshot) {
        atomic_write(&path, &bytes);
    }
}

/// Atomically persists cached commit-diff entries (capped to [`MAX_HISTORY_ENTRIES`]).
pub(crate) fn save_history_cache(path: &Path, entries: &HashMap<String, Vec<String>>) {
    let mut out = String::new();
    for (oid, files) in entries.iter().take(MAX_HISTORY_ENTRIES) {
        out.push_str(oid);
        for file in files {
            out.push('\t');
            out.push_str(file);
        }
        out.push('\n');
    }
    atomic_write(path, out.as_bytes());
}
