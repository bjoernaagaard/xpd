//! Reviews proposed rule fixes before writing the accepted edits.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::{self, IsTerminal as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;

use anyhow::{Context as _, Result, ensure};
use rayon::prelude::*;
use xpd_fix::edit::{range_of, text_of};

use crate::catalog::Catalog;
use crate::check_cache::CheckCache;
use crate::detection::{Demand, Detected};
use crate::fix_safety::Applicability;
use crate::pack::Pack;
use crate::scan::{self, Batch, FileFix, Linted, ScanCache, Scanned, ScannedFile};
use crate::settings::Settings;
use crate::source::{File, language_of};
use crate::venv::Distributions;

/// Context needed to lazily activate newly imported packs after reviewed writes.
pub(crate) struct LazyPacks<'a> {
    pub(crate) local: &'a [Arc<Pack>],
    pub(crate) needed: &'a mut HashSet<&'static str>,
    pub(crate) selected: Option<&'a HashSet<&'static str>>,
    pub(crate) installed: Option<&'a Distributions>,
    pub(crate) demand: Demand,
}

impl LazyPacks<'_> {
    fn demand_of(&self, path: &Path, src: &str) -> Demand {
        let language = language_of(path);
        let detected = Detected::of(src, language, self.selected);
        Demand::of(src, language, detected.as_ref())
    }
}

/// Ensures stdin is attached to an interactive terminal before doing review work.
pub(crate) fn ensure_terminal() -> Result<()> {
    ensure!(
        io::stdin().is_terminal(),
        "--review needs an interactive terminal"
    );
    Ok(())
}

/// Immutable corpus inputs threaded through an interactive review session.
pub(crate) struct ReviewRequest<'a> {
    pub(crate) root: &'a Path,
    pub(crate) files: &'a [PathBuf],
    pub(crate) sources: &'a [Option<String>],
    pub(crate) cache_keys: &'a [Option<String>],
    pub(crate) settings: &'a Settings,
    pub(crate) allowed: Applicability,
}

/// Interactively reviews pre-read `sources` and returns the post-review scan without re-scanning
/// unmodified files.
pub(crate) fn review_with_lazy_packs(
    request: &ReviewRequest<'_>,
    preloaded: Vec<Option<Linted>>,
    check_cache: &mut CheckCache,
    catalog: &mut Catalog,
    lazy: &mut LazyPacks<'_>,
) -> Result<Scanned> {
    let was_cached: Vec<bool> = preloaded.iter().map(Option::is_some).collect();
    let had_all_hits = !preloaded.is_empty() && was_cached.iter().all(|&hit| hit);
    let mut outcome = {
        let cache = ScanCache::for_env(catalog, lazy.installed).in_project(request.root);
        let batch = ReviewBatch {
            root: request.root,
            files: request.files,
            sources: request.sources,
            cache: &cache,
            settings: request.settings,
            allowed: request.allowed,
        };
        let mut outcome = batch.run_loop(preloaded)?;
        if outcome.modified.is_empty() {
            save_review_cache(
                check_cache,
                request.files,
                request.cache_keys,
                &was_cached,
                &outcome,
                &[],
            );
            return Ok(assemble_scanned(outcome.results, outcome.fixed));
        }
        let needs_reload =
            had_all_hits || needs_pack_reload(request.files, &outcome.modified, lazy);
        if !needs_reload {
            rescan_modified(
                request.root,
                request.files,
                &outcome.modified,
                &cache,
                request.settings,
                &mut outcome.results,
            );
            save_review_cache(
                check_cache,
                request.files,
                request.cache_keys,
                &was_cached,
                &outcome,
                &outcome.modified,
            );
            return Ok(assemble_scanned(outcome.results, outcome.fixed));
        }
        outcome
    };
    for (idx, rewritten) in &outcome.modified {
        for module in crate::pack::source_modules(rewritten, language_of(&request.files[*idx])) {
            if lazy.selected.is_none_or(|s| s.contains(module)) {
                lazy.needed.insert(module);
            }
        }
        let demand = lazy.demand_of(&request.files[*idx], rewritten);
        lazy.demand.extend(demand);
    }
    catalog.load_check_packs(
        lazy.local,
        lazy.needed,
        lazy.selected,
        lazy.installed,
        Some(&lazy.demand),
    )?;
    let cache = ScanCache::for_env(catalog, lazy.installed).in_project(request.root);
    rescan_modified(
        request.root,
        request.files,
        &outcome.modified,
        &cache,
        request.settings,
        &mut outcome.results,
    );
    save_review_cache(
        check_cache,
        request.files,
        request.cache_keys,
        &was_cached,
        &outcome,
        &outcome.modified,
    );
    Ok(assemble_scanned(outcome.results, outcome.fixed))
}

fn save_review_cache(
    check_cache: &mut CheckCache,
    files: &[PathBuf],
    cache_keys: &[Option<String>],
    was_cached: &[bool],
    outcome: &ReviewOutcome,
    modified: &[(usize, String)],
) {
    if !check_cache.is_enabled() {
        return;
    }
    let modified_map: HashMap<usize, &str> = modified
        .iter()
        .map(|(idx, text)| (*idx, text.as_str()))
        .collect();
    let mut updates: Vec<(String, &Linted)> = Vec::new();
    for (idx, result) in outcome.results.iter().enumerate() {
        let Some(linted) = result.as_ref() else {
            continue;
        };
        if let Some(rewritten) = modified_map.get(&idx) {
            updates.push((CheckCache::key_for(&files[idx], rewritten), linted));
        } else if !was_cached.get(idx).copied().unwrap_or(false)
            && let Some(key) = cache_keys.get(idx).and_then(Option::as_ref)
        {
            updates.push((key.clone(), linted));
        }
    }
    check_cache.save_updates(updates);
}

fn needs_pack_reload(
    files: &[PathBuf],
    modified: &[(usize, String)],
    lazy: &LazyPacks<'_>,
) -> bool {
    modified.iter().any(|(idx, rewritten)| {
        crate::pack::source_modules(rewritten, language_of(&files[*idx])).any(|module| {
            !lazy.needed.contains(module) && lazy.selected.is_none_or(|s| s.contains(module))
        }) || !lazy.demand.covers(&lazy.demand_of(&files[*idx], rewritten))
    })
}

fn rescan_modified(
    root: &Path,
    files: &[PathBuf],
    modified: &[(usize, String)],
    cache: &ScanCache<'_>,
    settings: &Settings,
    results: &mut [Option<Linted>],
) {
    let rescanned: Vec<(usize, Linted)> = modified
        .par_iter()
        .map(|(idx, rewritten)| {
            let path = &files[*idx];
            let disk = root.join(path);
            let linted = cache.report_known_python(
                File {
                    path,
                    disk: Some(&disk),
                },
                rewritten,
                settings,
            );
            (*idx, linted)
        })
        .collect();
    for (idx, linted) in rescanned {
        results[idx] = Some(linted);
    }
}

struct ReviewOutcome {
    results: Vec<Option<Linted>>,
    modified: Vec<(usize, String)>,
    fixed: usize,
}

struct ReviewState {
    accept_all: bool,
    quit: bool,
    results: Vec<Option<Linted>>,
    modified: Vec<(usize, String)>,
    pending_apply: Vec<usize>,
    fixed: usize,
}

impl ReviewState {
    fn new(file_count: usize) -> Self {
        Self {
            accept_all: false,
            quit: false,
            results: (0..file_count).map(|_| None).collect(),
            modified: Vec::new(),
            pending_apply: Vec::new(),
            fixed: 0,
        }
    }

    fn process_file(
        &mut self,
        idx: usize,
        path: &Path,
        disk: &Path,
        source: &str,
        linted: Linted,
        allowed: Applicability,
    ) -> Result<()> {
        if self.quit || !linted.has_proposals(allowed) {
            self.results[idx] = Some(linted);
            return Ok(());
        }
        if self.accept_all {
            self.results[idx] = Some(linted);
            self.pending_apply.push(idx);
            return Ok(());
        }
        let mut accepted = Batch::default();
        for (found, fix) in linted.proposals(allowed) {
            if !accepted.fits(fix) {
                continue;
            }
            if !self.accept_all {
                let name = path.to_string_lossy();
                eprintln!("{}", found.issue().line(allowed));
                print_fix_diff(&name, source, fix);
                match answer()? {
                    Answer::No => continue,
                    Answer::Quit => {
                        self.quit = true;
                        break;
                    }
                    Answer::All => self.accept_all = true,
                    Answer::Yes => {}
                }
            }
            accepted.push(fix);
        }
        if accepted.is_empty() {
            self.results[idx] = Some(linted);
            return Ok(());
        }
        let rewritten = write_accepted(path, disk, source, &accepted)?;
        self.fixed += accepted.len();
        self.modified.push((idx, rewritten));
        Ok(())
    }

    fn apply_pending(
        &mut self,
        root: &Path,
        files: &[PathBuf],
        sources: &[Option<String>],
        allowed: Applicability,
    ) -> Result<()> {
        if self.pending_apply.is_empty() {
            return Ok(());
        }
        let applied: Vec<(usize, String, usize)> = self
            .pending_apply
            .par_iter()
            .map(|&idx| {
                let path = &files[idx];
                let disk = root.join(path);
                let source = sources[idx].as_deref().expect("pending file has source");
                let linted = self.results[idx]
                    .as_ref()
                    .expect("pending file was scanned");
                let mut accepted = Batch::default();
                for (_, fix) in linted.proposals(allowed) {
                    if accepted.fits(fix) {
                        accepted.push(fix);
                    }
                }
                let rewritten = write_accepted(path, &disk, source, &accepted)?;
                Ok((idx, rewritten, accepted.len()))
            })
            .collect::<Result<Vec<_>>>()?;
        for (idx, rewritten, count) in applied {
            self.fixed += count;
            self.modified.push((idx, rewritten));
        }
        Ok(())
    }
}

struct ReviewBatch<'a> {
    root: &'a Path,
    files: &'a [PathBuf],
    sources: &'a [Option<String>],
    cache: &'a ScanCache<'a>,
    settings: &'a Settings,
    allowed: Applicability,
}

impl ReviewBatch<'_> {
    fn run_loop(&self, mut preloaded: Vec<Option<Linted>>) -> Result<ReviewOutcome> {
        if preloaded.len() < self.files.len() {
            preloaded.resize_with(self.files.len(), || None);
        }
        let mut state = ReviewState::new(self.files.len());
        let miss_indices: Vec<usize> = (0..self.files.len())
            .filter(|&idx| self.sources[idx].is_some() && preloaded[idx].is_none())
            .collect();
        if miss_indices.len() <= 1 || rayon::current_thread_index().is_some() {
            self.run_inline(&mut preloaded, &mut state)?;
        } else {
            self.run_streaming(&mut preloaded, &miss_indices, &mut state)?;
        }
        state.apply_pending(self.root, self.files, self.sources, self.allowed)?;
        Ok(ReviewOutcome {
            results: state.results,
            modified: state.modified,
            fixed: state.fixed,
        })
    }

    fn run_inline(&self, preloaded: &mut [Option<Linted>], state: &mut ReviewState) -> Result<()> {
        for (idx, path) in self.files.iter().enumerate() {
            let Some(source) = self.sources[idx].as_deref() else {
                continue;
            };
            let disk = self.root.join(path);
            let linted = preloaded[idx].take().unwrap_or_else(|| {
                self.cache.report(
                    File {
                        path,
                        disk: Some(&disk),
                    },
                    source,
                    self.settings,
                )
            });
            state.process_file(idx, path, &disk, source, linted, self.allowed)?;
        }
        Ok(())
    }

    fn run_streaming(
        &self,
        preloaded: &mut [Option<Linted>],
        miss_indices: &[usize],
        state: &mut ReviewState,
    ) -> Result<()> {
        let next_pos = AtomicUsize::new(0);
        let cancelled = AtomicBool::new(false);
        let (tx, rx) = mpsc::channel::<(usize, Linted)>();
        let workers = rayon::current_num_threads().min(miss_indices.len());
        rayon::scope(|scope| {
            for _ in 0..workers {
                let tx = tx.clone();
                let next_pos = &next_pos;
                let cancelled = &cancelled;
                scope.spawn(move |_| {
                    while !cancelled.load(Ordering::Relaxed) {
                        let pos = next_pos.fetch_add(1, Ordering::Relaxed);
                        let Some(&idx) = miss_indices.get(pos) else {
                            break;
                        };
                        let Some(source) = self.sources[idx].as_deref() else {
                            continue;
                        };
                        let path = &self.files[idx];
                        let disk = self.root.join(path);
                        let linted = self.cache.report(
                            File {
                                path,
                                disk: Some(&disk),
                            },
                            source,
                            self.settings,
                        );
                        if tx.send((idx, linted)).is_err() {
                            break;
                        }
                    }
                });
            }
            drop(tx);

            let mut buffered: BTreeMap<usize, Linted> = BTreeMap::new();
            for (idx, path) in self.files.iter().enumerate() {
                let Some(source) = self.sources[idx].as_deref() else {
                    continue;
                };
                let linted = if let Some(cached) = preloaded[idx].take() {
                    cached
                } else {
                    recv_ordered_linted(idx, &rx, &mut buffered)?
                };
                let disk = self.root.join(path);
                if let Err(error) =
                    state.process_file(idx, path, &disk, source, linted, self.allowed)
                {
                    cancelled.store(true, Ordering::Relaxed);
                    drop(rx);
                    return Err(error);
                }
            }
            Ok(())
        })
    }
}

fn recv_ordered_linted(
    idx: usize,
    rx: &mpsc::Receiver<(usize, Linted)>,
    buffered: &mut BTreeMap<usize, Linted>,
) -> Result<Linted> {
    loop {
        if let Some(ready) = buffered.remove(&idx) {
            return Ok(ready);
        }
        let (ready_idx, ready_linted) = rx
            .recv()
            .context("review worker channel closed before finishing file")?;
        if ready_idx == idx {
            return Ok(ready_linted);
        }
        buffered.insert(ready_idx, ready_linted);
    }
}

fn write_accepted(path: &Path, disk: &Path, source: &str, accepted: &Batch<'_>) -> Result<String> {
    if crate::source::is_notebook(path) {
        let raw = fs::read_to_string(disk)?;
        let mut book = xpd_project::notebook::NotebookFile::from_json(&raw)
            .with_context(|| format!("cannot read {}", path.display()))?;
        ensure!(
            book.source_code() == source,
            "{} changed during review; no reviewed edits were written to it",
            path.display()
        );
        let edits: Vec<_> = accepted
            .edits(source)
            .into_iter()
            .map(|edit| (range_of(&edit), text_of(&edit).to_owned()))
            .collect();
        let json = book.apply_edits(&edits).with_context(|| {
            format!(
                "{} accepted fixes cannot be written to notebook cells; no reviewed edits were written to it",
                path.display()
            )
        })?;
        let rewritten = book.source_code().to_owned();
        ensure!(
            accepted.is_checked() || scan::accepts_rewrite(path, source, &rewritten),
            "{} accepted fixes combine into invalid syntax; no reviewed edits were written to it",
            path.display()
        );
        fs::write(disk, &json).with_context(|| format!("cannot write {}", path.display()))?;
        return Ok(rewritten);
    }
    ensure!(
        fs::read_to_string(disk)? == source,
        "{} changed during review; no reviewed edits were written to it",
        path.display()
    );
    let rewritten = accepted.apply(source);
    ensure!(
        accepted.is_checked() || scan::accepts_rewrite(path, source, &rewritten),
        "{} accepted fixes combine into invalid syntax; no reviewed edits were written to it",
        path.display()
    );
    fs::write(disk, &rewritten).with_context(|| format!("cannot write {}", path.display()))?;
    Ok(rewritten)
}

fn assemble_scanned(results: Vec<Option<Linted>>, fixed: usize) -> Scanned {
    let per_file: Vec<ScannedFile> = results
        .into_iter()
        .map(|linted| linted.map(|l| (l, 0, None)))
        .collect();
    let mut scanned = scan::collect_scanned(per_file);
    scanned.fixed = fixed;
    scanned
}

fn print_fix_diff(name: &str, source: &str, fix: &FileFix) {
    const CONTEXT_LINES: usize = 3;
    const WINDOW_LIMIT_BYTES: usize = 16_384;
    let edits = fix.edits(source);
    let (Some(first), Some(last)) = (edits.first(), edits.last()) else {
        return;
    };
    let (first, last) = (range_of(first), range_of(last));
    if last.end.saturating_sub(first.start) <= WINDOW_LIMIT_BYTES
        && source.len() > WINDOW_LIMIT_BYTES
    {
        let start = line_context_start(source, first.start, CONTEXT_LINES);
        let end = line_context_end(source, last.end, CONTEXT_LINES);
        let line_offset = source[..start].bytes().filter(|&b| b == b'\n').count();
        let before_slice = &source[start..end];
        let mut after_slice = String::with_capacity(before_slice.len());
        let mut copied = start;
        for edit in &edits {
            let range = range_of(edit);
            after_slice.push_str(&source[copied..range.start]);
            after_slice.push_str(text_of(edit));
            copied = range.end;
        }
        after_slice.push_str(&source[copied..end]);
        let diff = similar::TextDiff::from_lines(before_slice, &after_slice);
        eprintln!("--- {name}");
        eprintln!("+++ {name}");
        for group in diff.grouped_ops(CONTEXT_LINES) {
            let old_start = group.first().map_or(0, |op| op.old_range().start) + line_offset + 1;
            let old_len: usize = group.iter().map(|op| op.old_range().len()).sum();
            let new_start = group.first().map_or(0, |op| op.new_range().start) + line_offset + 1;
            let new_len: usize = group.iter().map(|op| op.new_range().len()).sum();
            eprintln!("@@ -{old_start},{old_len} +{new_start},{new_len} @@");
            for op in &group {
                for change in diff.iter_changes(op) {
                    let sign = match change.tag() {
                        similar::ChangeTag::Delete => "-",
                        similar::ChangeTag::Insert => "+",
                        similar::ChangeTag::Equal => " ",
                    };
                    eprint!("{sign}{change}");
                    if change.missing_newline() {
                        eprintln!();
                    }
                }
            }
        }
        return;
    }
    let proposed = fix.apply(source);
    eprint!(
        "{}",
        similar::TextDiff::from_lines(source, &proposed)
            .unified_diff()
            .header(name, name)
    );
}

fn line_context_start(source: &str, offset: usize, context: usize) -> usize {
    let mut pos = source[..offset].rfind('\n').map_or(0, |i| i + 1);
    for _ in 0..context {
        if pos == 0 {
            break;
        }
        pos = source[..pos - 1].rfind('\n').map_or(0, |i| i + 1);
    }
    pos
}

fn line_context_end(source: &str, offset: usize, context: usize) -> usize {
    let mut pos = source[offset..]
        .find('\n')
        .map_or(source.len(), |i| offset + i + 1);
    for _ in 0..context {
        if pos >= source.len() {
            break;
        }
        pos = source[pos..]
            .find('\n')
            .map_or(source.len(), |i| pos + i + 1);
    }
    pos
}

enum Answer {
    Yes,
    No,
    All,
    Quit,
}

fn answer() -> Result<Answer> {
    loop {
        eprint!("Apply this fix? [y]es, [n]o, [a]ll, [q]uit: ");
        io::stderr().flush()?;
        let mut answer = String::new();
        ensure!(
            io::stdin().read_line(&mut answer)? > 0,
            "input ended during fix review"
        );
        match answer.trim().to_ascii_lowercase().as_str() {
            "y" | "yes" => return Ok(Answer::Yes),
            "" | "n" | "no" => return Ok(Answer::No),
            "a" | "all" => return Ok(Answer::All),
            "q" | "quit" => return Ok(Answer::Quit),
            _ => eprintln!("Enter y, n, a or q."),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use tempfile::TempDir;
    use xpd_fix::{Consent, Draft, FileSource, edit::replace};

    #[test]
    fn write_accepted_updates_notebook_cells_without_losing_metadata() {
        let dir = TempDir::new().unwrap();
        let disk = dir.path().join("book.ipynb");
        let raw = json!({
            "nbformat": 4,
            "nbformat_minor": 5,
            "metadata": { "project": "demo" },
            "cells": [
                {
                    "id": "intro",
                    "cell_type": "markdown",
                    "metadata": {},
                    "source": ["# Title"]
                },
                {
                    "id": "code1",
                    "cell_type": "code",
                    "metadata": { "tags": ["keep"] },
                    "execution_count": 1,
                    "outputs": [{ "output_type": "stream", "name": "stdout", "text": ["saved"] }],
                    "source": ["count = int(a.size)"]
                },
                {
                    "id": "code2",
                    "cell_type": "code",
                    "metadata": {},
                    "execution_count": null,
                    "outputs": [],
                    "source": ["ok = bool(any(items))"]
                }
            ]
        })
        .to_string();
        fs::write(&disk, &raw).unwrap();

        let book = xpd_project::notebook::NotebookFile::from_json(&raw).unwrap();
        let joined = book.source_code().to_owned();
        let view = book.syntax_view();
        let start = joined.find("int(a.size)").unwrap();
        let fix = FileFix::new(
            &book.file_source(&view),
            Draft::new(
                Applicability::Safe,
                [replace(start..start + "int(a.size)".len(), "a.size")],
            ),
            Consent::None,
        )
        .unwrap();
        let mut batch = Batch::default();
        batch.push(&fix);

        let rewritten = write_accepted(Path::new("book.ipynb"), &disk, &joined, &batch).unwrap();
        assert_eq!(rewritten, "count = a.size\nok = bool(any(items))\n");

        let after: Value = serde_json::from_slice(&fs::read(&disk).unwrap()).unwrap();
        assert_eq!(after["metadata"], json!({ "project": "demo" }));
        assert_eq!(after["cells"][0]["id"], "intro");
        assert_eq!(after["cells"][1]["outputs"][0]["text"], json!(["saved"]));
        assert_eq!(after["cells"][1]["source"], json!(["count = a.size"]));
        assert_eq!(
            after["cells"][2]["source"],
            json!(["ok = bool(any(items))"])
        );

        let stale = write_accepted(Path::new("book.ipynb"), &disk, &joined, &batch);
        assert!(stale.is_err());

        let cross = FileFix::new(
            &FileSource::text(&rewritten),
            Draft::new(Applicability::Safe, [replace(13..17, "x")]),
            Consent::None,
        )
        .unwrap();
        let mut bad_batch = Batch::default();
        bad_batch.push(&cross);
        assert!(write_accepted(Path::new("book.ipynb"), &disk, &rewritten, &bad_batch).is_err());
    }
}
