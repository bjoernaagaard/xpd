//! Auto-import binding analysis and single-file fix construction for [`super::Parsed`].

use std::cell::{OnceCell, RefCell};
use std::collections::BTreeMap;

use ast_grep_core::NodeMatch;
use ast_grep_core::tree_sitter::StrDoc;
use ast_grep_language::SupportLang;

use super::Parsed;
use super::consent::consent_of;
use crate::fix_safety::Applicability;
use crate::names::FileIndex;
use crate::pack::Pack;
use crate::python_ast::module_import_insertion_offset;
use crate::rewrite::algebra::RewriteSpec;
use crate::rule::Rule;
use crate::syntax::Node;
use crate::text_edit::Replacement;
use xpd_fix::edit::{range_of, text_of};
use xpd_fix::{Consent, Draft, FileFix, Imports, SafeDeletion};
use xpd_lint::{Linter, Session};

/// How a file binds a name that it imports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Binding {
    /// `import <module> as <name>` (or `import <module>` when `name == module`), used as a dotted prefix.
    Alias,
    /// `from <module> import <name>`, which a fix uses bare.
    Member,
}

/// One name that a file imports from `module` under its own name or as an alias.
#[derive(Debug)]
pub(super) struct Import {
    module: String,
    name: String,
    binding: Binding,
}

/// A name that a fix of a pack may write, which the file does not bind to its module.
#[derive(Debug, Clone, Copy)]
pub(super) struct Unbound<'p> {
    name: &'p str,
    module: &'p str,
    binding: Binding,
}

impl Unbound<'_> {
    fn import_statement(&self) -> String {
        match self.binding {
            Binding::Alias if self.name == self.module => format!("import {}", self.module),
            Binding::Alias => format!("import {} as {}", self.module, self.name),
            Binding::Member => format!("from {} import {}", self.module, self.name),
        }
    }
}

/// Every import in the file that binds a name a fix can write anywhere in the file. An import
/// inside a function or a class binds the name only there, so it does not count. `None` for a
/// file that is not Python, where no name of a pack needs an import.
pub(super) fn imports(index: &FileIndex<'_>, language: SupportLang) -> Option<Vec<Import>> {
    if language != SupportLang::Python {
        return None;
    }
    let mut imports = Vec::new();
    for node in &index.import_nodes {
        let local = |node: &Node<'_>| {
            node.ancestors()
                .any(|outer| matches!(&*outer.kind(), "function_definition" | "class_definition"))
        };
        match &*node.kind() {
            "import_statement" | "aliased_import" | "import_from_statement" if local(node) => {}
            "import_statement" => {
                for child in node.field_children("name") {
                    if child.kind() == "dotted_name" {
                        let module = child.text().into_owned();
                        if !module.contains('.') {
                            imports.push(Import {
                                name: module.clone(),
                                module,
                                binding: Binding::Alias,
                            });
                        }
                    }
                }
            }
            "aliased_import" => {
                let (Some(module), Some(alias)) = (node.field("name"), node.field("alias")) else {
                    continue;
                };
                if node
                    .parent()
                    .is_some_and(|p| p.kind() == "import_statement")
                {
                    imports.push(Import {
                        module: module.text().into_owned(),
                        name: alias.text().into_owned(),
                        binding: Binding::Alias,
                    });
                }
            }
            "import_from_statement" => {
                let Some(module) = node.field("module_name") else {
                    continue;
                };
                let members = node
                    .field_children("name")
                    .filter(|name| name.kind() == "dotted_name");
                for member in members {
                    imports.push(Import {
                        module: module.text().into_owned(),
                        name: member.text().into_owned(),
                        binding: Binding::Member,
                    });
                }
            }
            _ => {}
        }
    }
    Some(imports)
}

/// The names of the pack that the file does not bind to their module.
pub(super) fn unbound_names<'p>(pack: &'p Pack, imports: Option<&[Import]>) -> Vec<Unbound<'p>> {
    let Some(imports) = imports else {
        return Vec::new();
    };
    let names = |names: &'p BTreeMap<String, String>, binding: fn() -> Binding| {
        names
            .iter()
            .filter(move |(name, module)| {
                !imports.iter().any(|import| {
                    import.binding == binding()
                        && import.module == **module
                        && import.name == **name
                })
            })
            .map(move |(name, module)| Unbound {
                name,
                module,
                binding: binding(),
            })
    };
    names(&pack.aliases, || Binding::Alias)
        .chain(names(&pack.members, || Binding::Member))
        .collect()
}

pub(super) struct FixContext<'p, 's> {
    pub(super) parsed: &'p Parsed<'s>,
    pub(super) import_offset: OnceCell<Option<usize>>,
    /// The compiled bundled rules on this file.
    pub(super) bundled: OnceCell<RefCell<Session<'p>>>,
    /// The compiled rules of the project on this file.
    pub(super) project: OnceCell<RefCell<Session<'p>>>,
}

impl<'p> FixContext<'p, '_> {
    /// The edit that the `fix` of `rule` makes for `matched`. ast-grep makes it when the rule has
    /// no compiled form, and in a file with a syntax error, where the two trees differ.
    fn template_edit(
        &self,
        rule: &Rule,
        matched: &NodeMatch<'_, StrDoc<SupportLang>>,
        pack: &'p Pack,
    ) -> Option<Replacement> {
        let view = self.parsed.view().filter(|view| view.error_count() == 0);
        let Some((document, view)) = rule.compiled.zip(view) else {
            let edit = matched.make_edit(&rule.config.matcher, rule.config.fixer.first()?);
            return Some(Replacement {
                range: edit.position..edit.position + edit.deleted_length,
                text: String::from_utf8(edit.inserted_text).ok()?,
            });
        };
        let node = self.parsed.python_node(matched)?.index();
        let start = |linter: &'p Linter| RefCell::new(linter.session(view, self.parsed.src));
        let session = match pack.linter.as_deref() {
            Some(linter) => self.project.get_or_init(|| start(linter)),
            None => (self.bundled).get_or_init(|| start(xpd_rules::bundled_linter())),
        };
        let mut session = session.borrow_mut();
        let found = session.find(document, node)?;
        let edit = session.fix(&found)?;
        Some(Replacement {
            range: range_of(&edit),
            text: text_of(&edit).to_owned(),
        })
    }

    pub(super) fn build(
        &self,
        rule: &Rule,
        matched: &NodeMatch<'_, StrDoc<SupportLang>>,
        pack: &'p Pack,
        unbound: &[Unbound<'_>],
        level: Applicability,
    ) -> Option<FileFix> {
        let mut consent = consent_of(pack, &rule.id);
        let mut replacements = if let Some(spec) = rule.structural_fix {
            crate::rewrite::build_fix(
                spec,
                matched,
                self.parsed.python_node(matched),
                self.parsed.src,
                self.parsed.index(),
            )?
        } else if let Some(spec) = &rule.rewrite {
            if matches!(spec, RewriteSpec::ImportMove(_)) {
                consent = Consent::Safe(SafeDeletion::RepeatedImport);
            }
            crate::rewrite::algebra::build_rewrite(spec, self.parsed.python_node(matched)?)?
        } else {
            let Replacement { mut range, text } = self.template_edit(rule, matched, pack)?;
            if self.parsed.src[range.clone()] == text {
                return None;
            }
            if rule.id.package() == "xpd"
                && rule.id.name() == "unused-suppression"
                && text.is_empty()
            {
                range = expand_standalone_line_deletion(self.parsed.src, range);
            }
            if let Some(dedup) = dedup_import_item_fix(matched, &text, self.parsed.src) {
                consent = Consent::Safe(SafeDeletion::RepeatedImport);
                dedup
            } else {
                vec![Replacement { range, text }]
            }
        };
        replacements.sort_by_key(|r| (r.range.start, r.range.end));
        let before = replacements.first()?.range.start;
        let written = |name: &Unbound<'_>| {
            replacements
                .iter()
                .any(|r| name.written_in(r.text.as_bytes()))
        };
        let in_import_module = is_import_module_node(matched);
        if !in_import_module
            && unbound.iter().any(|name| {
                !rule
                    .fix_imports
                    .iter()
                    .any(|requested| name.name == requested)
                    && written(name)
                    && !name.written_in(matched.text().as_bytes())
            })
        {
            return None;
        }
        let mut imports = Imports::default();
        for requested in &rule.fix_imports {
            let (binding, module) = if let Some(module) = pack.members.get(requested) {
                (Binding::Member, module)
            } else {
                (Binding::Alias, pack.aliases.get(requested)?)
            };
            let name = Unbound {
                name: requested,
                module,
                binding,
            };
            if !written(&name) {
                continue;
            }
            let root = matched.root();
            if requires_import(self.parsed.index(), &name, before)? {
                imports.offset = (*self
                    .import_offset
                    .get_or_init(|| module_import_insertion_offset(root, self.parsed.src)))?;
                if imports.offset > before {
                    return None;
                }
                let statement = name.import_statement();
                imports.statements.insert(requested.clone(), statement);
            }
        }
        let edits = replacements.into_iter().map(Into::into);
        let draft = Draft::new(level, edits).with_imports(imports);
        self.parsed.checked_fix(draft, consent)
    }
}

fn expand_standalone_line_deletion(
    src: &str,
    range: std::ops::Range<usize>,
) -> std::ops::Range<usize> {
    let line_start = src[..range.start].rfind('\n').map_or(0, |pos| pos + 1);
    if !src[line_start..range.start]
        .bytes()
        .all(|b| b == b' ' || b == b'\t')
    {
        return range;
    }
    let after = &src[range.end..];
    let trailing_end = if after.starts_with("\r\n") {
        range.end + 2
    } else if after.starts_with('\n') {
        range.end + 1
    } else if after.trim_matches([' ', '\t']).is_empty() {
        src.len()
    } else {
        return range;
    };
    line_start..trailing_end
}

fn dedup_import_item_fix(
    matched: &Node<'_>,
    replacement: &str,
    src: &str,
) -> Option<Vec<Replacement>> {
    if !replacement
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_')
    {
        return None;
    }
    let dotted = if matched.kind() == "dotted_name" {
        matched.clone()
    } else if matched.kind() == "identifier" {
        matched.parent().filter(|p| p.kind() == "dotted_name")?
    } else {
        return None;
    };
    let stmt = dotted
        .parent()
        .filter(|p| p.kind() == "import_from_statement")?;
    if stmt
        .field("module_name")
        .is_some_and(|m| m.range() == dotted.range())
    {
        return None;
    }
    let module_name = stmt.field("module_name")?.text().into_owned();
    let mut already_imported = stmt
        .field_children("name")
        .any(|n| n.range() != dotted.range() && n.text() == replacement);
    if !already_imported && let Some(parent) = stmt.parent() {
        already_imported = parent.named_children().any(|sibling| {
            sibling.kind() == "import_from_statement"
                && sibling.range() != stmt.range()
                && sibling
                    .field("module_name")
                    .is_some_and(|m| m.text() == module_name)
                && sibling
                    .field_children("name")
                    .any(|n| n.text() == replacement)
        });
    }
    if !already_imported {
        return None;
    }
    let kept: Vec<String> = stmt
        .field_children("name")
        .filter(|n| n.range() != dotted.range())
        .map(|n| n.text().into_owned())
        .collect();
    let range = stmt.range();
    let line_start = src[..range.start].rfind('\n').map_or(0, |pos| pos + 1);
    if kept.is_empty() {
        let mut end = range.end;
        if let Some(rest) = src.get(end..) {
            if let Some(nl) = rest.find('\n') {
                let tail = &rest[..nl];
                if tail.trim().is_empty() || tail.trim_start().starts_with('#') {
                    end += nl + 1;
                }
            } else if rest.trim().is_empty() || rest.trim_start().starts_with('#') {
                end = src.len();
            }
        }
        return Some(vec![Replacement {
            range: line_start..end,
            text: String::new(),
        }]);
    }
    Some(vec![Replacement {
        range,
        text: format!("from {module_name} import {}", kept.join(", ")),
    }])
}

fn is_import_module_node(node: &Node<'_>) -> bool {
    if matches!(
        node.kind().as_ref(),
        "import_statement" | "import_from_statement"
    ) {
        return true;
    }
    let Some(parent) = node.parent() else {
        return false;
    };
    if parent.kind() == "import_from_statement"
        && parent
            .field("module_name")
            .is_some_and(|m| m.range() == node.range())
    {
        return true;
    }
    if parent.kind() == "import_statement"
        || (parent.kind() == "aliased_import"
            && parent.parent().is_some_and(|gp| {
                matches!(
                    gp.kind().as_ref(),
                    "import_statement" | "import_from_statement"
                )
            }))
    {
        return true;
    }
    false
}

fn is_non_variable_occurrence(node: &Node<'_>) -> bool {
    if let Some(parent) = node.parent() {
        let kind = parent.kind();
        if kind == "attribute"
            && parent
                .field("attribute")
                .is_some_and(|attr| attr.range() == node.range())
        {
            return true;
        }
        if kind == "keyword_argument"
            && parent
                .field("name")
                .is_some_and(|kw| kw.range() == node.range())
        {
            return true;
        }
    }
    node.ancestors().any(|anc| {
        anc.kind() == "import_from_statement"
            && anc
                .field("module_name")
                .is_some_and(|m| m.range().contains(&node.range().start))
    })
}

/// Reuse a direct module import that precedes the fix and is the only binding of the name.
/// Otherwise insert an import only when the name is unused throughout the file.
fn requires_import(index: &FileIndex<'_>, name: &Unbound<'_>, before: usize) -> Option<bool> {
    let expected = match name.binding {
        Binding::Alias => name.module.to_owned(),
        Binding::Member => format!("{}.{}", name.module, name.name),
    };
    let mut imported = false;
    let mut seen_same_import = false;
    let mut seen = false;
    for node in index.occurrences(name.name) {
        if is_non_variable_occurrence(node) {
            continue;
        }
        seen = true;
        if !crate::names::is_bound(node) && !crate::names::is_parameter_name(node) {
            continue;
        }
        let import = node.ancestors().find(|parent| {
            matches!(
                &*parent.kind(),
                "import_statement" | "import_from_statement"
            )
        });
        if import.is_none() || crate::names::import_binding(node).as_deref() != Some(&expected) {
            return None;
        }
        if import.is_some_and(|stmt| {
            stmt.range().end <= before && stmt.parent().is_some_and(|p| p.kind() == "module")
        }) {
            imported = true;
        } else {
            seen_same_import = true;
        }
    }
    if imported {
        Some(false)
    } else if (!seen || seen_same_import) && !index.wildcard {
        Some(true)
    } else {
        None
    }
}

impl Unbound<'_> {
    /// Whether `text` uses the name: an alias as the start of a dotted name, such as `pd.col`,
    /// and a member as a whole name that is not an attribute or keyword label, such as
    /// `assert_allclose(`.
    fn written_in(&self, text: &[u8]) -> bool {
        let part_of_name = |byte: &u8| byte.is_ascii_alphanumeric() || *byte == b'_';
        let name = self.name.as_bytes();
        text.windows(name.len()).enumerate().any(|(i, window)| {
            let before = i.checked_sub(1).map(|i| &text[i]);
            let after_idx = i + name.len();
            let after = text.get(after_idx);
            window == name
                && !before.is_some_and(|byte| part_of_name(byte) || *byte == b'.')
                && match self.binding {
                    Binding::Alias => after == Some(&b'.'),
                    Binding::Member => {
                        if after.is_some_and(part_of_name) {
                            return false;
                        }
                        let rest = &text[after_idx..];
                        let trimmed = rest
                            .iter()
                            .position(|b| !b.is_ascii_whitespace())
                            .map_or(&[][..], |p| &rest[p..]);
                        !trimmed.starts_with(b"=") || trimmed.starts_with(b"==")
                    }
                }
        })
    }
}
