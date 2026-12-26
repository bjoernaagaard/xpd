//! `op: callEdit`, which changes the callee and the arguments of a call.

use std::collections::BTreeMap;

use ruff_diagnostics::Edit;
use serde::Deserialize;
use xpd_python::{PyNode, SynField, SynKind};

use crate::build::CallEditor;
use crate::edit::replace;

/// A keyword to add.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KwargInsert {
    pub name: String,
    pub value: String,
}

/// A positional argument to pass by a keyword.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PositionalToKwarg {
    pub index: usize,
    pub name: String,
}

/// An argument that gets `value`, by its keyword or by its position, or that is added.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArgUpsert {
    pub name: String,
    pub value: String,
    #[serde(default)]
    pub positional_index: Option<usize>,
}

/// What to change in a call. In each new value, `{arg0}` is the first positional argument and
/// `{expr}` is the old value.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CallEditSpec {
    #[serde(default)]
    pub rename_call: Option<String>,
    /// Calls the receiver itself instead of its method.
    #[serde(default)]
    pub drop_method: bool,
    /// Declines the whole edit when the call passes the keyword already.
    #[serde(default)]
    pub add_kwarg: Option<KwargInsert>,
    /// Leaves out each keyword that the call passes already.
    #[serde(default)]
    pub add_kwargs: Vec<KwargInsert>,
    #[serde(default)]
    pub set_kwarg: BTreeMap<String, String>,
    #[serde(default)]
    pub set_arg: Vec<ArgUpsert>,
    #[serde(default)]
    pub replace_positional: BTreeMap<String, String>,
    /// Takes the minus off the values of these keywords.
    #[serde(default)]
    pub abs_kwarg: Vec<String>,
    #[serde(default)]
    pub rename_kwarg: BTreeMap<String, String>,
    #[serde(default)]
    pub delete_kwarg: Vec<String>,
    #[serde(default)]
    pub delete_positional: Vec<usize>,
    #[serde(default)]
    pub positional_to_kwarg: Option<PositionalToKwarg>,
}

fn filled(template: &str, positional: &[PyNode<'_>], old: Option<PyNode<'_>>) -> String {
    let mut text = template.to_owned();
    if let Some(old) = old {
        text = text.replace("{expr}", old.text());
    }
    for (index, argument) in positional.iter().enumerate() {
        text = text.replace(&format!("{{arg{index}}}"), argument.text());
    }
    text
}

fn without_minus(value: PyNode<'_>) -> Option<&str> {
    let is_negative =
        value.kind() == SynKind::UnaryOperator && value.field(SynField::Operator)?.text() == "-";
    is_negative
        .then(|| value.field(SynField::Argument))?
        .map(PyNode::text)
}

/// The edits of one call, and the keywords to add at its end.
struct Changes<'e, 't> {
    editor: &'e CallEditor<'t>,
    edits: Vec<Edit>,
    added: Vec<(String, String)>,
}

impl<'t> Changes<'_, 't> {
    fn fill(&mut self, old: PyNode<'t>, template: &str) {
        let text = filled(template, self.editor.positional(), Some(old));
        if text != old.text() {
            self.edits.push(replace(old.range(), text));
        }
    }

    fn add(&mut self, name: &str, template: &str) {
        let text = filled(template, self.editor.positional(), None);
        self.added.push((name.to_owned(), text));
    }

    fn change_callee(&mut self, spec: &CallEditSpec) {
        if spec.drop_method
            && let Some((callee, receiver)) = self.editor.callee().zip(self.editor.receiver())
        {
            self.edits.push(replace(callee.range(), receiver.text()));
        }
        let renamed = (spec.rename_call.as_ref()).and_then(|name| self.editor.rename(name));
        self.edits.extend(renamed);
    }

    fn rename_keywords(&mut self, spec: &CallEditSpec) -> Option<()> {
        for (old, new) in &spec.rename_kwarg {
            if self.editor.keyword(new).is_some() {
                return None;
            }
            self.edits.extend(self.editor.rename_keyword(old, new));
        }
        let Some(PositionalToKwarg { index, name }) = &spec.positional_to_kwarg else {
            return Some(());
        };
        let has_other_change = !spec.delete_kwarg.is_empty()
            || !spec.delete_positional.is_empty()
            || !spec.rename_kwarg.is_empty()
            || spec.rename_call.is_some();
        let named = self.editor.name_positional(*index, name);
        if named.is_none() && !has_other_change {
            return None;
        }
        self.edits.extend(named);
        Some(())
    }

    /// Takes arguments out. Neighbours go in one edit, because they share a comma.
    fn remove(&mut self, spec: &CallEditSpec) -> Option<()> {
        let is_removed = |index: usize, argument: PyNode<'_>| {
            let by_name = argument.kind() == SynKind::KeywordArgument
                && argument.field(SynField::Name).is_some_and(|name| {
                    spec.delete_kwarg
                        .iter()
                        .any(|removed| removed == name.text())
                });
            let by_position =
                index < self.editor.positional().len() && spec.delete_positional.contains(&index);
            by_name || by_position
        };
        let removed: Vec<usize> = (self.editor.arguments().iter().enumerate())
            .filter(|(index, argument)| is_removed(*index, **argument))
            .map(|(index, _)| index)
            .collect();
        for run in removed.chunk_by(|left, right| left + 1 == *right) {
            self.edits
                .push(self.editor.remove(run[0], run[run.len() - 1])?);
        }
        Some(())
    }

    fn change_values(&mut self, spec: &CallEditSpec) {
        for (name, template) in &spec.set_kwarg {
            match self.editor.value(name) {
                Some(value) => self.fill(value, template),
                None => self.add(name, template),
            }
        }
        for ArgUpsert {
            name,
            value: template,
            positional_index,
        } in &spec.set_arg
        {
            let by_position =
                || positional_index.and_then(|index| self.editor.positional().get(index).copied());
            match self.editor.value(name).or_else(by_position) {
                Some(value) => self.fill(value, template),
                None => self.add(name, template),
            }
        }
        for (index, template) in &spec.replace_positional {
            let index = index.parse::<usize>().ok();
            let argument = index.and_then(|index| self.editor.positional().get(index).copied());
            if let Some(argument) = argument {
                self.fill(argument, template);
            }
        }
        for name in &spec.abs_kwarg {
            if let Some(value) = self.editor.value(name)
                && let Some(positive) = without_minus(value)
            {
                self.edits.push(replace(value.range(), positive));
            }
        }
    }

    fn add_keywords(&mut self, spec: &CallEditSpec) -> Option<()> {
        if let Some(KwargInsert { name, value }) = &spec.add_kwarg {
            if self.editor.keyword(name).is_some() {
                return None;
            }
            self.added.push((name.clone(), value.clone()));
        }
        for KwargInsert { name, value } in &spec.add_kwargs {
            if self.editor.keyword(name).is_none() {
                self.added.push((name.clone(), value.clone()));
            }
        }
        let wants_keyword =
            spec.add_kwarg.is_some() || !spec.add_kwargs.is_empty() || !self.added.is_empty();
        if wants_keyword && self.editor.unpacks_keywords() {
            return None;
        }
        if !self.added.is_empty() {
            self.edits.push(self.editor.add_keywords(&self.added)?);
        }
        Some(())
    }
}

impl CallEditSpec {
    /// The edits of the call that `matched` is or belongs to. `None` when the call does not have
    /// the shape for one of the changes, or passes `**options`, which can hold an added keyword.
    pub fn edits(&self, matched: PyNode<'_>) -> Option<Vec<Edit>> {
        let editor = CallEditor::around(matched)?;
        let mut changes = Changes {
            editor: &editor,
            edits: Vec::new(),
            added: Vec::new(),
        };
        changes.change_callee(self);
        changes.rename_keywords(self)?;
        changes.remove(self)?;
        changes.change_values(self);
        changes.add_keywords(self)?;
        (!changes.edits.is_empty()).then_some(changes.edits)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::rewritten;
    use super::*;

    fn edited(spec: &serde_json::Value, source: &str) -> Option<String> {
        let spec: CallEditSpec = serde_json::from_value(spec.clone()).unwrap();
        rewritten(source, SynKind::Call, |call| spec.edits(call))
    }

    #[test]
    fn each_change_leaves_the_rest_of_the_call() {
        for (spec, source, expected) in [
            (
                serde_json::json!({"renameCall": "g"}),
                "a.f( x )",
                "a.g( x )",
            ),
            (serde_json::json!({"dropMethod": true}), "a.f(x)", "a(x)"),
            (
                serde_json::json!({"renameKwarg": {"a": "b"}, "deleteKwarg": ["c", "d"]}),
                "f(x, c=1, d=2, a = 3)",
                "f(x, b = 3)",
            ),
            (
                serde_json::json!({"positionalToKwarg": {"index": 1, "name": "k"}}),
                "f(x, y)",
                "f(x, k=y)",
            ),
            (
                serde_json::json!({"deletePositional": [0], "absKwarg": ["n"]}),
                "f(x, n=-1)",
                "f(n=1)",
            ),
            (
                serde_json::json!({"setKwarg": {"n": "len({arg0})"}, "replacePositional": {"0": "abs({expr})"}}),
                "f(x)",
                "f(abs(x), n=len(x))",
            ),
            (
                serde_json::json!({"setArg": [{"name": "n", "value": "{expr} + 1", "positionalIndex": 1}]}),
                "f(x, y)",
                "f(x, y + 1)",
            ),
            (
                serde_json::json!({"addKwargs": [{"name": "a", "value": "1"}, {"name": "b", "value": "2"}]}),
                "f(\n    x,\n    a=0,\n)",
                "f(\n    x,\n    a=0,\n    b=2,\n)",
            ),
        ] {
            assert_eq!(edited(&spec, source).as_deref(), Some(expected), "{source}");
        }
    }

    #[test]
    fn a_call_that_may_pass_the_keyword_is_left_alone() {
        let add = serde_json::json!({"addKwarg": {"name": "a", "value": "1"}});
        for source in ["f(a=0)", "f(**options)", "f(  # why\n)"] {
            assert_eq!(edited(&add, source), None, "{source}");
        }
        let rename = serde_json::json!({"renameKwarg": {"a": "b"}});
        assert_eq!(edited(&rename, "f(a=1, b=2)"), None);
        assert_eq!(edited(&rename, "f(c=1)"), None);
    }
}
