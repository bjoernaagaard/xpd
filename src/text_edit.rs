//! Low-level source byte replacements, fix batches, and checked splicing primitives.

#![expect(dead_code, reason = "pending owner-confirmed deletion")]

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

impl From<Replacement> for xpd_fix::Edit {
    fn from(replacement: Replacement) -> Self {
        xpd_fix::edit::replace(replacement.range, replacement.text)
    }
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
            out.extend(import_replacements(src, self.import_offset, &lines));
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
        .flat_map(|(offset, lines)| {
            let ordered: Vec<&str> = lines.into_iter().collect();
            import_replacements(src, offset, &ordered)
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

const STDLIB_MODULES: &[&str] = &[
    "abc",
    "argparse",
    "array",
    "ast",
    "asyncio",
    "atexit",
    "base64",
    "bisect",
    "collections",
    "collections.abc",
    "concurrent",
    "contextlib",
    "copy",
    "csv",
    "dataclasses",
    "datetime",
    "decimal",
    "difflib",
    "enum",
    "fractions",
    "functools",
    "glob",
    "gzip",
    "hashlib",
    "heapq",
    "http",
    "importlib",
    "inspect",
    "io",
    "itertools",
    "json",
    "logging",
    "math",
    "multiprocessing",
    "numbers",
    "operator",
    "os",
    "pathlib",
    "pickle",
    "platform",
    "pprint",
    "queue",
    "random",
    "re",
    "secrets",
    "shutil",
    "signal",
    "socket",
    "sqlite3",
    "ssl",
    "stat",
    "statistics",
    "string",
    "struct",
    "subprocess",
    "sys",
    "tempfile",
    "textwrap",
    "threading",
    "time",
    "tomllib",
    "traceback",
    "types",
    "typing",
    "unicodedata",
    "unittest",
    "urllib",
    "uuid",
    "warnings",
    "weakref",
    "xml",
    "zipfile",
    "zlib",
    "zoneinfo",
];

fn ruff_member_sort_key(name: &str) -> (u8, String, &str) {
    let rank = if name.chars().all(|c| !c.is_lowercase()) {
        0
    } else if name.chars().next().is_some_and(char::is_uppercase) {
        1
    } else {
        2
    };
    (rank, name.to_lowercase(), name)
}

fn find_mergeable_from_import(header: &str, module: &str) -> Option<(usize, usize, Vec<String>)> {
    let prefix = format!("from {module} import ");
    let mut pos = 0;
    for raw_line in header.split_inclusive('\n') {
        let trimmed = raw_line.trim_end_matches(['\r', '\n']);
        if let Some(rest) = trimmed.strip_prefix(&prefix)
            && !rest.contains('(')
            && !rest.contains('#')
            && !rest.contains('*')
            && !rest.contains(" as ")
        {
            let items: Vec<String> = rest
                .split(',')
                .map(str::trim)
                .filter(|item| !item.is_empty())
                .map(str::to_owned)
                .collect();
            if !items.is_empty() {
                return Some((pos, pos + trimmed.len(), items));
            }
        }
        pos += raw_line.len();
    }
    None
}

fn stdlib_insert_offset(header: &str, new_line: &str) -> Option<usize> {
    let mut pos = 0;
    let mut stdlib_lines: Vec<(usize, usize, &str)> = Vec::new();
    let mut saw_stdlib = false;
    for raw_line in header.split_inclusive('\n') {
        let trimmed = raw_line.trim_end_matches(['\r', '\n']);
        let is_from = trimmed
            .strip_prefix("from ")
            .and_then(|r| r.split_whitespace().next());
        let is_plain = trimmed
            .strip_prefix("import ")
            .and_then(|r| r.split([' ', ',']).next());
        let module = is_from.or(is_plain);
        if let Some(mod_name) = module {
            let root_mod = mod_name.split('.').next().unwrap_or(mod_name);
            if mod_name == "__future__" {
                pos += raw_line.len();
                continue;
            }
            if STDLIB_MODULES.contains(&mod_name) || STDLIB_MODULES.contains(&root_mod) {
                saw_stdlib = true;
                stdlib_lines.push((pos, pos + raw_line.len(), trimmed));
            } else if saw_stdlib {
                break;
            }
        } else if saw_stdlib && trimmed.is_empty() {
            break;
        }
        pos += raw_line.len();
    }
    if stdlib_lines.is_empty() {
        return None;
    }
    let new_is_from = new_line.starts_with("from ");
    for &(line_start, _, existing) in &stdlib_lines {
        let existing_is_from = existing.starts_with("from ");
        if (!new_is_from && existing_is_from)
            || (new_is_from == existing_is_from
                && new_line.to_lowercase() < existing.to_lowercase())
        {
            return Some(line_start);
        }
    }
    stdlib_lines.last().map(|&(_, end, _)| end)
}

/// Builds replacements placing `lines` into `src`'s import block (merging existing `from` imports
/// and placing stdlib imports in sorted order when possible).
pub(crate) fn import_replacements(src: &str, offset: usize, lines: &[&str]) -> Vec<Replacement> {
    let header = &src[..offset];
    let mut merged: BTreeMap<(usize, usize), (String, Vec<String>)> = BTreeMap::new();
    let mut by_insert: BTreeMap<usize, Vec<&str>> = BTreeMap::new();
    for &line in lines {
        if let Some(rest) = line.strip_prefix("from ")
            && let Some((module, name)) = rest.split_once(" import ")
            && !name.contains(',')
        {
            if let Some((start, end, existing)) = find_mergeable_from_import(header, module) {
                let entry = merged
                    .entry((start, end))
                    .or_insert_with(|| (module.to_owned(), existing));
                if !entry.1.iter().any(|item| item == name) {
                    entry.1.push(name.to_owned());
                }
                continue;
            }
            let root_mod = module.split('.').next().unwrap_or(module);
            if (STDLIB_MODULES.contains(&module) || STDLIB_MODULES.contains(&root_mod))
                && let Some(pos) = stdlib_insert_offset(header, line)
            {
                by_insert.entry(pos).or_default().push(line);
                continue;
            }
        }
        by_insert.entry(offset).or_default().push(line);
    }
    let mut out = Vec::new();
    for ((start, end), (module, mut items)) in merged {
        items.sort_by(|a, b| ruff_member_sort_key(a).cmp(&ruff_member_sort_key(b)));
        out.push(Replacement {
            range: start..end,
            text: format!("from {module} import {}", items.join(", ")),
        });
    }
    for (pos, group) in by_insert {
        out.push(import_replacement(src, pos, &group));
    }
    out.sort_by_key(|edit| (edit.range.start, edit.range.end));
    out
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
