use super::{SynKind, SyntaxView};

fn texts(source: &str, kind: SynKind) -> Vec<&str> {
    let view = SyntaxView::parse(source);
    assert_eq!(view.error_count(), 0, "{source}");
    (view.root(source).dfs())
        .filter(|node| node.kind() == kind)
        .map(|node| &source[node.range()])
        .collect()
}

/// `tree-sitter-python` rejects this syntax, so the tree oracle cannot compare it.
#[test]
fn new_syntax_keeps_the_nodes_after_it_in_place() {
    for definition in [
        "def f[T = int](a: T) -> T: ...",
        "def f[T: str = str, *Ts = *tuple[int], **P = [int]](): ...",
        "class C[T = dict[str, int]]: ...",
        "type A[T = int | None] = list[T]",
        "lazy import a.b as c",
        "lazy from a import b",
    ] {
        let source = format!("{definition}\nx.append(y)\n");
        assert_eq!(texts(&source, SynKind::Call), ["x.append(y)"], "{source}");
    }
    assert_eq!(
        texts("lazy import a.b as c, d\n", SynKind::DottedName),
        ["a.b", "d"]
    );
    assert_eq!(
        texts("lazy from a import b\n", SynKind::DottedName),
        ["a", "b"]
    );
}

#[test]
fn a_literal_has_one_kind_everywhere() {
    let source = "match x:\n    case 1 + 2j: ...\n    case 1 + 2.5j: ...\n";
    assert_eq!(texts(source, SynKind::Integer), ["1", "2j", "1"]);
    assert_eq!(texts(source, SynKind::Float), ["2.5j"]);
}

#[test]
fn an_open_string_keeps_its_three_quotes() {
    let source = "x = \"\"\"a";
    let view = SyntaxView::parse(source);
    let start = (view.root(source).dfs())
        .find(|node| node.kind() == SynKind::StringStart)
        .unwrap();
    assert_eq!(start.text(), "\"\"\"");
}
