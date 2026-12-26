//! The imports that a fixer asks for.

use xpd_python::PyNode;
use xpd_python::authoring::{ImportPlan, ImportTarget, plan_import};

use crate::imports::Imports;

/// Collects the imports that the code of a fix needs at one place of a file.
#[derive(Debug, Clone)]
pub struct ImportEditor<'t> {
    file: PyNode<'t>,
    before: usize,
    imports: Imports,
}

impl<'t> ImportEditor<'t> {
    /// `node` is the first node that the fix changes.
    pub fn before(node: PyNode<'t>) -> Self {
        Self::at(node, node.range().start)
    }

    /// [`ImportEditor::before`] for a fix that starts at the byte `before`.
    pub fn at(file: PyNode<'t>, before: usize) -> Self {
        Self {
            file,
            before,
            imports: Imports::default(),
        }
    }

    /// Makes sure that the fix can use the name of `target`, and adds an import when the file has
    /// none. `None` when the name stands for something else, so the fix cannot use it.
    #[must_use = "a fix must not use a name that the file cannot import"]
    pub fn require(&mut self, target: ImportTarget<'_>) -> Option<()> {
        match plan_import(self.file, target, self.before) {
            ImportPlan::Bound => Some(()),
            ImportPlan::Insert(offset) => {
                self.imports.offset = offset;
                let name = target.name().to_owned();
                self.imports.statements.insert(name, target.statement());
                Some(())
            }
            ImportPlan::Blocked => None,
        }
    }

    pub fn finish(self) -> Imports {
        self.imports
    }
}
