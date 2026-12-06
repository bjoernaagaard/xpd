//! Shared single-walk, single-read file snapshot reused across multi-workflow surveys.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Result;
use ast_grep_language::SupportLang;
use rayon::prelude::*;

use crate::ledger::Tree;
use crate::ledger::fact_cache;
use crate::ledger::gix_source::Listing;

/// One code file captured once for single- or multi-workflow surveys.
#[derive(Debug)]
pub(crate) struct SurveyFile {
    pub(crate) path: PathBuf,
    pub(crate) absolute: PathBuf,
    pub(crate) shown: String,
    pub(crate) tracked: Option<String>,
    pub(crate) named: String,
    pub(crate) language: SupportLang,
    pub(crate) text: Arc<str>,
    pub(crate) content_key: String,
}

impl SurveyFile {
    /// Stable persistent cache key for this file's content and repository paths.
    pub(crate) fn cache_key(&self) -> String {
        fact_cache::file_cache_key(&self.content_key, &self.shown, &self.named)
    }
}

/// All code files under the requested paths, read once for single- or multi-workflow surveys.
#[derive(Debug)]
pub(crate) struct SurveySnapshot {
    pub(crate) listing: Listing,
    pub(crate) files: Vec<SurveyFile>,
}

impl SurveySnapshot {
    /// Walks `paths` and reads only Python files once in parallel.
    pub(crate) fn load_python(
        paths: &[PathBuf],
        tree: Tree<'_>,
        top: Option<&Path>,
        commit: &str,
    ) -> Result<Self> {
        let listing = Listing::of(paths, tree, top, commit)?;
        let files: Vec<SurveyFile> = listing
            .files
            .par_iter()
            .filter(|(_, language)| *language == SupportLang::Python)
            .filter_map(|(path, language)| {
                let text = listing.text(path)?;
                let absolute = listing.absolute(path)?;
                let shown = tree.shown(path);
                let tracked = tree.tracked(&absolute);
                let named = tracked.clone().unwrap_or_else(|| shown.clone());
                let content_key = listing
                    .blob_oid(path)
                    .map_or_else(|| fact_cache::sha256_hex(text.as_bytes()), str::to_owned);
                Some(SurveyFile {
                    path: path.clone(),
                    absolute,
                    shown,
                    tracked,
                    named,
                    language: *language,
                    text,
                    content_key,
                })
            })
            .collect();
        Ok(Self { listing, files })
    }
}
