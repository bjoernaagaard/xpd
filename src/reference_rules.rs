//! Docstring citation analysis and automatic `References` section rewrites for Python code.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::ops::Range;
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;

use anyhow::{Context, Result, ensure};
use regex::Regex;
use toml_edit::TableLike;

use crate::source::{File, python_files};
use crate::syntax::{Node, parse};
use crate::text_edit::Replacement;

static HEADING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?m)^[ \t]*References[ \t]*\r?\n[ \t]*-{3,}").expect("References heading")
});
static NEXT_SECTION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?m)^[ \t]*[A-Za-z][A-Za-z ]*[ \t]*\r?\n[ \t]*-{3,}")
        .expect("next numpydoc heading")
});
static CITATION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"et al\.|\b[A-Z][\w'’-]+(?:,? (?:&|and) [A-Z][\w'’-]+)*,? \(?(?:19|20)\d{2}[a-z]?\b",
    )
    .expect("citation")
});
static AUTHOR_PREFIX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:\b[A-Z][\w'’-]+(?:,? (?:&|and) [A-Z][\w'’-]+)*,?\s+)$").expect("author prefix")
});
static YEAR_SUFFIX: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:,?\s*\((?:19|20)\d{2}[a-z]?\)|,?\s*(?:19|20)\d{2}[a-z]?|\))")
        .expect("year suffix")
});
static REF_NUMBER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\.\.\s*\[(\d+)\]").expect("reference number"));
static TITLE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"["“]([A-Z][A-Za-z0-9-]*[A-Z][A-Za-z0-9-]*): "#).expect("title acronym")
});
static SURNAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([a-z]{4,})\d{4}").expect("first author surname"));
const SHORTEST_SURNAME: usize = 4;
static FIRST_AUTHOR_CITATION: LazyLock<Regex> = LazyLock::new(|| {
    let surname = r"[[\p{Lu}]&&[A-Z\u{00C0}-\u{024F}]][a-zA-Z\u{00C0}-\u{024F}\u{2019}'-]{1,}";
    let initials = r"(?:,\s*[A-Z]\.(?:\s*-?[A-Z]\.)*)";
    Regex::new(&format!(
        r"(?:(?:^|[;\n])\s*(?:[-*]\s+|(?:\.\.\s+\[\d+\]\s+))?|(?:``[^`]+``:\s+))({surname})(?:{initials})?(?:(?:,\s*{surname}(?:{initials})?)*\s*(?:,\s*(?:&|and)|,|&|and)\s*{surname}(?:{initials})?|\s+et\s+al\.)?,?\s*\((?:19|20)\d{{2}}[a-z]?"
    ))
    .expect("first-author citation")
});

fn fold_ascii_letters(text: &str) -> String {
    use unicode_normalization::UnicodeNormalization as _;
    text.replace(['ß', 'ẞ'], "ss")
        .nfkd()
        .filter(char::is_ascii_alphabetic)
        .map(|ch| ch.to_ascii_lowercase())
        .collect()
}

/// Extracts NFKD ASCII-folded first-author surnames of at least four letters from NumPy-style
/// `References` text, stopping at any following numpydoc section heading.
pub(crate) fn extract_first_author_surnames(text: &str) -> BTreeSet<String> {
    let section = NEXT_SECTION
        .find(text)
        .map_or(text, |heading| &text[..heading.start()]);
    FIRST_AUTHOR_CITATION
        .captures_iter(section)
        .map(|caps| fold_ascii_letters(&caps[1]))
        .filter(|surname| surname.len() >= SHORTEST_SURNAME)
        .collect()
}

#[derive(Debug, Default, PartialEq, Eq, Clone)]
pub(crate) struct ReferenceRules {
    citation_paths: Vec<PathBuf>,
    name_paths: Vec<PathBuf>,
    banned_words: BTreeSet<String>,
    allowed_names: BTreeSet<String>,
}

fn project_path(root: &Path, path: &str) -> Result<PathBuf> {
    let path = Path::new(path);
    ensure!(
        !path.as_os_str().is_empty()
            && path
                .components()
                .all(|c| matches!(c, Component::Normal(_) | Component::CurDir)),
        "reference rule path must be relative to the project: {}",
        path.display()
    );
    Ok(root.join(path))
}

impl ReferenceRules {
    pub(crate) fn load(table: &dyn TableLike, file: &Path) -> Result<Self> {
        let Some(item) = table.get("references") else {
            return Ok(Self::default());
        };
        let table = item
            .as_table_like()
            .context("[tool.xpd.references] must be a table")?;
        let root = file.parent().context("missing settings directory")?;
        for (key, _) in table.iter() {
            ensure!(
                matches!(
                    key,
                    "citation-paths"
                        | "name-paths"
                        | "banned-words"
                        | "allowed-names"
                        | "surname-directory"
                        | "title-acronym-paths"
                        | "surname-reference-paths"
                ),
                "unknown [tool.xpd.references] setting in {}: {key}",
                file.display()
            );
        }
        let strings = |key: &str| -> Result<Vec<&str>> {
            let Some(item) = table.get(key) else {
                return Ok(Vec::new());
            };
            item.as_array()
                .with_context(|| format!("{key} must be an array"))?
                .iter()
                .map(|v| {
                    v.as_str()
                        .filter(|s| !s.is_empty())
                        .with_context(|| format!("{key} must contain nonempty strings"))
                })
                .collect()
        };
        let paths = |key| {
            strings(key)?
                .into_iter()
                .map(|s| project_path(root, s))
                .collect::<Result<Vec<_>>>()
        };
        let mut banned_words: BTreeSet<_> = strings("banned-words")?
            .into_iter()
            .map(str::to_lowercase)
            .collect();
        if let Some(item) = table.get("surname-directory") {
            let dir = project_path(
                root,
                item.as_str().context("surname-directory must be a path")?,
            )?;
            for entry in fs::read_dir(&dir)
                .with_context(|| format!("cannot read surname directory {}", dir.display()))?
            {
                let entry = entry?;
                if entry.file_type()?.is_dir()
                    && let Some(m) = SURNAME.captures(&entry.file_name().to_string_lossy())
                {
                    banned_words.insert(m[1].to_owned());
                }
            }
        }
        let mut scan_modes: BTreeMap<PathBuf, (bool, bool)> = BTreeMap::new();
        for path in python_files(&paths("title-acronym-paths")?)? {
            scan_modes.entry(path).or_default().0 = true;
        }
        for path in python_files(&paths("surname-reference-paths")?)? {
            scan_modes.entry(path).or_default().1 = true;
        }
        for (path, (want_titles, want_surnames)) in scan_modes {
            let source = fs::read_to_string(&path)
                .with_context(|| format!("cannot read references from {}", path.display()))?;
            for doc in parse(&source)
                .root()
                .dfs()
                .filter(crate::python_ast::is_docstring)
                .filter_map(|n| PythonString::read(&n))
            {
                let text = doc.value;
                if let Some(heading) = HEADING.find(&text) {
                    let refs = &text[heading.end()..];
                    if want_titles {
                        banned_words.extend(TITLE.captures_iter(refs).map(|m| m[1].to_lowercase()));
                    }
                    if want_surnames {
                        banned_words.extend(extract_first_author_surnames(refs));
                    }
                }
            }
        }
        let allowed_names: BTreeSet<_> = strings("allowed-names")?
            .into_iter()
            .map(str::to_lowercase)
            .collect();
        banned_words.retain(|w| !allowed_names.contains(w));
        let name_paths = if table.contains_key("name-paths") {
            paths("name-paths")?
        } else {
            vec![root.to_owned()]
        };
        Ok(Self {
            citation_paths: paths("citation-paths")?,
            name_paths,
            banned_words,
            allowed_names,
        })
    }

    pub(crate) fn enabled(&self, name: &str, file: File<'_>) -> bool {
        let paths = match name {
            "citation-outside-references" => &self.citation_paths,
            "source-derived-name" if self.banned_words.is_empty() => return false,
            "source-derived-name" => &self.name_paths,
            _ => return true,
        };
        !paths.is_empty()
            && std::path::absolute(file.disk.unwrap_or(file.path))
                .is_ok_and(|path| paths.iter().any(|base| path.starts_with(base)))
    }

    pub(crate) fn banned_name(&self, node: &Node<'_>) -> Option<String> {
        let name = match node.kind().as_ref() {
            "identifier" if is_declaration(node) => node.text().into_owned(),
            "string" | "concatenated_string"
                if node.ancestors().any(|p| match p.kind().as_ref() {
                    "subscript" => p.field("value").is_some_and(|v| v.text() == "Literal"),
                    "generic_type" => p
                        .named_children()
                        .next()
                        .is_some_and(|v| v.text() == "Literal"),
                    _ => false,
                }) =>
            {
                PythonString::read(node)?.value
            }
            _ => return None,
        };
        let lower = name.to_lowercase();
        if self.allowed_names.contains(&lower) {
            return None;
        }
        let joined = lower.replace('_', "");
        let words: Vec<String> = name
            .as_bytes()
            .split(|b| !b.is_ascii_alphanumeric())
            .flat_map(|run| {
                let mut start = 0;
                (1..=run.len()).filter_map(move |i| {
                    let boundary = i == run.len()
                        || run[i].is_ascii_digit() != run[i - 1].is_ascii_digit()
                        || run[i].is_ascii_uppercase()
                            && (run[i - 1].is_ascii_lowercase()
                                || run.get(i + 1).is_some_and(u8::is_ascii_lowercase));
                    boundary.then(|| {
                        let word = &run[start..i];
                        start = i;
                        String::from_utf8_lossy(word).to_lowercase()
                    })
                })
            })
            .collect();
        let word = words
            .iter()
            .find(|w| self.banned_words.contains(w.as_str()))
            .cloned()
            .or_else(|| self.banned_words.get(&joined).cloned())
            .or_else(|| matching_word_run(&words, &self.banned_words))?;
        Some(format!(
            "Rename `{name}` to describe its purpose without the source word `{word}` and update its uses."
        ))
    }
}

fn matching_word_run(words: &[String], banned: &BTreeSet<String>) -> Option<String> {
    for start in 0..words.len() {
        let mut run = String::new();
        for part in &words[start..] {
            run.push_str(part);
            if run.chars().count() >= 6 && banned.contains(&run) {
                return Some(run);
            }
        }
    }
    None
}

fn is_declaration(node: &Node<'_>) -> bool {
    let mut target = node.clone();
    while let Some(parent) = target.parent() {
        let field = |key| {
            parent
                .field(key)
                .is_some_and(|n| n.range() == target.range())
        };
        match parent.kind().as_ref() {
            "function_definition"
            | "class_definition"
            | "default_parameter"
            | "typed_default_parameter"
            | "named_expression" => return field("name"),
            "assignment" | "augmented_assignment" | "for_statement" | "for_in_clause" => {
                return field("left");
            }
            "as_pattern" => {
                return field("alias")
                    && parent.parent().is_none_or(|p| p.kind() != "except_clause");
            }
            "parameters" | "lambda_parameters" => return true,
            "typed_parameter"
            | "list_splat_pattern"
            | "dictionary_splat_pattern"
            | "pattern_list"
            | "tuple_pattern"
            | "list_pattern"
            | "as_pattern_target"
            | "tuple"
            | "list"
            | "parenthesized_expression" => target = parent,
            _ => return false,
        }
    }
    false
}

pub(crate) fn citation_ranges(node: &Node<'_>) -> Vec<Range<usize>> {
    if node.kind() == "comment" {
        let start = node.range().start;
        return CITATION
            .find_iter(&node.text())
            .map(|m| start + m.start()..start + m.end())
            .collect();
    }
    if !crate::python_ast::is_docstring_string(node) {
        return Vec::new();
    }
    let Some(doc) = PythonString::read(node) else {
        return Vec::new();
    };
    let end = HEADING
        .find(&doc.value)
        .map_or(doc.value.len(), |m| m.start());
    CITATION
        .find_iter(&doc.value[..end])
        .map(|m| doc.bytes[m.start()].start..doc.bytes[m.end() - 1].end)
        .collect()
}

/// Moves inline citations in a triple-quoted docstring into a NumPy-style `References` section.
pub(crate) fn docstring_citation_fix(node: &Node<'_>, source: &str) -> Option<Vec<Replacement>> {
    if node.kind() != "string" || !crate::python_ast::is_docstring_string(node) {
        return None;
    }
    let raw = &source[node.range()];
    let quote_pos = raw.find(['"', '\''])?;
    let prefix = &raw[..quote_pos];
    if prefix
        .bytes()
        .any(|b| matches!(b.to_ascii_lowercase(), b'b' | b'f' | b't'))
    {
        return None;
    }
    let rest = &raw[quote_pos..];
    let quote = if rest.starts_with("\"\"\"") && rest.ends_with("\"\"\"") && rest.len() >= 6 {
        "\"\"\""
    } else if rest.starts_with("'''") && rest.ends_with("'''") && rest.len() >= 6 {
        "'''"
    } else {
        return None;
    };
    let raw_body = &rest[3..rest.len() - 3];
    let heading_pos = HEADING.find(raw_body).map(|m| m.start());
    let search_part = &raw_body[..heading_pos.unwrap_or(raw_body.len())];
    let mut spans: Vec<(usize, usize)> = Vec::new();
    for m in CITATION.find_iter(search_part) {
        let mut s = m.start();
        let mut e = m.end();
        if m.as_str() == "et al."
            && let Some(prev) = AUTHOR_PREFIX.find(&search_part[..s])
        {
            s = prev.start();
        }
        if let Some(next) = YEAR_SUFFIX.find(&search_part[e..]) {
            e += next.end();
        }
        if let Some(last) = spans.last_mut()
            && s <= last.1
        {
            last.1 = last.1.max(e);
        } else {
            spans.push((s, e));
        }
    }
    if spans.is_empty() {
        return None;
    }
    let next_start = heading_pos.map_or(0, |h| {
        REF_NUMBER
            .captures_iter(&raw_body[h..])
            .filter_map(|c| c[1].parse::<usize>().ok())
            .max()
            .unwrap_or(0)
    }) + 1;
    let mut rewritten = String::with_capacity(search_part.len());
    let mut entries = Vec::with_capacity(spans.len());
    let mut cursor = 0usize;
    for (offset, (s, e)) in spans.into_iter().enumerate() {
        let idx = next_start + offset;
        rewritten.push_str(&search_part[cursor..s]);
        let _ = write!(rewritten, "[{idx}]_");
        entries.push((idx, search_part[s..e].trim().to_owned()));
        cursor = e;
    }
    rewritten.push_str(&search_part[cursor..]);
    if CITATION.is_match(&rewritten) {
        return None;
    }
    let line_start = source[..node.range().start]
        .rfind('\n')
        .map_or(0, |pos| pos + 1);
    let prefix_ws = &source[line_start..node.range().start];
    let indent = if prefix_ws.bytes().all(|b| b == b' ' || b == b'\t') {
        prefix_ws
    } else {
        ""
    };
    let mut new_body = String::new();
    if let Some(h) = heading_pos {
        new_body.push_str(&rewritten);
        new_body.push_str(raw_body[h..].trim_end());
    } else {
        new_body.push_str(rewritten.trim_end());
        let _ = write!(new_body, "\n\n{indent}References\n{indent}----------");
    }
    for (idx, cite) in entries {
        let _ = write!(new_body, "\n{indent}.. [{idx}] {cite}");
    }
    let _ = write!(new_body, "\n{indent}");
    Some(vec![Replacement {
        range: node.range(),
        text: format!("{prefix}{quote}{new_body}{quote}"),
    }])
}

#[derive(Default)]
struct PythonString {
    value: String,
    bytes: Vec<Range<usize>>,
}

impl PythonString {
    fn read(node: &Node<'_>) -> Option<Self> {
        if node
            .parent()
            .is_some_and(|p| p.kind() == "concatenated_string")
        {
            return None;
        }
        let mut result = Self::default();
        for string in node.dfs().filter(|n| n.kind() == "string") {
            let prefix = string.child(0)?.text().to_ascii_lowercase();
            if prefix.contains(['b', 'f', 't']) {
                return None;
            }
            for content in string
                .named_children()
                .filter(|n| n.kind() == "string_content")
            {
                let text = content.text();
                let offset = content.range().start;
                let mut start = 0;
                for escape in content
                    .named_children()
                    .filter(|n| !prefix.contains('r') && n.kind() == "escape_sequence")
                {
                    let range = escape.range();
                    result.push_source(&text[start..range.start - offset], offset + start);
                    let raw = escape.text();
                    if let Some(decoded) = decoded_escape(&raw) {
                        result.value.push(decoded);
                        result
                            .bytes
                            .extend(std::iter::repeat_n(range.clone(), decoded.len_utf8()));
                    } else if !raw.ends_with('\n') {
                        result.push_source(&raw, range.start);
                    }
                    start = range.end - offset;
                }
                result.push_source(&text[start..], offset + start);
            }
        }
        Some(result)
    }

    fn push_source(&mut self, text: &str, offset: usize) {
        self.value.push_str(text);
        self.bytes
            .extend((offset..offset + text.len()).map(|i| i..i + 1));
    }
}

fn decoded_escape(raw: &str) -> Option<char> {
    match raw.strip_prefix('\\')? {
        "n" => Some('\n'),
        "r" => Some('\r'),
        "t" => Some('\t'),
        "a" => Some('\x07'),
        "b" => Some('\x08'),
        "f" => Some('\x0c'),
        "v" => Some('\x0b'),
        "'" => Some('\''),
        "\"" => Some('"'),
        "\\" => Some('\\'),
        s if s.starts_with(['x', 'u', 'U']) => {
            char::from_u32(u32::from_str_radix(&s[1..], 16).ok()?)
        }
        s => char::from_u32(u32::from_str_radix(s, 8).ok()?),
    }
}

#[cfg(test)]
#[path = "../tests/unit/reference_rules.rs"]
mod tests;
