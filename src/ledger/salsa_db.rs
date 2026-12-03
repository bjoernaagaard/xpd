//! Incremental commit-diff memoization for ledger gate probes, on `salsa` 0.28.6.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

/// How many commit diffs stay in memory at once.
pub(crate) const COMMIT_DIFF_LRU: usize = 2048;

/// The changed files of one commit, captured by the caller from a tree diff.
#[salsa::input]
pub(crate) struct CommitDiff {
    /// The full id of the commit.
    #[returns(deref)]
    pub(crate) commit_oid: String,
    /// The paths the commit changed below the top of the repository, in path order.
    pub(crate) changed_files: Vec<String>,
}

/// A commit by its full id. Commits do not change, so one id always names one diff.
#[salsa::interned]
pub(crate) struct CommitId<'db> {
    /// The full id of the commit.
    #[returns(deref)]
    pub(crate) oid: String,
}

/// The paths that `commit` changed, memoized from the caller's captured diff.
#[salsa::tracked(lru = 2048, returns(ref))]
pub(crate) fn commit_changed_files(
    db: &dyn salsa::Database,
    commit: CommitId<'_>,
    diff: CommitDiff,
) -> Arc<[String]> {
    debug_assert_eq!(
        commit.oid(db),
        diff.commit_oid(db),
        "a commit key and its diff name two commits"
    );
    Arc::from(diff.changed_files(db).clone())
}

struct SurveyCache {
    db: salsa::DatabaseImpl,
    commits: HashMap<String, CommitDiff>,
}

impl SurveyCache {
    fn new() -> Self {
        let mut db = salsa::DatabaseImpl::new();
        commit_changed_files::set_lru_capacity(&mut db, COMMIT_DIFF_LRU);
        Self {
            db,
            commits: HashMap::new(),
        }
    }
}

thread_local! {
    static SURVEY_CACHE: RefCell<SurveyCache> = RefCell::new(SurveyCache::new());
}

/// Returns memoized changed files for a commit pair key via Salsa's `commit_changed_files`.
pub(crate) fn cached_commit_diff(
    commit_key: &str,
    load: impl FnOnce() -> anyhow::Result<Vec<String>>,
) -> anyhow::Result<Arc<[String]>> {
    SURVEY_CACHE.with(|cell| {
        let mut cache = cell.borrow_mut();
        let diff = if let Some(&existing) = cache.commits.get(commit_key) {
            existing
        } else {
            let changed = load()?;
            let created = CommitDiff::new(&cache.db, commit_key.to_owned(), changed);
            cache.commits.insert(commit_key.to_owned(), created);
            created
        };
        let id = CommitId::new(&cache.db, commit_key.to_owned());
        Ok(Arc::clone(commit_changed_files(&cache.db, id, diff)))
    })
}
