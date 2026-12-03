use std::collections::BTreeSet;
use std::fs;
use std::ops::Range;
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;

use anyhow::{Context, Result, ensure};
use regex::Regex;
use toml_edit::TableLike;

use crate::source::{File, python_files};
use crate::syntax::{Node, parse};

static HEADING: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?m)^[ \t]*References[ \t]*\r?\n[ \t]*-{3,}").expect("References heading")
});
static CITATION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"et al\.|\b[A-Z][\w'’-]+(?:,? (?:&|and) [A-Z][\w'’-]+)*,? \(?(?:19|20)\d{2}[a-z]?\b",
    )
    .expect("citation")
});
static TITLE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"["“]([A-Z][A-Za-z0-9-]*[A-Z][A-Za-z0-9-]*): "#).expect("title acronym")
});
static SURNAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([a-z]{4,})\d{4}").expect("first author surname"));

#[derive(Debug, Default, PartialEq, Eq, Clone)]
pub(crate) struct ReferenceRules {
    citation_paths: Vec<PathBuf>,
    name_paths: Vec<PathBuf>,
    banned_words: BTreeSet<String>,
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
                        | "surname-directory"
                        | "title-acronym-paths"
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
        for path in python_files(&paths("title-acronym-paths")?)? {
            let source = fs::read_to_string(&path)
                .with_context(|| format!("cannot read title acronyms from {}", path.display()))?;
            for doc in parse(&source)
                .root()
                .dfs()
                .filter(is_docstring)
                .filter_map(|n| PythonString::read(&n))
            {
                let text = doc.value;
                if let Some(heading) = HEADING.find(&text) {
                    banned_words.extend(
                        TITLE
                            .captures_iter(&text[heading.end()..])
                            .map(|m| m[1].to_lowercase()),
                    );
                }
            }
        }
        let name_paths = if table.contains_key("name-paths") {
            paths("name-paths")?
        } else {
            vec![root.to_owned()]
        };
        Ok(Self {
            citation_paths: paths("citation-paths")?,
            name_paths,
            banned_words,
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
        let joined = name.replace('_', "").to_lowercase();
        let mut words = name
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
            });
        let word = words.find(|w| self.banned_words.contains(w)).or_else(|| {
            self.banned_words
                .iter()
                .find(|w| **w == joined || w.chars().count() >= 6 && joined.contains(*w))
                .cloned()
        })?;
        Some(format!(
            "Rename `{name}` to describe its purpose without the source word `{word}` and update its uses."
        ))
    }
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

fn is_docstring(node: &Node<'_>) -> bool {
    if !matches!(node.kind().as_ref(), "string" | "concatenated_string") {
        return false;
    }
    let Some(stmt) = node
        .ancestors()
        .find(|p| p.kind() != "parenthesized_expression")
    else {
        return false;
    };
    if stmt.kind() != "expression_statement" || stmt.children().any(|c| c.kind() == ",") {
        return false;
    }
    let Some(body) = stmt.parent() else {
        return false;
    };
    (body.kind() == "module"
        || body.kind() == "block"
            && body.parent().is_some_and(|p| {
                matches!(
                    p.kind().as_ref(),
                    "function_definition" | "class_definition"
                )
            }))
        && body
            .named_children()
            .find(|p| p.kind() != "comment")
            .is_some_and(|first| first.range() == stmt.range())
}

pub(crate) fn citation_ranges(node: &Node<'_>) -> Vec<Range<usize>> {
    if node.kind() == "comment" {
        let start = node.range().start;
        return CITATION
            .find_iter(&node.text())
            .map(|m| start + m.start()..start + m.end())
            .collect();
    }
    if !is_docstring(node) {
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
