//! The `rewrite` of a rule file: edits that a rule describes in YAML instead of in a template.

mod call;
mod import;
mod rng;

use ruff_diagnostics::Edit;
use serde::Deserialize;
use xpd_python::authoring::fresh_name;
use xpd_python::{PyNode, SynKind};

pub use call::{ArgUpsert, CallEditSpec, KwargInsert, PositionalToKwarg};
pub use import::ImportMoveSpec;
pub use rng::{LegacyRandom, RngChoice, RngMigrateSpec, RngSource};

use crate::build::{CallEditor, StmtEditor};
use crate::edit::replace;

/// Gives the matched expression a name in a statement of its own.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HoistBindingSpec {
    pub base_name: String,
}

impl HoistBindingSpec {
    pub fn edits(&self, matched: PyNode<'_>) -> Option<Vec<Edit>> {
        let around = StmtEditor::around(matched)?;
        let holds_value = matches!(
            around.statement().kind(),
            SynKind::ExpressionStatement | SynKind::ReturnStatement
        );
        if !holds_value {
            return None;
        }
        let name = fresh_name(matched, &self.base_name);
        around.hoist(matched, &name).map(Vec::from)
    }
}

/// Writes `template` over the matched node, or over the value of the keyword `kwarg` of its call.
/// `{expr}` in the template is the old text.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArgWrapSpec {
    pub template: String,
    #[serde(default)]
    pub kwarg: Option<String>,
}

impl ArgWrapSpec {
    pub fn edits(&self, matched: PyNode<'_>) -> Option<Vec<Edit>> {
        if !self.template.contains("{expr}") {
            return None;
        }
        let target = match &self.kwarg {
            Some(name) => CallEditor::around(matched)?.value(name)?,
            None => matched,
        };
        let wrapped = self.template.replace("{expr}", target.text());
        (wrapped != target.text()).then(|| vec![replace(target.range(), wrapped)])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::splice;
    use ruff_text_size::Ranged;
    use xpd_python::SyntaxView;

    /// `source` after the edits that `rewrite` makes for its first node of `kind`.
    pub(super) fn rewritten(
        source: &str,
        kind: SynKind,
        rewrite: impl Fn(PyNode<'_>) -> Option<Vec<Edit>>,
    ) -> Option<String> {
        let view = SyntaxView::parse(source);
        let node = view.root(source).dfs().find(|node| node.kind() == kind)?;
        let mut edits = rewrite(node)?;
        edits.sort_by_key(|edit| (edit.start(), edit.end()));
        assert!(!crate::edit::overlap(&edits), "{edits:?}");
        Some(splice(source, &edits))
    }

    #[test]
    fn a_hoisted_value_gets_a_free_name() {
        let hoist = |source| {
            let spec = HoistBindingSpec {
                base_name: "data".to_owned(),
            };
            rewritten(source, SynKind::Call, |call| {
                spec.edits(
                    call.dfs()
                        .skip(1)
                        .find(|node| node.kind() == SynKind::Call)?,
                )
            })
        };
        assert_eq!(
            hoist("def f(data):\n    return g(h(data))\n").unwrap(),
            "def f(data):\n    data_2 = h(data)\n    return g(data_2)\n"
        );
        for source in [
            "if g(h(x)):\n    pass\n",
            "y = g(lambda x: h(x))\n",
            "y = g(h(i) for i in x)\n",
        ] {
            assert_eq!(hoist(source), None, "{source}");
        }
    }

    #[test]
    fn a_wrapped_value_keeps_its_text() {
        let wrap = |kwarg: Option<&str>| {
            let spec = ArgWrapSpec {
                template: "list({expr})".to_owned(),
                kwarg: kwarg.map(str::to_owned),
            };
            rewritten("f(a, by = 'b' )\n", SynKind::Call, |call| spec.edits(call))
        };
        assert_eq!(wrap(None).unwrap(), "list(f(a, by = 'b' ))\n");
        assert_eq!(wrap(Some("by")).unwrap(), "f(a, by = list('b') )\n");
        assert_eq!(wrap(Some("on")), None);
    }
}
