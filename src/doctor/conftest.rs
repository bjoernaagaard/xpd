//! Pure structural planner for the managed `conftest.py` monkeypatch guard.
//!
//! Top-level function names come from the tree-sitter Python tree in [`crate::syntax`], so an
//! undecorated hook, a `@pytest.hookimpl` decorated hook, and a legacy guard all count. A file that
//! already defines any guard name without the complete public guard is a blocking conflict rather
//! than a second definition that would shadow the first (Ruff `F811`).
//!
//! Otherwise the guard's two imports are merged into the existing import block in Ruff isort
//! (`I001`) order: `NoReturn` joins an existing `from typing import ...` or is inserted sorted into
//! the standard-library section, `import pytest` joins the third-party section, and the guard body
//! follows the module after two blank lines. `libcst_native` validates the input and the output.

use std::collections::BTreeSet;

use super::spec::{CONFTEST_GUARD_BODY, CONFTEST_MONKEYPATCH_GUARD, CONFTEST_REQUIRED_MARKERS};
use crate::syntax::{self, Node};

/// Top-level functions that the managed guard defines.
const GUARD_FUNCTION_NAMES: [&str; 3] = [
    "forbid_monkeypatch",
    "pytest_collection_modifyitems",
    "pytest_fixture_setup",
];

/// `sys.stdlib_module_names` of `CPython` 3.14.10, without `__future__`, which has its own section.
const STDLIB_MODULES: &str = "\
_abc _aix_support _android_support _apple_support _ast _ast_unparse _asyncio _bisect _blake2 \
_bz2 _codecs _codecs_cn _codecs_hk _codecs_iso2022 _codecs_jp _codecs_kr _codecs_tw \
_collections _collections_abc _colorize _compat_pickle _contextvars _csv _ctypes _curses \
_curses_panel _datetime _dbm _decimal _elementtree _frozen_importlib \
_frozen_importlib_external _functools _gdbm _hashlib _heapq _hmac _imp _interpchannels \
_interpqueues _interpreters _io _ios_support _json _locale _lsprof _lzma _markupbase _md5 \
_multibytecodec _multiprocessing _opcode _opcode_metadata _operator _osx_support _overlapped \
_pickle _posixshmem _posixsubprocess _py_abc _py_warnings _pydatetime _pydecimal _pyio \
_pylong _pyrepl _queue _random _remote_debugging _scproxy _sha1 _sha2 _sha3 _signal \
_sitebuiltins _socket _sqlite3 _sre _ssl _stat _statistics _string _strptime _struct \
_suggestions _symtable _sysconfig _thread _threading_local _tkinter _tokenize _tracemalloc \
_types _typing _uuid _warnings _weakref _weakrefset _winapi _wmi _zoneinfo _zstd abc \
annotationlib antigravity argparse array ast asyncio atexit base64 bdb binascii bisect \
builtins bz2 cProfile calendar cmath cmd code codecs codeop collections colorsys compileall \
compression concurrent configparser contextlib contextvars copy copyreg csv ctypes curses \
dataclasses datetime dbm decimal difflib dis doctest email encodings ensurepip enum errno \
faulthandler fcntl filecmp fileinput fnmatch fractions ftplib functools gc genericpath \
getopt getpass gettext glob graphlib grp gzip hashlib heapq hmac html http idlelib imaplib \
importlib inspect io ipaddress itertools json keyword linecache locale logging lzma mailbox \
marshal math mimetypes mmap modulefinder msvcrt multiprocessing netrc nt ntpath nturl2path \
numbers opcode operator optparse os pathlib pdb pickle pickletools pkgutil platform plistlib \
poplib posix posixpath pprint profile pstats pty pwd py_compile pyclbr pydoc pydoc_data \
pyexpat queue quopri random re readline reprlib resource rlcompleter runpy sched secrets \
select selectors shelve shlex shutil signal site smtplib socket socketserver sqlite3 \
sre_compile sre_constants sre_parse ssl stat statistics string stringprep struct subprocess \
symtable sys sysconfig syslog tabnanny tarfile tempfile termios textwrap this threading time \
timeit tkinter token tokenize tomllib trace traceback tracemalloc tty turtle turtledemo \
types typing unicodedata unittest urllib uuid venv warnings wave weakref webbrowser winreg \
winsound wsgiref xml xmlrpc zipapp zipfile zipimport zlib zoneinfo";

/// Outcome of planning the monkeypatch guard for one `conftest.py`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ConftestPlan {
    /// The file already defines the public guard and both hooks.
    Converged,
    /// The file needs this complete new text.
    Write(String),
    /// The file cannot be merged safely; the text explains why.
    Conflict(String),
}

/// Project facts that decide Ruff isort sections and wrapping for a merged `conftest.py`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ImportContext {
    /// Top-level module names found under the project's Ruff `src` roots.
    pub(crate) first_party: BTreeSet<String>,
    /// Ruff `line-length` used to decide whether a merged `from` import wraps.
    pub(crate) line_length: usize,
}

/// Ruff isort sections in output order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Section {
    Future,
    StandardLibrary,
    ThirdParty,
    FirstParty,
    LocalFolder,
}

/// Ruff places every `import x` before any `from x import y` inside one section.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum ImportStyle {
    Straight,
    From,
}

/// One top-level import statement of the leading import block.
#[derive(Debug, Clone)]
struct ImportLine {
    section: Section,
    style: ImportStyle,
    key: String,
    chunk_start: usize,
    line_end: usize,
}

/// The leading import block of a module and where its docstring ends.
#[derive(Debug, Default)]
struct LeadingBlock {
    imports: Vec<ImportLine>,
    docstring_end: Option<usize>,
}

/// A byte-range replacement; insertions have `start == end`.
#[derive(Debug)]
struct Edit {
    start: usize,
    end: usize,
    text: String,
    section: Section,
}

/// Plans the managed guard for `existing` `conftest.py` text (`None` when the file is absent).
pub(crate) fn plan_conftest_guard(existing: Option<&str>, context: &ImportContext) -> ConftestPlan {
    let Some(text) = existing.filter(|text| !text.trim().is_empty()) else {
        return ConftestPlan::Write(CONFTEST_MONKEYPATCH_GUARD.to_owned());
    };
    if let Err(error) = libcst_native::parse_module(text, None) {
        return ConftestPlan::Conflict(format!(
            "is not valid Python ({error:?}); fix the syntax error before xpd doctor merges the monkeypatch guard"
        ));
    }
    let names = top_level_function_names(text);
    let present: Vec<&str> = GUARD_FUNCTION_NAMES
        .into_iter()
        .filter(|name| names.contains(*name))
        .collect();
    if present.len() == GUARD_FUNCTION_NAMES.len()
        && CONFTEST_REQUIRED_MARKERS
            .iter()
            .all(|marker| text.contains(marker))
    {
        return ConftestPlan::Converged;
    }
    if !present.is_empty() {
        let missing: Vec<&str> = GUARD_FUNCTION_NAMES
            .into_iter()
            .filter(|name| !present.contains(name))
            .collect();
        return ConftestPlan::Conflict(format!(
            "already defines `{}` without `{}`; merge the public `forbid_monkeypatch` guard and both hooks by hand instead of appending a shadowing copy (F811)",
            present.join("`, `"),
            missing.join("`, `"),
        ));
    }
    match merge_conftest_guard(text, context) {
        Ok(after) => ConftestPlan::Write(after),
        Err(reason) => ConftestPlan::Conflict(reason),
    }
}

/// Names of top-level `def` statements, including decorated ones.
pub(crate) fn top_level_function_names(source: &str) -> BTreeSet<String> {
    let root = syntax::parse(source);
    root.root()
        .children()
        .filter_map(|node| {
            let definition = match node.kind().as_ref() {
                "function_definition" => node,
                "decorated_definition" => node.field("definition")?,
                _ => return None,
            };
            if definition.kind() != "function_definition" {
                return None;
            }
            definition
                .field("name")
                .map(|name| name.text().into_owned())
        })
        .collect()
}

/// Merges the guard imports into `text` in Ruff isort order and appends the guard body.
fn merge_conftest_guard(text: &str, context: &ImportContext) -> Result<String, String> {
    let root = syntax::parse(text);
    let top: Vec<Node<'_>> = root.root().children().collect();
    if has_imports_after_code(&top) {
        return Err(
            "has top-level imports after executable code; move imports to the top before xpd doctor merges the monkeypatch guard"
                .to_owned(),
        );
    }
    let block = leading_block(text, &top, &context.first_party);
    let mut edits = Vec::new();
    let mut prepend = Vec::new();
    let typing_from = top.iter().find(|node| {
        node.kind() == "import_from_statement"
            && node
                .field("module_name")
                .is_some_and(|module| module.text() == "typing")
    });
    match typing_from {
        Some(node) if binds_name(node, "NoReturn") => {}
        Some(node) => edits.push(Edit {
            start: node.range().start,
            end: node.range().end,
            text: merged_typing_import(node, context.line_length)?,
            section: Section::StandardLibrary,
        }),
        None if block.imports.is_empty() => prepend.push("from typing import NoReturn"),
        None => edits.push(insert_edit(
            text,
            &block.imports,
            (Section::StandardLibrary, ImportStyle::From, "typing"),
            "from typing import NoReturn",
        )),
    }
    let has_pytest = top.iter().any(|node| {
        node.kind() == "import_statement"
            && node
                .field_children("name")
                .any(|name| name.kind() == "dotted_name" && name.text() == "pytest")
    });
    if !has_pytest {
        if block.imports.is_empty() {
            prepend.push("import pytest");
        } else {
            edits.push(insert_edit(
                text,
                &block.imports,
                (Section::ThirdParty, ImportStyle::Straight, "pytest"),
                "import pytest",
            ));
        }
    }
    let merged = if prepend.is_empty() {
        apply_edits(text, edits)
    } else {
        prepend_import_block(&apply_edits(text, edits), block.docstring_end, &prepend)
    };
    let after = format!("{}\n\n\n{CONFTEST_GUARD_BODY}", merged.trim_end());
    if let Err(error) = libcst_native::parse_module(&after, None) {
        return Err(format!(
            "cannot merge the monkeypatch guard into valid Python ({error:?}); merge it by hand"
        ));
    }
    Ok(after)
}

/// Whether any top-level import statement appears after non-import executable code.
fn has_imports_after_code(top: &[Node<'_>]) -> bool {
    let mut seen_statement = false;
    let mut past_imports = false;
    for node in top {
        match node.kind().as_ref() {
            "comment" => {}
            "expression_statement" if !seen_statement && is_docstring(node) => {
                seen_statement = true;
            }
            "future_import_statement" | "import_statement" | "import_from_statement" => {
                if past_imports {
                    return true;
                }
                seen_statement = true;
            }
            _ => {
                seen_statement = true;
                past_imports = true;
            }
        }
    }
    false
}

/// Collects the module docstring end and the import statements before the first other statement.
fn leading_block(text: &str, top: &[Node<'_>], first_party: &BTreeSet<String>) -> LeadingBlock {
    let mut block = LeadingBlock::default();
    let mut seen_statement = false;
    for node in top {
        let range = node.range();
        let kind = node.kind();
        let (section, style, key) = match kind.as_ref() {
            "comment" => continue,
            "expression_statement" if !seen_statement && is_docstring(node) => {
                seen_statement = true;
                block.docstring_end = Some(line_end(text, range.end));
                continue;
            }
            "future_import_statement" => {
                (Section::Future, ImportStyle::From, "__future__".to_owned())
            }
            "import_statement" => {
                let Some(name) = node.field("name") else {
                    break;
                };
                let module = name.field("name").unwrap_or(name).text().into_owned();
                (
                    classify_module(&module, first_party),
                    ImportStyle::Straight,
                    module,
                )
            }
            "import_from_statement" => {
                let Some(module) = node.field("module_name") else {
                    break;
                };
                let module = module.text().into_owned();
                (
                    classify_module(&module, first_party),
                    ImportStyle::From,
                    module,
                )
            }
            _ => break,
        };
        seen_statement = true;
        block.imports.push(ImportLine {
            section,
            style,
            key: key.to_lowercase(),
            chunk_start: chunk_start(text, line_start(text, range.start)),
            line_end: line_end(text, range.end),
        });
    }
    block
}

fn is_docstring(node: &Node<'_>) -> bool {
    let mut named = node.named_children();
    named.next().is_some_and(|child| child.kind() == "string") && named.next().is_none()
}

/// Ruff isort section of `module`.
fn classify_module(module: &str, first_party: &BTreeSet<String>) -> Section {
    if module.starts_with('.') {
        return Section::LocalFolder;
    }
    let top = module.split('.').next().unwrap_or(module);
    if top == "__future__" {
        Section::Future
    } else if STDLIB_MODULES.split_whitespace().any(|name| name == top) {
        Section::StandardLibrary
    } else if first_party.contains(top) {
        Section::FirstParty
    } else {
        Section::ThirdParty
    }
}

/// Whether an `import_from_statement` binds `name` unaliased (or imports `*`).
fn binds_name(node: &Node<'_>, name: &str) -> bool {
    node.children()
        .any(|child| child.kind() == "wildcard_import")
        || node
            .field_children("name")
            .any(|imported| imported.kind() == "dotted_name" && imported.text() == name)
}

/// Re-renders `from typing import ...` with `NoReturn` added in Ruff member order.
fn merged_typing_import(node: &Node<'_>, line_length: usize) -> Result<String, String> {
    if node.dfs().any(|child| child.kind() == "comment") {
        return Err(
            "has a commented `from typing import` statement; add `NoReturn` to it by hand"
                .to_owned(),
        );
    }
    let mut names: Vec<String> = node
        .field_children("name")
        .map(|name| name.text().into_owned())
        .collect();
    names.push("NoReturn".to_owned());
    names.sort_by_key(|name| member_key(name));
    let single = format!("from typing import {}", names.join(", "));
    if !node.text().contains('(') && single.len() <= line_length {
        return Ok(single);
    }
    let mut out = String::from("from typing import (\n");
    for name in &names {
        out.push_str("    ");
        out.push_str(name);
        out.push_str(",\n");
    }
    out.push(')');
    Ok(out)
}

/// Ruff `order-by-type` member key: constants, then classes, then everything else.
fn member_key(member: &str) -> (u8, String) {
    let bound = member.split(" as ").next().unwrap_or(member).trim();
    let cased: Vec<char> = bound.chars().filter(char::is_ascii_alphabetic).collect();
    let rank = if bound.len() > 1 && !cased.is_empty() && cased.iter().all(char::is_ascii_uppercase)
    {
        0
    } else if bound.starts_with(|c: char| c.is_ascii_uppercase()) {
        1
    } else {
        2
    };
    (rank, bound.to_lowercase())
}

/// Insertion of `line` into the leading import block at its Ruff isort position.
fn insert_edit(
    text: &str,
    imports: &[ImportLine],
    (section, style, key): (Section, ImportStyle, &str),
    line: &str,
) -> Edit {
    let rank = (style, key.to_lowercase());
    let same: Vec<&ImportLine> = imports.iter().filter(|i| i.section == section).collect();
    let (pos, body) = if let Some(last) = same.last() {
        same.iter()
            .find(|i| (i.style, i.key.clone()) > rank)
            .map_or((last.line_end, format!("{line}\n")), |next| {
                (next.chunk_start, format!("{line}\n"))
            })
    } else if let Some(later) = imports.iter().find(|i| i.section > section) {
        (later.chunk_start, format!("{line}\n\n"))
    } else {
        let end = imports.last().map_or(0, |i| i.line_end);
        (end, format!("\n{line}\n"))
    };
    let lead = if pos == text.len() && !text.is_empty() && !text.ends_with('\n') {
        "\n"
    } else {
        ""
    };
    Edit {
        start: pos,
        end: pos,
        text: format!("{lead}{body}"),
        section,
    }
}

/// Applies non-overlapping edits; insertions at one position keep section order.
fn apply_edits(text: &str, mut edits: Vec<Edit>) -> String {
    edits.sort_by(|a, b| a.start.cmp(&b.start).then(a.section.cmp(&b.section)));
    let mut out = String::with_capacity(text.len() + 64);
    let mut cursor = 0;
    for edit in edits {
        out.push_str(&text[cursor..edit.start]);
        out.push_str(&edit.text);
        cursor = edit.end;
    }
    out.push_str(&text[cursor..]);
    out
}

/// Inserts a fresh import block (one section per line) after the docstring of an import-free module.
fn prepend_import_block(text: &str, docstring_end: Option<usize>, lines: &[&str]) -> String {
    let pos = docstring_end.unwrap_or(0).min(text.len());
    let (head, rest) = text.split_at(pos);
    let rest = rest.trim_start();
    let mut out = head.to_owned();
    if !out.is_empty() {
        if !out.ends_with('\n') {
            out.push('\n');
        }
        out.push('\n');
    }
    out.push_str(&lines.join("\n\n"));
    out.push('\n');
    if !rest.is_empty() {
        let definition = ["def ", "async def ", "class ", "@"]
            .iter()
            .any(|prefix| rest.starts_with(prefix));
        out.push_str(if definition { "\n\n" } else { "\n" });
        out.push_str(rest);
    }
    out
}

fn line_start(text: &str, pos: usize) -> usize {
    text[..pos].rfind('\n').map_or(0, |idx| idx + 1)
}

fn line_end(text: &str, pos: usize) -> usize {
    text[pos..]
        .find('\n')
        .map_or(text.len(), |idx| pos + idx + 1)
}

/// Start of the comment lines directly above the line starting at `start`.
fn chunk_start(text: &str, start: usize) -> usize {
    let mut start = start;
    while start > 0 {
        let prev_start = line_start(text, start - 1);
        if text[prev_start..start].trim_start().starts_with('#') {
            start = prev_start;
        } else {
            break;
        }
    }
    start
}
