//! Edits of one call that leave the rest of it as it is written.

use ruff_diagnostics::Edit;
use xpd_python::{PyNode, SynField, SynKind};

use crate::edit::{delete, insert, line_indent, line_start, replace};

/// A call with its arguments. Each method returns one edit, or `None` when the call does not have
/// the shape for it, so a fixer can pick the edits that it needs and apply them together.
#[derive(Debug, Clone)]
pub struct CallEditor<'t> {
    call: PyNode<'t>,
    list: PyNode<'t>,
    items: Vec<PyNode<'t>>,
    positional: usize,
}

/// The call that `node` is, or whose callee, argument or keyword value it is.
pub fn call_around(node: PyNode<'_>) -> Option<PyNode<'_>> {
    let is_call = |node: &PyNode<'_>| node.kind() == SynKind::Call;
    if is_call(&node) {
        return Some(node);
    }
    if node.kind() == SynKind::ExpressionStatement
        && let Some(call) = node.named_children().next().filter(is_call)
    {
        return Some(call);
    }
    let parent = node.parent()?;
    let arguments = match parent.kind() {
        SynKind::Call if node.is_field(SynField::Function) => return Some(parent),
        SynKind::ArgumentList => parent,
        SynKind::KeywordArgument => parent.parent()?,
        _ => return None,
    };
    (arguments.kind() == SynKind::ArgumentList)
        .then(|| arguments.parent())?
        .filter(is_call)
}

fn is_keyword(argument: PyNode<'_>, name: &str) -> bool {
    argument.kind() == SynKind::KeywordArgument
        && (argument.field(SynField::Name)).is_some_and(|key| key.text() == name)
}

/// The byte after the first comma of `text` that is not in a comment.
fn after_comma(text: &str) -> Option<usize> {
    let mut start = 0;
    for line in text.split_inclusive('\n') {
        let code = line.split('#').next().unwrap_or_default();
        if let Some(comma) = code.find(',') {
            return Some(start + comma + 1);
        }
        start += line.len();
    }
    None
}

impl<'t> CallEditor<'t> {
    /// `None` when `call` is no call, or its only argument is a generator without parentheses.
    pub fn new(call: PyNode<'t>) -> Option<Self> {
        if call.kind() != SynKind::Call {
            return None;
        }
        let list = call.field(SynField::Arguments)?;
        if list.kind() != SynKind::ArgumentList {
            return None;
        }
        let items: Vec<_> = list
            .named_children()
            .filter(|item| item.kind() != SynKind::Comment)
            .collect();
        let positional = items
            .iter()
            .take_while(|item| {
                !matches!(
                    item.kind(),
                    SynKind::KeywordArgument | SynKind::ListSplat | SynKind::DictionarySplat
                )
            })
            .count();
        Some(Self {
            call,
            list,
            items,
            positional,
        })
    }

    /// The editor of [`call_around`] `node`.
    pub fn around(node: PyNode<'t>) -> Option<Self> {
        Self::new(call_around(node)?)
    }

    pub fn call(&self) -> PyNode<'t> {
        self.call
    }

    /// What the call calls.
    pub fn callee(&self) -> Option<PyNode<'t>> {
        self.call.field(SynField::Function)
    }

    /// The object whose method the call calls.
    pub fn receiver(&self) -> Option<PyNode<'t>> {
        let callee = self.callee()?;
        (callee.kind() == SynKind::Attribute)
            .then(|| callee.field(SynField::Object))
            .flatten()
    }

    /// Every argument in order.
    pub fn arguments(&self) -> &[PyNode<'t>] {
        &self.items
    }

    /// The arguments before the first keyword and the first `*` or `**`.
    pub fn positional(&self) -> &[PyNode<'t>] {
        &self.items[..self.positional]
    }

    /// The argument `name=value` as a whole.
    pub fn keyword(&self, name: &str) -> Option<PyNode<'t>> {
        (self.items.iter().copied()).find(|item| is_keyword(*item, name))
    }

    /// The value of the keyword `name`.
    pub fn value(&self, name: &str) -> Option<PyNode<'t>> {
        self.keyword(name)?.field(SynField::Value)
    }

    fn unpacked(&self) -> Option<PyNode<'t>> {
        (self.items.iter().copied()).find(|item| item.kind() == SynKind::DictionarySplat)
    }

    /// Whether the call passes `**options`, which can hold any keyword.
    pub fn unpacks_keywords(&self) -> bool {
        self.unpacked().is_some()
    }

    fn source(&self) -> &'t str {
        self.call.source()
    }

    /// The byte of the closing parenthesis.
    fn close(&self) -> Option<usize> {
        let close = self.list.range().end.checked_sub(1)?;
        self.source()[close..].starts_with(')').then_some(close)
    }

    fn is_multiline(&self) -> bool {
        self.list.text().contains('\n')
    }

    /// Calls `name` instead. A method keeps its receiver unless `name` has a dot.
    pub fn rename(&self, name: &str) -> Option<Edit> {
        let callee = self.callee()?;
        let target = if callee.kind() == SynKind::Attribute && !name.contains('.') {
            callee.field(SynField::Attribute)?
        } else {
            callee
        };
        (target.text() != name).then(|| replace(target.range(), name))
    }

    pub fn rename_keyword(&self, old: &str, new: &str) -> Option<Edit> {
        let key = self.keyword(old)?.field(SynField::Name)?;
        self.keyword(new)
            .is_none()
            .then(|| replace(key.range(), new))
    }

    /// Passes the positional argument at `index` by the keyword `name`.
    pub fn name_positional(&self, index: usize, name: &str) -> Option<Edit> {
        let argument = self.positional().get(index)?;
        self.keyword(name)
            .is_none()
            .then(|| insert(argument.range().start, format!("{name}=")))
    }

    /// Gives the keyword `name`, which the call passes already, another value.
    pub fn set_value(&self, name: &str, value: &str) -> Option<Edit> {
        let old = self.value(name)?;
        (old.text() != value).then(|| replace(old.range(), value))
    }

    /// Adds `name=value` at the end. `None` when the call passes `name` already or may do so.
    pub fn add_keyword(&self, name: &str, value: &str) -> Option<Edit> {
        if self.unpacks_keywords() || self.keyword(name).is_some() {
            return None;
        }
        self.append(&format!("{name}={value}"))
    }

    /// Gives the keyword `name` the value `value`, adding it at the end when the call does not pass
    /// it yet.
    pub fn upsert_keyword(&self, name: &str, value: &str) -> Option<Edit> {
        if self.keyword(name).is_some() {
            self.set_value(name, value)
        } else {
            self.add_keyword(name, value)
        }
    }

    /// [`CallEditor::add_keyword`] that puts the keyword before `**options`, for when somebody has
    /// decided that `options` does not hold it.
    pub fn add_keyword_before_unpacked(&self, name: &str, value: &str) -> Option<Edit> {
        let Some(unpacked) = self.unpacked() else {
            return self.add_keyword(name, value);
        };
        if self.keyword(name).is_some() {
            return None;
        }
        let at = unpacked.range().start;
        let source = self.source();
        let starts_line = source[line_start(source, at)..at].trim().is_empty();
        let gap = if starts_line {
            format!("\n{}", line_indent(source, at))
        } else {
            " ".to_owned()
        };
        Some(insert(at, format!("{name}={value},{gap}")))
    }

    /// Adds each `name=value` at the end, on lines of their own when the arguments have several.
    pub fn add_keywords(&self, keywords: &[(String, String)]) -> Option<Edit> {
        let gap = match self.items.last() {
            Some(last) if self.is_multiline() && keywords.len() > 1 => {
                format!("\n{}", line_indent(self.source(), last.range().start))
            }
            _ => " ".to_owned(),
        };
        let written: Vec<String> = (keywords.iter())
            .map(|(name, value)| format!("{name}={value}"))
            .collect();
        self.append(&written.join(&format!(",{gap}")))
    }

    /// Adds `value` before the argument at `index`, or after the last positional argument.
    pub fn insert_positional(&self, index: usize, value: &str) -> Option<Edit> {
        if index >= self.items.len() {
            return self.append(value);
        }
        let positional = self
            .items
            .iter()
            .take_while(|item| {
                !matches!(
                    item.kind(),
                    SynKind::KeywordArgument | SynKind::DictionarySplat
                )
            })
            .count();
        let before = self.items[index.min(positional)];
        Some(insert(before.range().start, format!("{value}, ")))
    }

    /// Adds `argument` at the end. It keeps comments and a trailing comma.
    pub fn append(&self, argument: &str) -> Option<Edit> {
        let close = self.close()?;
        let source = self.source();
        let Some(last) = self.items.last() else {
            let open = self.list.range().start + 1;
            return (!source[open..close].contains('#')).then(|| replace(open..close, argument));
        };
        let end = last.range().end;
        let comma = after_comma(&source[end..close]).map(|comma| end + comma);
        let gap = if self.is_multiline() {
            format!("\n{}", line_indent(source, last.range().start))
        } else {
            " ".to_owned()
        };
        Some(match comma {
            Some(comma) => insert(comma, format!("{gap}{argument},")),
            None => insert(end, format!(",{gap}{argument}")),
        })
    }

    /// Takes the arguments from `first` to `last` out with their commas. `None` when that would
    /// lose a comment.
    pub fn remove(&self, first: usize, last: usize) -> Option<Edit> {
        let source = self.source();
        let close = self.close()?;
        let start = self.items.get(first)?.range().start;
        let end = self.items.get(last)?.range().end;
        let keeps_comments = |edit: Edit| {
            let range = crate::edit::range_of(&edit);
            (!source[range].contains('#')).then_some(edit)
        };
        if first == 0 && last + 1 == self.items.len() {
            return keeps_comments(delete(self.list.range().start + 1..close));
        }
        if let Some(next) = self.items.get(last + 1) {
            return keeps_comments(delete(start..next.range().start));
        }
        let before = self.items[first - 1].range().end;
        if source[before..end].contains('#') {
            return None;
        }
        let comma = before + source[before..start].find(',')?;
        let trailing = source[end..close]
            .find(',')
            .filter(|comma| !source[end..end + comma].contains('#'))
            .map(|comma| end + comma + 1);
        let keeps_comma = self.is_multiline() && source[end..close].contains(',');
        Some(delete(
            comma + usize::from(keeps_comma)..trailing.unwrap_or(end),
        ))
    }

    /// Takes the keyword `name` out.
    pub fn remove_keyword(&self, name: &str) -> Option<Edit> {
        let index = (self.items.iter()).position(|item| is_keyword(*item, name))?;
        self.remove(index, index)
    }

    /// Takes every keyword in `names` out of the call. `None` when it passes none of them, or when
    /// removing one would lose a comment.
    pub fn remove_keywords(&self, names: &[&str]) -> Option<Vec<Edit>> {
        let removed: Vec<usize> = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, item)| {
                item.kind() == SynKind::KeywordArgument
                    && item
                        .field(SynField::Name)
                        .is_some_and(|name| names.contains(&name.text()))
            })
            .map(|(index, _)| index)
            .collect();
        let edits: Option<Vec<Edit>> = removed
            .chunk_by(|left, right| left + 1 == *right)
            .map(|run| self.remove(run[0], run[run.len() - 1]))
            .collect();
        edits.filter(|edits| !edits.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::splice;
    use xpd_python::SyntaxView;

    fn edited(source: &str, edit: impl Fn(&CallEditor<'_>) -> Option<Edit>) -> Option<String> {
        let view = SyntaxView::parse(source);
        let call = (view.root(source).dfs()).find(|node| node.kind() == SynKind::Call)?;
        let edit = edit(&CallEditor::new(call)?)?;
        Some(splice(source, [&edit]))
    }

    #[test]
    fn a_keyword_joins_the_arguments_in_their_layout() {
        for (source, result) in [
            ("f()", Some("f(n=1)")),
            ("f(a)", Some("f(a, n=1)")),
            ("f(a,)", Some("f(a, n=1,)")),
            (
                "f(\n    a,  # note\n)",
                Some("f(\n    a,\n    n=1,  # note\n)"),
            ),
            ("f(\n    a\n)", Some("f(\n    a,\n    n=1\n)")),
            ("f(a, n=2)", None),
            ("f(**a)", None),
            ("f(  # note\n)", None),
            ("f(a for a in b)", None),
        ] {
            let found = edited(source, |call| call.add_keyword("n", "1"));
            assert_eq!(found.as_deref(), result, "{source}");
        }
    }

    #[test]
    fn a_decided_keyword_goes_before_the_unpacked_ones() {
        let added = |source| edited(source, |call| call.add_keyword_before_unpacked("n", "1"));
        assert_eq!(added("f(a, **b)").as_deref(), Some("f(a, n=1, **b)"));
        assert_eq!(
            added("f(\n    a,\n    **b,\n)").as_deref(),
            Some("f(\n    a,\n    n=1,\n    **b,\n)")
        );
        assert_eq!(added("f(n=2, **b)"), None);
    }

    #[test]
    fn a_removed_argument_takes_its_comma_and_no_comment() {
        for (source, result) in [
            ("f(n=1)", Some("f()")),
            ("f(n=1, a=2)", Some("f(a=2)")),
            ("f(a, n=1)", Some("f(a)")),
            ("f(\n    a,\n    n=1,\n)", Some("f(\n    a,\n)")),
            ("f(a,  # note\n  n=1)", None),
            ("f(a)", None),
        ] {
            let found = edited(source, |call| call.remove_keyword("n"));
            assert_eq!(found.as_deref(), result, "{source}");
        }
    }

    #[test]
    fn a_call_is_found_from_each_of_its_parts() {
        let source = "a.b(c, d=e)\n";
        let view = SyntaxView::parse(source);
        for node in view.root(source).dfs().filter(|node| node.is_named()) {
            let found = call_around(node).is_some();
            let expected =
                !matches!(node.text(), "a" | "b" | "(c, d=e)") && node.kind() != SynKind::Module;
            assert_eq!(found, expected, "{node:?}");
        }
    }

    #[test]
    fn a_method_keeps_its_receiver() {
        let renamed = |name: &str| edited("a.b(c)", |call| call.rename(name));
        assert_eq!(renamed("d").as_deref(), Some("a.d(c)"));
        assert_eq!(renamed("np.d").as_deref(), Some("np.d(c)"));
        assert_eq!(renamed("b"), None);
        assert_eq!(
            edited("a.b(c)", |call| call.name_positional(0, "x")).as_deref(),
            Some("a.b(x=c)")
        );
        assert_eq!(
            edited("a.b(x=c)", |call| call.rename_keyword("x", "y")).as_deref(),
            Some("a.b(y=c)")
        );
        assert_eq!(
            edited("a.b(x=c)", |call| call.insert_positional(0, "d")).as_deref(),
            Some("a.b(d, x=c)")
        );
    }
}
