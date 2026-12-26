//! Renames of one name in one file.

use ruff_diagnostics::Edit;
use xpd_python::PyNode;
use xpd_python::authoring::{fresh_name, references_to};

use crate::edit::replace;

/// Every read and binding of a name in a file. Attributes and keywords with the same name stay.
#[derive(Debug, Clone)]
pub struct Rename<'t> {
    references: Vec<PyNode<'t>>,
}

impl<'t> Rename<'t> {
    pub fn everywhere(node: PyNode<'t>, name: &str) -> Self {
        Self {
            references: references_to(node, name).collect(),
        }
    }

    /// Only the references below `scope`.
    pub fn within(scope: PyNode<'t>, name: &str) -> Self {
        let mut all = Self::everywhere(scope, name);
        all.references.retain(|node| scope.holds(*node));
        all
    }

    pub fn references(&self) -> &[PyNode<'t>] {
        &self.references
    }

    /// Writes `new` for each reference. `None` when there is none, or the file uses `new` already.
    pub fn to(&self, new: &str) -> Option<Vec<Edit>> {
        let first = self.references.first()?;
        (fresh_name(*first, new) == new).then(|| self.to_existing(new))
    }

    /// [`Rename::to`] for a `new` that the file may use already for the same thing.
    pub fn to_existing(&self, new: &str) -> Vec<Edit> {
        (self.references.iter())
            .map(|node| replace(node.range(), new))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::splice;
    use xpd_python::{SynKind, SyntaxView};

    #[test]
    fn a_rename_leaves_labels_alone_and_takes_no_used_name() {
        let source = "x = 1\ny = f(x=x).x\ndef g():\n    return x\n";
        let view = SyntaxView::parse(source);
        let root = view.root(source);
        let rename = Rename::everywhere(root, "x");
        assert_eq!(
            splice(source, &rename.to("z").unwrap()),
            "z = 1\ny = f(x=z).x\ndef g():\n    return z\n"
        );
        assert_eq!(rename.to("y"), None);
        assert_eq!(rename.to_existing("y").len(), 3);
        let body = root
            .dfs()
            .find(|node| node.kind() == SynKind::Block)
            .unwrap();
        assert_eq!(Rename::within(body, "x").references().len(), 1);
    }
}
