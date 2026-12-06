//! The settings of xpd for one project: the `[tool.xpd]` table of the closest `pyproject.toml`
//! that has one, and below that the user's own file, `$XDG_CONFIG_HOME/xpd/config.toml`.
//!
//! ```toml
//! # pyproject.toml
//! [tool.xpd]
//! style = "strict"
//! ```
//!
//! The user's file holds the same keys at its top, as in `style = "strict"`. A key that the
//! project file sets wins over the user's file. The project file also holds the record of
//! `xpd doctor`'s configuration, the `[tool.xpd.doctor]` table, and any recorded size ratchet
//! ceilings in `[tool.xpd.ratchet]`.

use std::collections::BTreeMap;
use std::env;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail, ensure};
use ast_grep_language::SupportLang;
use toml_edit::TableLike;

use crate::bloat::{
    FileSizeSummary, MAX_FUNCTION_STATEMENTS, MAX_MODULE_STATEMENTS, ModuleRatchetEdit,
};
use crate::reference_rules::ReferenceRules;
use crate::source::File;
use crate::style::Style;
use crate::toml;

/// The file of a project that can hold xpd's settings.
const PROJECT_FILE: &str = "pyproject.toml";
/// The table of [`PROJECT_FILE`] that holds them.
const PROJECT_TABLE: [&str; 2] = ["tool", "xpd"];
/// The key of the house style.
const STYLE: &str = "style";
/// The key of the doctor record, which only the project file holds.
const DOCTOR: &str = "doctor";
/// The key of the recorded size ratchet, which only the project file holds.
const RATCHET: &str = "ratchet";
/// The key of extra non-Python languages enabled for `xpd check`.
const LANGUAGES: &str = "languages";

/// Recorded statement ceilings for one existing oversized file in `[tool.xpd.ratchet]`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct FileRatchet {
    pub(crate) statements: usize,
    pub(crate) functions: BTreeMap<String, usize>,
}

/// Ways a working-tree `[tool.xpd.ratchet]` entry regressed relative to git `HEAD`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct HeadFileViolation {
    pub(crate) added_entry: bool,
    pub(crate) raised_module: Option<(usize, usize)>,
    pub(crate) raised_functions: BTreeMap<String, (Option<usize>, usize)>,
}

impl HeadFileViolation {
    fn is_empty(&self) -> bool {
        !self.added_entry && self.raised_module.is_none() && self.raised_functions.is_empty()
    }
}

/// Recorded size ratchet loaded from `[tool.xpd.ratchet]` in the project's `pyproject.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct SizeRatchet {
    /// Directory containing the `pyproject.toml` that defines this ratchet.
    pub(crate) root: Option<PathBuf>,
    /// Recorded file ceilings keyed by normalized forward-slash path relative to `root`.
    pub(crate) files: BTreeMap<String, FileRatchet>,
    /// Any ratchet entries added or raised relative to git `HEAD`.
    pub(crate) head_violations: BTreeMap<String, HeadFileViolation>,
}

impl SizeRatchet {
    /// Resolves `path` (and optional `disk` path) to its normalized key relative to `root`.
    pub(crate) fn key_for(&self, path: &Path, disk: Option<&Path>) -> Option<String> {
        let root = self.root.as_deref()?;
        let candidate = disk.unwrap_or(path);
        let abs = std::fs::canonicalize(candidate)
            .or_else(|_| std::path::absolute(candidate))
            .ok()?;
        let rel = abs.strip_prefix(root).ok()?;
        Some(normalize_rel_path(&rel.to_string_lossy()))
    }

    /// Returns the recorded ratchet entry for `path`, if any.
    pub(crate) fn entry_for(&self, path: &Path, disk: Option<&Path>) -> Option<&FileRatchet> {
        if self.files.is_empty() {
            return None;
        }
        let key = self.key_for(path, disk)?;
        self.files.get(&key)
    }

    /// Returns any git-`HEAD` monotonicity violation recorded for `path`.
    pub(crate) fn head_violation_for(
        &self,
        path: &Path,
        disk: Option<&Path>,
    ) -> Option<&HeadFileViolation> {
        if self.head_violations.is_empty() {
            return None;
        }
        let key = self.key_for(path, disk)?;
        self.head_violations.get(&key)
    }
}

/// What the settings files say for one project.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Settings {
    pub(crate) style: Style,
    pub(crate) ratchet: SizeRatchet,
    pub(crate) references: ReferenceRules,
    pub(crate) languages: Vec<SupportLang>,
}

impl Settings {
    /// The settings for the project in the folder `project`. A file that does not parse, a key
    /// that is no setting and a value that a setting does not take are errors that name the
    /// file.
    pub(crate) fn find(project: &Path) -> Result<Self> {
        Self::find_in(project, Path::new(""))
    }

    pub(crate) fn find_in(project: &Path, invocation_dir: &Path) -> Result<Self> {
        let (project_style, ratchet, references, languages) = match project_table(project)? {
            Some((file, doc)) => {
                let table = toml::get(&doc, &PROJECT_TABLE).and_then(|item| item.as_table_like());
                match table {
                    Some(table) => {
                        let style = style(
                            table,
                            &file,
                            &[STYLE, DOCTOR, RATCHET, "references", LANGUAGES],
                        )?;
                        let ratchet = load_ratchet(table, &file)?;
                        let languages = load_languages(table, &file)?;
                        (
                            style,
                            ratchet,
                            ReferenceRules::load(table, &file)?,
                            languages,
                        )
                    }
                    None => (
                        None,
                        SizeRatchet::default(),
                        ReferenceRules::default(),
                        Vec::new(),
                    ),
                }
            }
            None => (
                None,
                SizeRatchet::default(),
                ReferenceRules::default(),
                Vec::new(),
            ),
        };
        let style = match project_style {
            Some(style) => Some(style),
            None => user_style(invocation_dir)?,
        };
        Ok(Self {
            style: style.unwrap_or_default(),
            ratchet,
            references,
            languages,
        })
    }
}

/// The closest `pyproject.toml` at or above `project` that has a `[tool.xpd]` table.
fn project_table(project: &Path) -> Result<Option<(PathBuf, toml::Toml)>> {
    let bound = crate::project::boundary();
    let project = std::fs::canonicalize(project).or_else(|_| std::path::absolute(project))?;
    for folder in project
        .ancestors()
        .take_while(|dir| bound.as_deref().is_none_or(|root| dir.starts_with(root)))
    {
        let file = folder.join(PROJECT_FILE);
        if let Some(doc) = toml::read(&file).map_err(|error| anyhow!(error))?
            && toml::get(&doc, &PROJECT_TABLE).is_some()
        {
            return Ok(Some((file, doc)));
        }
    }
    Ok(None)
}

/// The style that the user's own file sets. `None` without such a file.
fn user_style(invocation_dir: &Path) -> Result<Option<Style>> {
    let Some(file) = user_file() else {
        return Ok(None);
    };
    match toml::read(&invocation_dir.join(&file)).map_err(|error| anyhow!(error))? {
        Some(doc) => style(doc.as_table(), &file, &[STYLE]),
        None => Ok(None),
    }
}

/// The user's settings file: `xpd/config.toml` in `$XDG_CONFIG_HOME`, or else in `.config` in
/// the home folder. On Windows the folder is `%APPDATA%`. `None` when the variables name no
/// folder.
fn user_file() -> Option<PathBuf> {
    let var = |name| env::var_os(name).filter(|value| !value.is_empty());
    let config = if let Some(config) = var("XDG_CONFIG_HOME") {
        PathBuf::from(config)
    } else if cfg!(windows) {
        PathBuf::from(var("APPDATA")?)
    } else {
        PathBuf::from(var("HOME")?).join(".config")
    };
    Some(config.join("xpd").join("config.toml"))
}

/// The style that `table`, the settings table of `file`, sets. `None` when it sets none. A key
/// outside `keys` is an error.
fn style(table: &dyn TableLike, file: &Path, keys: &[&str]) -> Result<Option<Style>> {
    let file = file.display();
    if let Some((key, _)) = table.iter().find(|(key, _)| !keys.contains(key)) {
        bail!(
            "unknown setting in {file}: xpd has no setting named {key}. It reads {}",
            keys.join(" and ")
        );
    }
    let Some(item) = table.get(STYLE) else {
        return Ok(None);
    };
    let named = item
        .as_str()
        .and_then(|name| Style::ALL.into_iter().find(|style| style.as_str() == name));
    if let Some(style) = named {
        return Ok(Some(style));
    }
    let found = toml::Observed::of_item(item)
        .map_or_else(|| "an array of tables".to_owned(), |value| value.show());
    let allowed: Vec<String> = (Style::ALL.iter())
        .map(|style| format!("{:?}", style.as_str()))
        .collect();
    bail!(
        "invalid setting value in {file}: {STYLE} is {found}, and the allowed values are {}",
        allowed.join(" and ")
    )
}

/// Loads `[tool.xpd] languages = [...]` from `table` in `file`.
fn load_languages(table: &dyn TableLike, file: &Path) -> Result<Vec<SupportLang>> {
    let Some(item) = table.get(LANGUAGES) else {
        return Ok(Vec::new());
    };
    let display = file.display();
    let Some(array) = item.as_array() else {
        bail!("invalid setting value in {display}: {LANGUAGES} must be an array of language names");
    };
    let mut languages = Vec::new();
    for value in array {
        let Some(raw) = value.as_str() else {
            bail!("invalid setting value in {display}: each entry of {LANGUAGES} must be a string");
        };
        let mapped: &[SupportLang] = match raw.to_ascii_lowercase().as_str() {
            "python" | "py" => &[SupportLang::Python],
            "javascript" | "js" | "jsx" => &[SupportLang::JavaScript],
            "typescript" | "ts" => &[SupportLang::TypeScript, SupportLang::Tsx],
            "tsx" => &[SupportLang::Tsx],
            "go" => &[SupportLang::Go],
            "rust" | "rs" => &[SupportLang::Rust],
            _ => bail!(
                "invalid setting value in {display}: {LANGUAGES} does not support {raw:?}. Allowed values are python, javascript, typescript, tsx, go, and rust"
            ),
        };
        for &lang in mapped {
            if !languages.contains(&lang) {
                languages.push(lang);
            }
        }
    }
    Ok(languages)
}

/// Loads `[tool.xpd.ratchet]` from `table` in `file` and checks git `HEAD` monotonicity.
fn load_ratchet(table: &dyn TableLike, file: &Path) -> Result<SizeRatchet> {
    let Some(item) = table.get(RATCHET) else {
        return Ok(SizeRatchet::default());
    };
    let files = parse_ratchet_table(item, file)?;
    if files.is_empty() {
        return Ok(SizeRatchet::default());
    }
    let root = file.parent().unwrap_or_else(|| Path::new("."));
    let root = std::fs::canonicalize(root).or_else(|_| std::path::absolute(root))?;
    let head_violations = git_head_ratchet_violations(file, &files);
    Ok(SizeRatchet {
        root: Some(root),
        files,
        head_violations,
    })
}

/// Parses `[tool.xpd.ratchet]` into a map of normalized relative paths to ceilings.
fn parse_ratchet_table(
    item: &toml_edit::Item,
    file: &Path,
) -> Result<BTreeMap<String, FileRatchet>> {
    let display = file.display();
    let Some(ratchet_table) = item.as_table_like() else {
        bail!("invalid setting value in {display}: [tool.xpd.ratchet] must be a table");
    };
    let mut files = BTreeMap::new();
    for (raw_path, entry_item) in ratchet_table.iter() {
        let key = normalize_rel_path(raw_path);
        ensure!(
            !key.is_empty() && !key.starts_with('/') && !key.split('/').any(|seg| seg == ".."),
            "invalid ratchet path in {display}: {raw_path:?} must be a relative path inside the project"
        );
        let Some(entry_table) = entry_item.as_table_like() else {
            bail!(
                "invalid ratchet entry in {display}: [tool.xpd.ratchet.{raw_path:?}] must be a table"
            );
        };
        if let Some((unknown, _)) = entry_table
            .iter()
            .find(|(k, _)| !matches!(*k, "statements" | "functions"))
        {
            bail!(
                "unknown key in {display} [tool.xpd.ratchet.{raw_path:?}]: {unknown}. Allowed keys are statements and functions"
            );
        }
        let statements = parse_positive_usize(
            entry_table.get("statements"),
            &format!("{display} [tool.xpd.ratchet.{raw_path:?}].statements"),
        )?;
        let mut functions = BTreeMap::new();
        if let Some(fn_item) = entry_table.get("functions") {
            let Some(fn_table) = fn_item.as_table_like() else {
                bail!(
                    "invalid ratchet entry in {display}: [tool.xpd.ratchet.{raw_path:?}].functions must be a table"
                );
            };
            for (fn_name, cap_item) in fn_table.iter() {
                let cap = parse_positive_usize(
                    Some(cap_item),
                    &format!("{display} [tool.xpd.ratchet.{raw_path:?}].functions.{fn_name}"),
                )?;
                ensure!(
                    cap > MAX_FUNCTION_STATEMENTS,
                    "invalid ratchet entry in {display}: function `{fn_name}` in {raw_path:?} has ceiling {cap}, which is at or below the fixed limit {MAX_FUNCTION_STATEMENTS}"
                );
                functions.insert(fn_name.to_owned(), cap);
            }
        }
        ensure!(
            statements > MAX_MODULE_STATEMENTS || !functions.is_empty(),
            "invalid ratchet entry in {display}: {raw_path:?} has {statements} statements and no oversized functions, which is already within the fixed limit {MAX_MODULE_STATEMENTS}"
        );
        files.insert(
            key,
            FileRatchet {
                statements,
                functions,
            },
        );
    }
    Ok(files)
}

/// Parses a strictly positive integer ceiling from a TOML item.
fn parse_positive_usize(item: Option<&toml_edit::Item>, label: &str) -> Result<usize> {
    let Some(raw) = item.and_then(toml_edit::Item::as_integer) else {
        bail!("{label} must be a positive integer");
    };
    ensure!(raw > 0, "{label} must be a positive integer");
    usize::try_from(raw).map_err(|_| anyhow!("{label} is out of range"))
}

/// Normalizes a relative path key to forward slashes without a leading `./`.
fn normalize_rel_path(raw: &str) -> String {
    let normalized = raw.replace('\\', "/");
    normalized
        .strip_prefix("./")
        .unwrap_or(&normalized)
        .to_owned()
}

/// Compares working-tree `[tool.xpd.ratchet]` against git `HEAD`'s `pyproject.toml`.
fn git_head_ratchet_violations(
    file: &Path,
    current: &BTreeMap<String, FileRatchet>,
) -> BTreeMap<String, HeadFileViolation> {
    let Some(head_files) = read_head_ratchet(file) else {
        return BTreeMap::new();
    };
    if head_files.is_empty() {
        return BTreeMap::new();
    }
    let mut violations = BTreeMap::new();
    for (path, entry) in current {
        let mut violation = HeadFileViolation::default();
        match head_files.get(path) {
            None => {
                violation.added_entry = true;
            }
            Some(head) => {
                if entry.statements > head.statements {
                    violation.raised_module = Some((head.statements, entry.statements));
                }
                for (fn_name, &cap) in &entry.functions {
                    match head.functions.get(fn_name) {
                        None => {
                            violation
                                .raised_functions
                                .insert(fn_name.clone(), (None, cap));
                        }
                        Some(&head_cap) if cap > head_cap => {
                            violation
                                .raised_functions
                                .insert(fn_name.clone(), (Some(head_cap), cap));
                        }
                        Some(_) => {}
                    }
                }
            }
        }
        if !violation.is_empty() {
            violations.insert(path.clone(), violation);
        }
    }
    violations
}

/// Reads `[tool.xpd.ratchet]` from `HEAD`'s copy of `file`, if the project is inside git.
fn read_head_ratchet(file: &Path) -> Option<BTreeMap<String, FileRatchet>> {
    let dir = file.parent()?;
    let top_raw = crate::git::output(dir, &["rev-parse", "--show-toplevel"]).ok()?;
    let top = std::fs::canonicalize(Path::new(top_raw.trim())).ok()?;
    let abs_file = std::fs::canonicalize(file).ok()?;
    let rel_file = abs_file.strip_prefix(&top).ok()?;
    let git_spec = format!("HEAD:{}", normalize_rel_path(&rel_file.to_string_lossy()));
    let head_text = crate::git::output(&top, &["show", &git_spec]).ok()?;
    let doc: toml::Toml = head_text.parse().ok()?;
    let item = toml::get(&doc, &["tool", "xpd", "ratchet"])?;
    parse_ratchet_table(item, file).ok()
}

impl SizeRatchet {
    pub(crate) fn module_edit(
        &self,
        file: File<'_>,
        summary: &FileSizeSummary,
    ) -> Option<ModuleRatchetEdit> {
        if self
            .head_violation_for(file.path, file.disk)
            .is_some_and(|v| v.added_entry || v.raised_module.is_some())
        {
            return None;
        }
        crate::bloat::module_ratchet_edit(summary, self.entry_for(file.path, file.disk)?)
    }

    pub(crate) fn fix_module(
        &mut self,
        file: crate::source::File<'_>,
        summary: &crate::bloat::FileSizeSummary,
    ) -> Result<bool> {
        use std::io::Read;
        let Some(key) = self.key_for(file.path, file.disk) else {
            return Ok(false);
        };
        let Some(recorded) = self.files.get(&key) else {
            return Ok(false);
        };
        let Some(edit) = self.module_edit(file, summary) else {
            return Ok(false);
        };
        let path = self
            .root
            .as_ref()
            .expect("ratchet file has a project root")
            .join(PROJECT_FILE);
        let mut handle = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)?;
        handle.lock()?;
        let mut before = String::new();
        handle.read_to_string(&mut before)?;
        let parsed = toml_edit::Document::parse(before.as_str())?;
        let ratchet = parsed
            .get("tool")
            .and_then(|item| item.get("xpd"))
            .and_then(|item| item.get(RATCHET))
            .context("ratchet table disappeared")?;
        ensure!(
            parse_ratchet_table(ratchet, &path)? == self.files,
            "ratchet changed during check"
        );
        let entry = ratchet
            .as_table_like()
            .and_then(|table| table.iter().find(|(raw, _)| normalize_rel_path(raw) == key))
            .context("ratchet entry disappeared")?
            .1;
        let mut changes = RatchetTomlEdits::new(&before);
        if let ModuleRatchetEdit::Lower(new) = &edit {
            changes.lower(&entry["statements"], new.statements)?;
            for (name, cap) in &recorded.functions {
                let item = &entry["functions"][name];
                match new.functions.get(name) {
                    None => changes.remove(item)?,
                    Some(count) if count < cap => changes.lower(item, *count)?,
                    _ => {}
                }
            }
        } else {
            changes.remove(entry)?;
        }
        let after = changes.apply()?;
        let parsed: toml::Toml = after.parse()?;
        let candidate =
            match toml::get(&parsed, &PROJECT_TABLE).and_then(toml_edit::Item::as_table_like) {
                Some(table) => load_ratchet(table, &path)?,
                None => Self::default(),
            };
        let mut expected = self.files.clone();
        match edit {
            ModuleRatchetEdit::Remove => {
                expected.remove(&key);
            }
            ModuleRatchetEdit::Lower(new) => {
                expected.insert(key, new);
            }
        }
        ensure!(
            candidate.files == expected,
            "ratchet edit changed an unexpected ceiling"
        );
        if crate::bloat::module_size_message(summary, file, &candidate).is_some() {
            return Ok(false);
        }
        ensure!(
            std::fs::read_to_string(&path)? == before,
            "project file changed during check"
        );
        crate::journal::replace(&path, &after)?;
        *self = candidate;
        Ok(true)
    }
}

struct RatchetTomlEdits<'a> {
    source: &'a str,
    tokens: Vec<toml_parser::lexer::Token>,
    changes: Vec<(std::ops::Range<usize>, String)>,
}

impl<'a> RatchetTomlEdits<'a> {
    fn new(source: &'a str) -> Self {
        Self {
            source,
            tokens: toml_parser::Source::new(source).lex().collect(),
            changes: Vec::new(),
        }
    }

    fn lower(&mut self, item: &toml_edit::Item, count: usize) -> Result<()> {
        self.changes.push((
            item.span().context("missing ceiling position")?,
            count.to_string(),
        ));
        Ok(())
    }

    fn remove(&mut self, item: &toml_edit::Item) -> Result<()> {
        if let Some(table) = item.as_table() {
            if !table.is_implicit() {
                self.erase(table.span().context("missing ratchet header position")?);
            }
            for (_, child) in table {
                self.remove(child)?;
            }
            return Ok(());
        }
        if let Some(inline) = item.as_inline_table().filter(|table| table.is_dotted()) {
            for (_, child) in inline.get_values() {
                self.erase_assignment(
                    child
                        .span()
                        .context("missing dotted ratchet value position")?,
                )?;
            }
            return Ok(());
        }
        self.erase_assignment(item.span().context("missing ratchet value position")?)
    }

    fn erase_assignment(&mut self, span: std::ops::Range<usize>) -> Result<()> {
        use toml_parser::lexer::TokenKind as K;
        let start = self
            .tokens
            .partition_point(|token| token.span().end() <= span.start);
        let prior: Vec<_> = self.tokens[..start]
            .iter()
            .rev()
            .filter(|t| t.kind() != K::Whitespace)
            .collect();
        ensure!(
            prior.first().is_some_and(|t| t.kind() == K::Equals),
            "missing ratchet assignment"
        );
        let mut key = 1;
        while prior.get(key + 1).is_some_and(|t| t.kind() == K::Dot) {
            key += 2;
        }
        let mut range = prior
            .get(key)
            .context("missing ratchet key position")?
            .span()
            .start()..span.end;
        let following = self.tokens.partition_point(|t| t.span().start() < span.end);
        let next = self.tokens[following..]
            .iter()
            .find(|t| !matches!(t.kind(), K::Whitespace | K::Newline | K::Comment));
        if let Some(comma) = next.filter(|t| t.kind() == K::Comma) {
            range.end = comma.span().end();
        } else if let Some(comma) = prior.get(key + 1).filter(|t| t.kind() == K::Comma) {
            range.start = comma.span().start();
        }
        self.erase(range);
        Ok(())
    }

    fn erase(&mut self, range: std::ops::Range<usize>) {
        let start = self.source[..range.start].rfind('\n').map_or(0, |i| i + 1);
        let end = self.source[range.end..]
            .find('\n')
            .map_or(self.source.len(), |i| range.end + i + 1);
        let full_line = self.source[start..range.start].trim().is_empty()
            && self.source[range.end..end].trim().is_empty();
        let range = if full_line { start..end } else { range };
        let mut retained = String::new();
        for line in self.source[range.clone()].split_inclusive('\n') {
            if line.trim().is_empty() {
                retained.push_str(line);
            } else if let Some(comment) = toml_parser::Source::new(line)
                .lex()
                .find(|t| t.kind() == toml_parser::lexer::TokenKind::Comment)
            {
                retained.push_str(&line[line[..comment.span().start()].trim_end().len()..]);
            }
        }
        self.changes.push((range, retained));
    }

    fn apply(mut self) -> Result<String> {
        self.changes.sort_by_key(|(range, _)| range.start);
        let mut result = String::new();
        let mut end = 0;
        for (range, replacement) in self.changes {
            if range.start >= end {
                result.push_str(&self.source[end..range.start]);
            } else {
                ensure!(replacement.is_empty(), "overlapping ratchet edits");
            }
            result.push_str(&replacement);
            end = end.max(range.end);
        }
        result.push_str(&self.source[end..]);
        Ok(result)
    }
}
