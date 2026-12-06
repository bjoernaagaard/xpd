//! Low-level source byte replacements, fix batches, and checked splicing primitives.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

use serde::{Deserialize, Serialize};

use crate::fix_safety::Applicability;

/// New text for a range of bytes of the source.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Replacement {
    pub(crate) range: Range<usize>,
    pub(crate) text: String,
}

/// One validated or proposed fix with optional deduplicated module-level imports.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Fix {
    pub(crate) level: Applicability,
    pub(crate) replacements: Vec<Replacement>,
    pub(crate) import_offset: usize,
    pub(crate) imports: BTreeMap<String, String>,
    pub(crate) validated_layer: Option<(usize, usize)>,
}

impl Fix {
    /// Builds a direct replacement fix with no added imports.
    pub(crate) fn simple(level: Applicability, replacements: Vec<Replacement>) -> Self {
        Self {
            level,
            replacements,
            import_offset: 0,
            imports: BTreeMap::new(),
            validated_layer: None,
        }
    }

    /// Every nonoverlapping edit that applies this fix to `src`, in source order.
    pub(crate) fn edits(&self, src: &str) -> Vec<Replacement> {
        let mut out = Vec::with_capacity(2);
        if !self.imports.is_empty() {
            let lines: Vec<&str> = self.imports.values().map(String::as_str).collect();
            out.push(import_replacement(src, self.import_offset, &lines));
        }
        out.extend_from_slice(&self.replacements);
        out.sort_by_key(|edit| (edit.range.start, edit.range.end));
        out
    }

    /// `src` with this fix and any imports it needs applied.
    pub(crate) fn apply(&self, src: &str) -> String {
        let edits = self.edits(src);
        let refs: Vec<&Replacement> = edits.iter().collect();
        splice(src, &refs)
    }
}

/// Nonoverlapping batch of fixes ready to apply together to one source file.
#[derive(Debug, Default)]
pub(crate) struct EditBatch<'s>(pub(crate) Vec<&'s Fix>);

impl<'s> EditBatch<'s> {
    /// Whether `fix` can be applied alongside every fix already in this batch.
    pub(crate) fn fits(&self, fix: &Fix) -> bool {
        fits_after(self.0.iter().copied(), fix)
    }

    /// Appends `fix` to this batch.
    pub(crate) fn push(&mut self, fix: &'s Fix) {
        self.0.push(fix);
    }

    /// Whether this batch holds no fixes.
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Number of fixes in this batch.
    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether every fix in this batch was already validated together in the same layer.
    pub(crate) fn is_prevalidated(&self) -> bool {
        if self.0.len() <= 1 {
            return true;
        }
        let Some((layer_id, layer_len)) = self.0[0].validated_layer else {
            return false;
        };
        layer_len == self.0.len()
            && self
                .0
                .iter()
                .all(|fix| fix.validated_layer == Some((layer_id, layer_len)))
    }

    /// Applies every fix in this batch to `source`.
    pub(crate) fn apply(&self, source: &str) -> String {
        apply_fixes(source, &self.0)
    }
}

/// Whether two fixes touch disjoint source spans and have compatible imports.
pub(crate) fn nonoverlapping(prev: &Fix, next: &Fix) -> bool {
    let hits_import = |edit: &Replacement, fix: &Fix| {
        !fix.imports.is_empty()
            && edit.range.start < fix.import_offset
            && fix.import_offset < edit.range.end
    };
    prev.replacements.iter().all(|a| {
        !hits_import(a, next)
            && next.replacements.iter().all(|b| {
                !(a.range.start < b.range.end && b.range.start < a.range.end
                    || a.range.is_empty() && a.range == b.range)
            })
    }) && next.replacements.iter().all(|b| !hits_import(b, prev))
        && prev
            .imports
            .iter()
            .all(|(name, line)| next.imports.get(name).is_none_or(|other| other == line))
}

/// Whether `next` does not overlap any fix yielded by `previous`.
pub(crate) fn fits_after<'a>(mut previous: impl Iterator<Item = &'a Fix>, next: &Fix) -> bool {
    previous.all(|fix| nonoverlapping(fix, next))
}

/// `src` with `fixes` and their deduplicated module-level imports applied.
pub(crate) fn apply_fixes(src: &str, fixes: &[&Fix]) -> String {
    let mut by_offset: BTreeMap<usize, BTreeSet<&str>> = BTreeMap::new();
    for fix in fixes {
        if !fix.imports.is_empty() {
            let entry = by_offset.entry(fix.import_offset).or_default();
            entry.extend(fix.imports.values().map(String::as_str));
        }
    }
    let import_edits: Vec<Replacement> = by_offset
        .into_iter()
        .map(|(offset, lines)| {
            let ordered: Vec<&str> = lines.into_iter().collect();
            import_replacement(src, offset, &ordered)
        })
        .collect();
    let mut all: Vec<&Replacement> = Vec::with_capacity(fixes.len() + import_edits.len());
    for edit in &import_edits {
        all.push(edit);
    }
    for fix in fixes {
        all.extend(&fix.replacements);
    }
    all.sort_by_key(|edit| (edit.range.start, edit.range.end));
    splice(src, &all)
}

/// Builds one insertion replacement placing `lines` at `offset` using `src`'s line ending.
pub(crate) fn import_replacement(src: &str, offset: usize, lines: &[&str]) -> Replacement {
    let mut text = String::new();
    let newline = if src
        .split_once('\n')
        .is_some_and(|(first, _)| first.ends_with('\r'))
    {
        "\r\n"
    } else {
        "\n"
    };
    if !src[..offset].trim_start_matches('\u{feff}').is_empty() && !src[..offset].ends_with('\n') {
        text.push_str(newline);
    }
    for line in lines {
        text.push_str(line);
        text.push_str(newline);
    }
    Replacement {
        range: offset..offset,
        text,
    }
}

/// `src` with nonoverlapping, position-sorted `fixes` spliced in.
pub(crate) fn splice(src: &str, fixes: &[&Replacement]) -> String {
    let mut out = String::with_capacity(src.len());
    let mut copied = 0;
    for fix in fixes {
        if fix.range.start < copied || fix.range.end > src.len() || fix.range.start > fix.range.end
        {
            continue;
        }
        out.push_str(&src[copied..fix.range.start]);
        out.push_str(&fix.text);
        copied = fix.range.end;
    }
    out.push_str(&src[copied..]);
    out
}
