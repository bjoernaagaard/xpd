//! What code that writes Python asks about a file: free names, reads of a name, where an import
//! goes, and how the file is formatted.

use ruff_python_ast::{Expr, Stmt};
use ruff_python_codegen::{Generator, Stylist};
use ruff_python_parser::{ParseError, parse_module};

use crate::query::{imports_of, is_bound, is_docstring, is_label, is_parameter_name};
use crate::syntax_view::{PyNode, SynField, SynKind};

fn identifiers<'t>(node: PyNode<'t>, name: &str) -> impl Iterator<Item = PyNode<'t>> {
    (node.root().dfs())
        .filter(move |node| node.kind() == SynKind::Identifier && node.text() == name)
}

/// Every identifier `name` in the file of `node`, except an attribute or a keyword with that name.
pub fn references_to<'t>(node: PyNode<'t>, name: &str) -> impl Iterator<Item = PyNode<'t>> {
    identifiers(node, name).filter(|node| !is_label(*node))
}

/// `base`, or `base_2`, `base_3` and so on when the file of `node` uses it already.
pub fn fresh_name(node: PyNode<'_>, base: &str) -> String {
    let mut name = base.to_owned();
    let mut number = 1;
    while identifiers(node, &name).next().is_some() {
        number += 1;
        name = format!("{base}_{number}");
    }
    name
}

/// What an import makes a name stand for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportTarget<'a> {
    /// `import module`, or `import module as name`.
    Module { module: &'a str, name: &'a str },
    /// `from module import name`.
    Member { module: &'a str, name: &'a str },
}

impl<'a> ImportTarget<'a> {
    /// The name that the import binds.
    pub fn name(self) -> &'a str {
        match self {
            Self::Module { name, .. } | Self::Member { name, .. } => name,
        }
    }

    pub fn statement(self) -> String {
        match self {
            Self::Module { module, name } if module == name => format!("import {module}"),
            Self::Module { module, name } => format!("import {module} as {name}"),
            Self::Member { module, name } => format!("from {module} import {name}"),
        }
    }

    fn qualified(self) -> String {
        match self {
            Self::Module { module, .. } => module.to_owned(),
            Self::Member { module, name } => format!("{module}.{name}"),
        }
    }
}

/// How code at one place can use an [`ImportTarget`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportPlan {
    /// An import above the code binds the name already.
    Bound,
    /// Nothing else has the name, so the file can import it at this offset.
    Insert(usize),
    /// The name stands for something else somewhere in the file, or may do so.
    Blocked,
}

fn import_around(name: PyNode<'_>) -> Option<PyNode<'_>> {
    name.ancestors().find(|around| {
        matches!(
            around.kind(),
            SynKind::ImportStatement | SynKind::ImportFromStatement
        )
    })
}

/// Decides how code at the byte `before` can use `target`. A name with a second meaning anywhere
/// in the file blocks the import, and so does an import of `*`.
pub fn plan_import(node: PyNode<'_>, target: ImportTarget<'_>, before: usize) -> ImportPlan {
    let qualified = target.qualified();
    let (mut used, mut imported, mut bound) = (false, false, false);
    for name in references_to(node, target.name()) {
        let statement = import_around(name);
        let in_module_path = statement
            .and_then(|statement| statement.field(SynField::ModuleName))
            .is_some_and(|module| module.holds(name));
        if in_module_path {
            continue;
        }
        used = true;
        if !is_bound(name) && !is_parameter_name(name) {
            continue;
        }
        let same = statement.filter(|statement| {
            (imports_of(*statement).iter())
                .any(|(name, module)| *name == target.name() && *module == qualified)
        });
        let Some(statement) = same else {
            return ImportPlan::Blocked;
        };
        let at_top = (statement.parent()).is_some_and(|parent| parent.kind() == SynKind::Module);
        if at_top && statement.range().end <= before {
            bound = true;
        } else {
            imported = true;
        }
    }
    if bound {
        return ImportPlan::Bound;
    }
    let mut nodes = node.root().dfs();
    if used && !imported || nodes.any(|node| node.kind() == SynKind::WildcardImport) {
        return ImportPlan::Blocked;
    }
    match import_block_end(node) {
        Some(offset) if offset <= before => ImportPlan::Insert(offset),
        _ => ImportPlan::Blocked,
    }
}

/// The offset after the line that holds `at`. `None` when code follows on that line.
fn line_after(source: &str, at: usize) -> Option<usize> {
    let end = source[at..]
        .find('\n')
        .map_or(source.len(), |found| at + found);
    let rest = source[at..end].trim_start();
    (rest.is_empty() || rest.starts_with('#')).then(|| (end + 1).min(source.len()))
}

/// Where a new import of the file goes: after its import block, or after the shebang, the encoding
/// comment, the docstring and the imports from `__future__`. `None` when one of these shares its
/// line with other code.
pub fn import_block_end(node: PyNode<'_>) -> Option<usize> {
    let source = node.source();
    let mut preamble = if source.starts_with('\u{feff}') { 3 } else { 0 };
    let mut imports = None;
    let mut only_comments = true;
    for child in node.root().children() {
        let end = child.range().end;
        match child.kind() {
            SynKind::Comment => {
                let text = child.text();
                if only_comments && (text.starts_with("#!") || text.contains("coding")) {
                    preamble = line_after(source, end).unwrap_or(preamble);
                }
            }
            SynKind::ExpressionStatement if only_comments && is_docstring(child) => {
                preamble = line_after(source, end)?;
                only_comments = false;
            }
            SynKind::FutureImportStatement => {
                preamble = line_after(source, end)?;
                only_comments = false;
            }
            SynKind::ImportStatement | SynKind::ImportFromStatement => {
                only_comments = false;
                match line_after(source, end) {
                    Some(end) => imports = Some(end),
                    None => break,
                }
            }
            _ => break,
        }
    }
    Some(imports.unwrap_or(preamble))
}

/// How a file is indented, quoted and split into lines, for code that does not come from the file.
/// Copy what the file has already by its bytes instead, so that its comments and layout stay.
pub struct Style<'a>(Stylist<'a>);

impl<'a> Style<'a> {
    /// `None` when `source` is not valid Python.
    pub fn of(source: &'a str) -> Option<Self> {
        let parsed = parse_module(source).ok()?;
        Some(Self(Stylist::from_tokens(parsed.tokens(), source)))
    }

    pub fn indentation(&self) -> &str {
        self.0.indentation().as_str()
    }

    pub fn line_ending(&self) -> &'static str {
        self.0.line_ending().as_str()
    }

    pub fn expression(&self, expression: &Expr) -> String {
        Generator::from(&self.0).expr(expression)
    }

    pub fn statement(&self, statement: &Stmt) -> String {
        Generator::from(&self.0).stmt(statement)
    }

    /// The statements of `code` with the indentation and the line ending of the file.
    pub fn restyle(&self, code: &str) -> Result<String, ParseError> {
        let parsed = parse_module(code)?;
        let statements: Vec<String> = (parsed.suite().iter())
            .map(|statement| self.statement(statement))
            .collect();
        Ok(statements.join(self.line_ending()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SyntaxView;

    const NP: ImportTarget<'_> = ImportTarget::Module {
        module: "numpy",
        name: "np",
    };

    fn on<T>(source: &str, ask: impl Fn(PyNode<'_>) -> T) -> T {
        let view = SyntaxView::parse(source);
        ask(view.root(source))
    }

    fn planned(source: &str, target: ImportTarget<'_>) -> ImportPlan {
        on(source, |root| plan_import(root, target, source.len()))
    }

    #[test]
    fn a_fresh_name_skips_the_names_in_use() {
        for (source, name) in [
            ("x = 1\n", "mask"),
            ("x = mask\n", "mask_2"),
            ("a.mask_2 = mask\n", "mask_3"),
        ] {
            assert_eq!(on(source, |root| fresh_name(root, "mask")), name);
        }
    }

    #[test]
    fn a_reference_is_no_attribute_and_no_keyword() {
        let starts: Vec<_> = on("x = f(x=x.x)\n", |root| {
            references_to(root, "x")
                .map(|node| node.range().start)
                .collect()
        });
        assert_eq!(starts, [0, 8]);
    }

    #[test]
    fn an_import_is_planned_once_and_never_over_another_meaning() {
        for (source, plan) in [
            ("import numpy as np\nx = 1\n", ImportPlan::Bound),
            ("import os\nx = 1\n", ImportPlan::Insert(10)),
            (
                "import os\ndef f():\n    import numpy as np\n",
                ImportPlan::Insert(10),
            ),
            ("np = 1\n", ImportPlan::Blocked),
            ("def f(np): ...\n", ImportPlan::Blocked),
            ("np.sum(x)\n", ImportPlan::Blocked),
            ("import jax.numpy as np\n", ImportPlan::Blocked),
            ("from numpy import *\n", ImportPlan::Blocked),
        ] {
            assert_eq!(planned(source, NP), plan, "{source}");
        }
        let member = ImportTarget::Member {
            module: "numpy.testing",
            name: "testing",
        };
        let source = "from numpy.testing import a\n";
        assert_eq!(planned(source, member), ImportPlan::Insert(28));
        assert_eq!(member.statement(), "from numpy.testing import testing");
    }

    #[test]
    fn an_import_goes_after_the_preamble() {
        for (source, offset) in [
            ("", Some(0)),
            ("#!/bin/python\n# note\nx = 1\n", Some(14)),
            ("'''doc'''\nx = 1\n", Some(10)),
            (
                "from __future__ import annotations\nimport os  # note\nx = 1\n",
                Some(53),
            ),
            ("'''doc'''; x = 1\n", None),
            ("import a; x = 1\n", Some(0)),
        ] {
            assert_eq!(on(source, import_block_end), offset, "{source}");
        }
    }

    #[test]
    fn new_code_takes_the_style_of_the_file() {
        let style = Style::of("if a:\n  b = 'c'\n").unwrap();
        assert_eq!(style.indentation(), "  ");
        let restyled = style.restyle("if x:\n    y = \"z\"").unwrap();
        assert_eq!(restyled, "if x:\n  y = \"z\"");
        assert!(Style::of("def").is_none());
    }
}
