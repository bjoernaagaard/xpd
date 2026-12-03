//! Unified parallel, cached, single-parse execution engine for ledger workflow surveys.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::OnceLock;

use anyhow::Result;
use ast_grep_language::SupportLang;
use rayon::prelude::*;
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::catalog::Catalog;
use crate::ledger::fact_cache::{TrackFileCache, VenvFingerprint};
use crate::ledger::python_ast;
use crate::ledger::survey_snapshot::{SurveyFile, SurveySnapshot};
use crate::ledger::{self, Tree, WorkflowId};
use crate::pack::{self, WorkflowRuleSelection};
use crate::scan::ScanCache;
use crate::syntax;
use crate::workspace::Workspace;

/// Shared declarative contract for static and optional-adapter ledger workflow surveys.
pub(crate) trait WorkflowSurvey: Sync {
    /// Serializable per-file facts cached across runs by file content hash and workflow rules.
    type FileFacts: Clone + Serialize + DeserializeOwned + Send + Sync;
    /// Runtime adapter output computed in parallel with static file scanning.
    type RuntimeFacts: Send;
    /// Final workflow survey result assembled deterministically from file and runtime facts.
    type Output;

    /// Registered workflow identity used for pack and file-cache keys.
    fn workflow(&self) -> WorkflowId;

    /// Whether embedded rule matching depends on installed virtual-environment versions.
    fn venv_fingerprint(&self) -> VenvFingerprint {
        VenvFingerprint::Included
    }

    /// Extra cache-key salt for workflow configuration files or flags affecting per-file facts.
    fn extra_cache_fingerprint(&self) -> String {
        String::new()
    }

    /// Fast prefilter executed before cache lookup or parsing.
    fn accepts_file(&self, file: &SurveyFile) -> bool {
        file.language == SupportLang::Python
    }

    /// Declarative embedded rule predicate compiled lazily for imported modules only.
    fn rule_selection(&self) -> Option<WorkflowRuleSelection<'_>>;

    /// Whether to install an `O(N)` `PythonScopeIndex` around `survey_file` for `O(1)` lookups.
    fn uses_scope_index(&self) -> bool {
        false
    }

    /// Extracts cacheable per-file facts from one already-parsed file.
    fn survey_file(
        &self,
        file: &SurveyFile,
        root: &syntax::Root,
        lint: Option<(&Workspace, &ScanCache<'_>)>,
    ) -> Self::FileFacts;

    /// Runs optional external runtime adapters concurrently with static scanning.
    fn run_runtime(&self) -> Result<Self::RuntimeFacts>;

    /// Combines ordered per-file facts and runtime facts into the workflow survey output.
    fn aggregate(
        &self,
        snapshot: &SurveySnapshot,
        files: Vec<(&SurveyFile, Self::FileFacts)>,
        runtime: Self::RuntimeFacts,
    ) -> Result<Self::Output>;
}

/// Lazily populated parsed syntax trees shared across multi-workflow `xpd audit` passes.
pub(crate) type SharedParsedRoots = [OnceLock<syntax::Root>];

/// Runs `workflow` over an already-loaded `snapshot`, lazily sharing parses via `parsed_roots`.
pub(crate) fn run_on_snapshot<W: WorkflowSurvey>(
    paths: &[PathBuf],
    tree: Tree<'_>,
    snapshot: &SurveySnapshot,
    parsed_roots: Option<&SharedParsedRoots>,
    workflow: &W,
) -> Result<W::Output> {
    let accepted: Vec<(usize, &SurveyFile)> = snapshot
        .files
        .iter()
        .enumerate()
        .filter(|(_, file)| workflow.accepts_file(file))
        .collect();
    let (static_result, runtime_result) = rayon::join(
        || scan_static_files(paths, tree, &accepted, parsed_roots, workflow),
        || workflow.run_runtime(),
    );
    let ordered = static_result?;
    let runtime = runtime_result?;
    workflow.aggregate(snapshot, ordered, runtime)
}

fn scan_static_files<'a, W: WorkflowSurvey>(
    paths: &[PathBuf],
    tree: Tree<'_>,
    accepted: &[(usize, &'a SurveyFile)],
    parsed_roots: Option<&SharedParsedRoots>,
    workflow: &W,
) -> Result<Vec<(&'a SurveyFile, W::FileFacts)>> {
    let extra = workflow.extra_cache_fingerprint();
    let mut cache = TrackFileCache::<W::FileFacts>::open_workflow(
        paths,
        tree,
        workflow.workflow(),
        workflow.venv_fingerprint(),
        &extra,
    );
    let mut slots: Vec<Option<W::FileFacts>> = Vec::with_capacity(accepted.len());
    let mut misses: Vec<(usize, usize, &SurveyFile, String)> = Vec::new();
    for (slot_idx, &(snapshot_idx, file)) in accepted.iter().enumerate() {
        let key = file.cache_key();
        if let Some(hit) = cache.get(&key) {
            slots.push(Some(hit.clone()));
        } else {
            slots.push(None);
            misses.push((slot_idx, snapshot_idx, file, key));
        }
    }
    if !misses.is_empty() {
        let workspace = open_narrowed_workspace(paths, tree, &misses, workflow)?;
        let scan_cache = workspace.as_ref().map(Workspace::scan_cache);
        let lint = workspace.as_ref().zip(scan_cache.as_ref());
        let use_scope = workflow.uses_scope_index();
        let computed: Vec<(usize, String, W::FileFacts)> = misses
            .into_par_iter()
            .map(|(slot_idx, snapshot_idx, file, key)| {
                let owned;
                let root = if let Some(roots) = parsed_roots {
                    roots[snapshot_idx].get_or_init(|| syntax::parse_as(&file.text, file.language))
                } else {
                    owned = syntax::parse_as(&file.text, file.language);
                    &owned
                };
                let facts = if use_scope && file.language == SupportLang::Python {
                    python_ast::with_scope_index(root, || workflow.survey_file(file, root, lint))
                } else {
                    workflow.survey_file(file, root, lint)
                };
                (slot_idx, key, facts)
            })
            .collect();
        let mut updates = Vec::with_capacity(computed.len());
        for (slot_idx, key, facts) in computed {
            updates.push((key, facts.clone()));
            slots[slot_idx] = Some(facts);
        }
        cache.save_updates(updates);
    }
    Ok(accepted
        .iter()
        .zip(slots)
        .filter_map(|(&(_, file), facts)| Some((file, facts?)))
        .collect())
}

fn open_narrowed_workspace<W: WorkflowSurvey>(
    paths: &[PathBuf],
    tree: Tree<'_>,
    misses: &[(usize, usize, &SurveyFile, String)],
    workflow: &W,
) -> Result<Option<Workspace>> {
    let Some(selection) = workflow.rule_selection() else {
        return Ok(None);
    };
    let needed: HashSet<&str> = misses
        .par_iter()
        .filter(|(_, _, file, _)| file.language == SupportLang::Python)
        .flat_map_iter(|(_, _, file, _)| pack::source_modules(&file.text))
        .collect();
    let has_local_config = tree
        .top
        .and_then(|root| Catalog::config(root, None).ok().flatten())
        .is_some();
    if needed.is_empty() && !has_local_config {
        return Ok(None);
    }
    let workspace = ledger::workflow_rules_workspace(paths, tree, &selection, Some(&needed))?;
    if workspace.catalog.packs.is_empty() {
        return Ok(None);
    }
    Ok(Some(workspace))
}
