use ruff_diagnostics::Edit;
use xpd_python::query::code_children;
use xpd_python::{PyNode, SynField, SynKind};

use crate::edit::insert;

/// Adds the parameter `declaration` to a function: before `**options`, or at the end.
pub fn add_parameter(function: PyNode<'_>, declaration: &str) -> Option<Edit> {
    let parameters = function.field(SynField::Parameters)?;
    let takes_rest = |parameter: &PyNode<'_>| {
        parameter.kind() == SynKind::DictionarySplatPattern || parameter.text().starts_with("**")
    };
    if let Some(rest) = parameters.named_children().find(takes_rest) {
        return Some(insert(rest.range().start, format!("{declaration}, ")));
    }
    let close = parameters.range().end.checked_sub(1)?;
    let before = function.source()[..close].trim_end();
    let gap = if code_children(parameters).next().is_none() {
        ""
    } else if before.ends_with(',') {
        " "
    } else {
        ", "
    };
    Some(insert(close, format!("{gap}{declaration}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::splice;
    use xpd_python::SyntaxView;

    #[test]
    fn a_parameter_goes_before_the_rest() {
        for (source, expected) in [
            ("def f(): ...\n", "def f(rng=None): ...\n"),
            ("def f(a): ...\n", "def f(a, rng=None): ...\n"),
            ("def f(a,): ...\n", "def f(a, rng=None): ...\n"),
            ("def f(a, **b): ...\n", "def f(a, rng=None, **b): ...\n"),
            (
                "def f(a, **b: object): ...\n",
                "def f(a, rng=None, **b: object): ...\n",
            ),
        ] {
            let view = SyntaxView::parse(source);
            let function = (view.root(source).dfs())
                .find(|node| node.kind() == SynKind::FunctionDefinition)
                .unwrap();
            let edit = add_parameter(function, "rng=None").unwrap();
            assert_eq!(splice(source, &[edit]), expected);
        }
    }
}
