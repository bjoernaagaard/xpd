//! Shared single-walk, single-read file snapshot reused across `xpd enhance` tracks.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Result;
use ast_grep_language::SupportLang;
use rayon::prelude::*;

use crate::ledger::Tree;
use crate::ledger::fact_cache;
use crate::ledger::gix_source::Listing;
use crate::untangle::zones::{is_generated_content, is_minified_js};

/// One code file captured once for single- or multi-track enhancement surveys.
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
    pub(crate) generated: bool,
    pub(crate) minified: bool,
}

impl SurveyFile {
    /// Whether this file should be skipped by mechanical code-quality surveys.
    pub(crate) fn skip_mechanical(&self) -> bool {
        self.generated || self.minified
    }

    /// Stable persistent cache key for this file's content and repository paths.
    pub(crate) fn cache_key(&self) -> String {
        fact_cache::file_cache_key(&self.content_key, &self.shown, &self.named)
    }
}

/// All code files under the requested paths, read once for single- or multi-track surveys.
#[derive(Debug)]
pub(crate) struct SurveySnapshot {
    pub(crate) listing: Listing,
    pub(crate) files: Vec<SurveyFile>,
}

impl SurveySnapshot {
    /// Walks `paths` and reads each code file once in parallel.
    pub(crate) fn load(
        paths: &[PathBuf],
        tree: Tree<'_>,
        top: Option<&Path>,
        commit: &str,
    ) -> Result<Self> {
        Self::load_filtered(paths, tree, top, commit, |_| true)
    }

    /// Walks `paths` and reads only Python files once in parallel.
    pub(crate) fn load_python(
        paths: &[PathBuf],
        tree: Tree<'_>,
        top: Option<&Path>,
        commit: &str,
    ) -> Result<Self> {
        Self::load_filtered(paths, tree, top, commit, |lang| lang == SupportLang::Python)
    }

    fn load_filtered(
        paths: &[PathBuf],
        tree: Tree<'_>,
        top: Option<&Path>,
        commit: &str,
        keep: impl Fn(SupportLang) -> bool + Sync,
    ) -> Result<Self> {
        let listing = Listing::of(paths, tree, top, commit)?;
        let files: Vec<SurveyFile> = listing
            .files
            .par_iter()
            .filter(|(_, language)| keep(*language))
            .filter_map(|(path, language)| {
                let text = listing.text(path)?;
                let absolute = listing.absolute(path)?;
                let shown = tree.shown(path);
                let tracked = tree.tracked(&absolute);
                let named = tracked.clone().unwrap_or_else(|| shown.clone());
                let content_key = listing
                    .blob_oid(path)
                    .map_or_else(|| fact_cache::sha256_hex(text.as_bytes()), str::to_owned);
                let shown_path = Path::new(&shown);
                let minified = is_minified_js(shown_path, &text);
                let generated = minified || is_generated_content(shown_path, &text);
                Some(SurveyFile {
                    path: path.clone(),
                    absolute,
                    shown,
                    tracked,
                    named,
                    language: *language,
                    text,
                    content_key,
                    generated,
                    minified,
                })
            })
            .collect();
        Ok(Self { listing, files })
    }
}
