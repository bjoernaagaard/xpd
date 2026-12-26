//! The imports that a fix needs, and where they go in a file.

use std::collections::BTreeMap;

use ruff_diagnostics::Edit;
use ruff_python_stdlib::sys::is_known_standard_library;
use ruff_text_size::Ranged;
use serde::{Deserialize, Serialize};

use crate::edit::{insert, replace};

/// The imports that a fix needs. A batch writes an import that several fixes need once.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Imports {
    /// Where the import block of the file ends.
    pub offset: usize,
    /// The statement for each name that the fix uses.
    pub statements: BTreeMap<String, String>,
}

impl Imports {
    pub fn is_empty(&self) -> bool {
        self.statements.is_empty()
    }

    /// Whether no name stands for one thing here and for another in `other`.
    pub(crate) fn agrees_with(&self, other: &Self) -> bool {
        self.statements.iter().all(|(name, statement)| {
            let theirs = other.statements.get(name);
            theirs.is_none_or(|theirs| theirs == statement)
        })
    }
}

const NEWEST_PYTHON_MINOR: u8 = 14;

fn is_stdlib(module: &str) -> bool {
    let package = module.split('.').next().unwrap_or(module);
    is_known_standard_library(NEWEST_PYTHON_MINOR, package)
}

fn member_order(name: &str) -> (u8, String, &str) {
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
            if mod_name == "__future__" {
                pos += raw_line.len();
                continue;
            }
            if is_stdlib(mod_name) {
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

/// Writes the import statements `lines` into the import block of `src`, which ends at `offset`. A
/// name joins an import from the same module, and a standard library import takes its place in the
/// order.
pub(crate) fn place(src: &str, offset: usize, lines: &[&str]) -> Vec<Edit> {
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
            if is_stdlib(module)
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
        items.sort_by(|a, b| member_order(a).cmp(&member_order(b)));
        out.push(replace(
            start..end,
            format!("from {module} import {}", items.join(", ")),
        ));
    }
    for (pos, group) in by_insert {
        out.push(insert_lines(src, pos, &group));
    }
    out.sort_by_key(|edit| (edit.start(), edit.end()));
    out
}

/// Writes `lines` at `offset` with the line ending of `src`.
fn insert_lines(src: &str, offset: usize, lines: &[&str]) -> Edit {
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
    insert(offset, text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::splice;

    fn placed(source: &str, lines: &[&str]) -> String {
        splice(source, &place(source, source.len(), lines))
    }

    #[test]
    fn a_name_joins_the_import_from_its_module() {
        assert_eq!(
            placed("from a import b, D\n", &["from a import C"]),
            "from a import C, D, b\n"
        );
        assert_eq!(
            placed("from a import b as c\n", &["from a import d"]),
            "from a import b as c\nfrom a import d\n"
        );
    }

    #[test]
    fn a_standard_library_import_takes_its_place() {
        assert_eq!(
            placed(
                "import os\nfrom json import loads\n\nimport numpy as np\n",
                &["from functools import partial"]
            ),
            "import os\nfrom functools import partial\nfrom json import loads\n\nimport numpy as np\n"
        );
    }

    #[test]
    fn an_import_keeps_the_line_ending() {
        assert_eq!(
            placed("import a\r\n", &["import b"]),
            "import a\r\nimport b\r\n"
        );
        assert_eq!(placed("x = 1", &["import b"]), "x = 1\nimport b\n");
    }
}
