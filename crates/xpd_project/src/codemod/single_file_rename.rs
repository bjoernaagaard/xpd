//! Renames of a local name, which only its own file can use.

use std::ops::Range;

use anyhow::{Context, Result, bail, ensure};
use xpd_python::query::is_bound;
use xpd_python::{PyNode, SynField, SynKind};

use super::files::{ByteEdit, is_valid_python_identifier};
use super::names::{dynamic, imported_name, is_definition, label};
use super::python_workspace::edit;
use super::scopes::{
    Use, enclosing_scopes, is_bound_inside, is_scope_declaration, parameter_owner, resolve_use,
};

/// Renames what the innermost node of the module `root` at `target_range` names: a local variable,
/// a positional-only parameter, or a function or class inside a function. A string becomes the
/// literal `new_name`.
///
/// Refuses a name that other code can reach, such as a member, a module-level name or a parameter
/// that a caller can pass by its name, and a new name that would meet another variable.
pub fn apply_rename_symbol(
    root: PyNode<'_>,
    target_range: &Range<usize>,
    new_name: &str,
) -> Result<Vec<ByteEdit>> {
    let new_name = new_name.trim();
    let target = root
        .spanning(target_range)
        .last()
        .with_context(|| format!("no code spans the bytes {target_range:?}"))?;
    if target.kind() == SynKind::String {
        ensure!(
            !new_name.is_empty() && !new_name.contains('\n'),
            "invalid literal name"
        );
        return Ok(vec![edit(target, &format!("{new_name:?}"))]);
    }
    ensure!(
        is_valid_python_identifier(new_name),
        "invalid Python identifier `{new_name}`"
    );
    let name = if is_definition(target) {
        target
            .field(SynField::Name)
            .context("missing definition name")?
    } else {
        target
    };
    ensure!(
        name.kind() == SynKind::Identifier,
        "cannot rename non-identifier node `{}`",
        name.kind().name()
    );
    let old = name.text();
    ensure!(
        new_name != old,
        "new_name `{new_name}` must differ from `{old}`"
    );
    ensure!(
        !dynamic(root),
        "refusing to rename `{old}` in file with syntax errors or dynamic scope access"
    );
    let owner = owner_scope(name)?;
    let mut edits = Vec::new();
    for identifier in owner.dfs() {
        let text = identifier.text();
        if identifier.kind() != SynKind::Identifier
            || text != old && text != new_name
            || label(identifier)
            || imported_name(identifier) && !is_bound(identifier)
            || !enclosing_scopes(identifier, None).contains(&owner)
        {
            continue;
        }
        let scopes = enclosing_scopes(identifier, Some(owner));
        if text == new_name {
            ensure_no_collision(identifier, &scopes, old, new_name)?;
            continue;
        }
        ensure!(
            !is_scope_declaration(identifier),
            "`{old}` is declared global/nonlocal and cannot be renamed safely"
        );
        match resolve_use(&scopes, old, new_name) {
            Use::Shadowed => {}
            Use::AmbiguousClass => bail!("class body may read `{old}` before binding it"),
            Use::Captured => bail!(
                "renaming `{old}` to `{new_name}` would be captured by a local `{new_name}` binding"
            ),
            Use::Renamed => {
                ensure!(
                    !imported_name(identifier),
                    "refusing to rename imported binding `{old}` in single-file mode"
                );
                edits.push(edit(identifier, new_name));
            }
        }
    }
    ensure!(!edits.is_empty(), "no occurrences of `{old}` found");
    Ok(edits)
}

/// Refuses the rename when the `new_name` at `identifier`, in `scopes` below the scope of `old`,
/// would then stand for the renamed variable or hide it.
fn ensure_no_collision(
    identifier: PyNode<'_>,
    scopes: &[PyNode<'_>],
    old: &str,
    new_name: &str,
) -> Result<()> {
    if is_scope_declaration(identifier) {
        let is_nonlocal = identifier
            .parent()
            .is_some_and(|parent| parent.kind() == SynKind::NonlocalStatement);
        ensure!(
            !scopes.is_empty() && !is_nonlocal,
            "renaming `{old}` to `{new_name}` conflicts with a global/nonlocal declaration"
        );
        return Ok(());
    }
    ensure!(
        !scopes.is_empty(),
        "renaming `{old}` to `{new_name}` collides with existing `{new_name}` in the same scope"
    );
    ensure!(
        is_bound_inside(identifier, scopes, new_name),
        "renaming `{old}` to `{new_name}` would capture `{new_name}` referenced in a nested scope"
    );
    Ok(())
}

/// The function, lambda or comprehension that the binding `name` is local to.
fn owner_scope(name: PyNode<'_>) -> Result<PyNode<'_>> {
    let old = name.text();
    if let Some((owner, is_keyword)) = parameter_owner(name) {
        ensure!(
            !is_keyword,
            "refusing to rename parameter `{old}` in single-file mode: callers may pass it by keyword"
        );
        return Ok(owner);
    }
    ensure!(
        !imported_name(name),
        "refusing to rename imported binding `{old}` in single-file mode"
    );
    let parent = name.parent();
    ensure!(
        !is_scope_declaration(name)
            && parent.is_none_or(|parent| parent.kind() != SynKind::DeleteStatement),
        "refusing to rename `{old}` from a global, nonlocal, or delete statement"
    );
    ensure!(
        is_bound(name),
        "refusing to rename `{old}`: target is not a local declaration"
    );
    let is_decorated = parent
        .filter(|definition| is_definition(*definition))
        .and_then(PyNode::parent)
        .is_some_and(|around| around.kind() == SynKind::DecoratedDefinition);
    ensure!(
        !is_decorated,
        "refusing to rename decorated definition `{old}` in single-file mode"
    );
    match enclosing_scopes(name, None).first() {
        None => bail!("refusing to rename module-level symbol `{old}` in single-file mode"),
        Some(scope) if scope.kind() == SynKind::ClassDefinition => {
            bail!("refusing to rename class member `{old}` in single-file mode")
        }
        Some(scope) => Ok(*scope),
    }
}
