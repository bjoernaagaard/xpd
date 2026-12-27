//! Fixes of one file that one pass can apply together.

use std::collections::{BTreeMap, BTreeSet};

use ruff_diagnostics::{Edit, IsolationLevel};
use ruff_text_size::Ranged;

use crate::edit::{range_of, splice};
use crate::fix::FileFix;
use crate::imports::place;

/// Fixes of one file that do not disturb each other.
#[derive(Debug, Default, Clone)]
pub struct Batch<'f>(Vec<&'f FileFix>);

fn fit(first: &FileFix, second: &FileFix) -> bool {
    let shares_group = matches!(first.isolation(), IsolationLevel::Group(_))
        && first.isolation() == second.isolation();
    let hits_imports = |edit: &Edit, of: &FileFix| {
        let edit = range_of(edit);
        !of.imports().is_empty()
            && edit.start < of.imports().offset
            && of.imports().offset < edit.end
    };
    let hits = |one: &Edit, other: &Edit| {
        let (one, other) = (range_of(one), range_of(other));
        one.start < other.end && other.start < one.end || one.is_empty() && one == other
    };
    let (ours, theirs) = (first.own_edits(), second.own_edits());
    !shares_group
        && first.imports().agrees_with(second.imports())
        && !ours.iter().any(|edit| hits_imports(edit, second))
        && !theirs.iter().any(|edit| hits_imports(edit, first))
        && !(ours.iter()).any(|one| theirs.iter().any(|other| hits(one, other)))
}

impl<'f> Batch<'f> {
    /// Whether `fix` can join. Two fixes conflict when they write to the same place, when they
    /// need one name for two things, or when they are in the same isolation group.
    pub fn fits(&self, fix: &FileFix) -> bool {
        self.0.iter().all(|other| fit(other, fix))
    }

    pub fn push(&mut self, fix: &'f FileFix) {
        self.0.push(fix);
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn fixes(&self) -> &[&'f FileFix] {
        &self.0
    }

    /// Whether exactly these fixes were already checked together.
    pub fn is_checked(&self) -> bool {
        let [first, rest @ ..] = self.0.as_slice() else {
            return true;
        };
        rest.is_empty()
            || first.layer().is_some_and(|layer| {
                layer.len == self.0.len() && rest.iter().all(|fix| fix.layer() == Some(layer))
            })
    }

    /// All edits of the batch sorted by range, including shared imports inserted once.
    pub fn edits(&self, source: &str) -> Vec<Edit> {
        let mut wanted: BTreeMap<usize, BTreeSet<&str>> = BTreeMap::new();
        for imports in self.0.iter().map(|fix| fix.imports()) {
            if !imports.is_empty() {
                let lines = wanted.entry(imports.offset).or_default();
                lines.extend(imports.statements.values().map(String::as_str));
            }
        }
        let mut edits: Vec<Edit> = (wanted.into_iter())
            .flat_map(|(offset, lines)| {
                let lines: Vec<&str> = lines.into_iter().collect();
                place(source, offset, &lines)
            })
            .collect();
        edits.extend(self.0.iter().flat_map(|fix| fix.own_edits()).cloned());
        edits.sort_by_key(|edit| (edit.start(), edit.end()));
        edits
    }

    /// `source` after every fix of the batch. An import that several fixes need is added once.
    pub fn apply(&self, source: &str) -> String {
        let edits = self.edits(source);
        splice(source, &edits)
    }
}

impl<'f> FromIterator<&'f FileFix> for Batch<'f> {
    fn from_iter<T: IntoIterator<Item = &'f FileFix>>(fixes: T) -> Self {
        Self(fixes.into_iter().collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::{insert, replace};
    use crate::{Consent, Draft, FileSource, Imports};
    use xpd_wire::Applicability;

    fn fix(draft: Draft) -> FileFix {
        FileFix::new(&FileSource::text("import a\nx = 1\n"), draft, Consent::None).unwrap()
    }

    fn draft(edit: Edit) -> Draft {
        Draft::new(Applicability::Safe, [edit])
    }

    fn needs(statement: &str) -> Imports {
        Imports {
            offset: 9,
            statements: BTreeMap::from([("b".to_owned(), statement.to_owned())]),
        }
    }

    #[test]
    fn a_batch_adds_a_shared_import_once() {
        let first = fix(draft(replace(9..10, "b.y")).with_imports(needs("import b")));
        let second = fix(draft(replace(13..14, "b.z")).with_imports(needs("import b")));
        let mut batch = Batch::default();
        batch.push(&first);
        assert!(batch.fits(&second));
        batch.push(&second);
        assert_eq!(
            batch.apply("import a\nx = 1\n"),
            "import a\nimport b\nb.y = b.z\n"
        );
        let other = fix(draft(insert(12, " ")).with_imports(needs("from c import b")));
        assert!(!batch.fits(&other));
    }

    #[test]
    fn fixes_of_one_place_or_one_group_wait() {
        let first = fix(draft(insert(9, "y")).in_group(1));
        let batch: Batch<'_> = [&first].into_iter().collect();
        assert!(!batch.fits(&fix(draft(insert(9, "z")))));
        assert!(!batch.fits(&fix(draft(insert(13, "z")).in_group(1))));
        assert!(batch.fits(&fix(draft(insert(13, "z")).in_group(2))));
    }
}
