//! What a file's facts say, asked the way a lint rule asks.

use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

use ruff_db::system::{SystemPath, TestSystem};
use xpd_facts::{
    ArrayFact, ArrayReq, Columns, DomainFact, FactsHost, FileFacts, RequiredDtype, Role, Truth,
};
use xpd_models::{Dtype, Library, Shape};

struct Asked {
    facts: FileFacts,
    text: String,
}

impl Asked {
    /// The bytes of the last `part` in the file.
    fn last(&self, part: &str) -> Range<usize> {
        let start = self.text.rfind(part).expect("the text holds the part");
        start..start + part.len()
    }

    /// The fact of the argument of the last `show(...)` in the file.
    fn shown(&self) -> DomainFact {
        self.facts.fact(&self.shown_range())
    }

    fn shown_range(&self) -> Range<usize> {
        let start = self.text.rfind("show(").expect("the text calls show") + "show(".len();
        let len = self.text[start..].find(")\n").expect("the call ends");
        start..start + len
    }
}

fn host(files: &[(&str, &str)]) -> FactsHost {
    let system = TestSystem::default();
    (system.memory_file_system())
        .write_files_all(files.iter().copied())
        .unwrap();
    FactsHost::with_system(Arc::new(system), SystemPath::new("/"))
}

fn ask(text: &str) -> Asked {
    Asked {
        facts: host(&[]).file(None, text),
        text: text.to_owned(),
    }
}

/// `text` after imports, with what its last `show(...)` gets.
fn shown(text: &str) -> DomainFact {
    ask(&format!(
        "import numpy as np\nimport pandas as pd\nimport polars as pl\n\n{text}"
    ))
    .shown()
}

fn shape(fact: &DomainFact) -> Option<(Library, Shape)> {
    let table = fact.table()?;
    table.library.zip(table.shape)
}

const FRAME: Option<(Library, Shape)> = Some((Library::Pandas, Shape::Frame));

fn array(fact: &DomainFact) -> ArrayFact {
    match fact {
        DomainFact::Array(array) => *array,
        other => panic!("{other:?}"),
    }
}

#[test]
fn every_path_to_a_read_counts() {
    for (text, found) in [
        ("df = pd.DataFrame()\nshow(df)\n", FRAME),
        (
            "if x:\n    df = pd.DataFrame()\nelse:\n    df = pd.read_csv('a')\nshow(df)\n",
            FRAME,
        ),
        (
            "if x:\n    df = pd.DataFrame()\nelse:\n    df = load()\nshow(df)\n",
            None,
        ),
        (
            "df = pd.DataFrame()\nfor _ in y:\n    df = df.dropna()\nshow(df)\n",
            FRAME,
        ),
        (
            "df = pd.DataFrame()\nfor _ in y:\n    show(df)\n    df = load(df)\n",
            None,
        ),
        (
            "a = b = pd.DataFrame()\nwhile y:\n    a, b = b, a\nshow(a)\n",
            FRAME,
        ),
    ] {
        assert_eq!(shape(&shown(text)), found, "{text}");
    }
}

#[test]
fn a_long_chain_of_names_needs_no_limit() {
    let steps = (1..300).map(|step| format!("v{step} = v{}.dropna()\n", step - 1));
    let text = format!(
        "v0 = pd.DataFrame()\n{}show(v299)\n",
        steps.collect::<String>()
    );
    assert_eq!(shape(&shown(&text)), FRAME);
}

#[test]
fn functions_that_call_each_other_settle() {
    let text = "
def even(n):
    if n == 0:
        return pd.DataFrame()
    return odd(n - 1).dropna()


def odd(n):
    return even(n - 1)


show(even(4))
";
    let fact = shown(text);
    assert_eq!(shape(&fact), FRAME, "{fact:?}");
    let endless = "def f():\n    return g()\n\n\ndef g():\n    return f()\n\n\nshow(f())\n";
    assert_eq!(shape(&shown(endless)), None);
}

#[test]
fn a_number_that_a_loop_grows_is_not_finite() {
    let grown = array(&shown("n = 1.0\nfor _ in y:\n    n = n * 2.0\nshow(n)\n"));
    assert_eq!((grown.dtype, grown.finite), (Some(Dtype::Float64), false));
}

#[test]
fn a_write_changes_what_the_columns_are() {
    let columns = |text: &str| {
        let fact = shown(text);
        fact.table().map(|table| table.columns.clone())
    };
    let named = |names: &[&str]| names.iter().map(|name| (*name).into()).collect();
    let made = "df = pd.DataFrame({'a': [1], 'b': [2]})\n";
    assert_eq!(
        columns(&format!("{made}show(df)\n")),
        Some(Columns::Exact(named(&["a", "b"])))
    );
    assert_eq!(
        columns(&format!("{made}df['c'] = 1\nshow(df)\n")),
        Some(Columns::Exact(named(&["a", "b", "c"])))
    );
    for change in [
        "change(df)",
        "other = df\nother.drop(columns='a', inplace=True)",
        "df.drop(columns='a', inplace=True)",
        "del df['a']",
    ] {
        let after = columns(&format!("{made}{change}\nshow(df)\n"));
        assert!(
            !matches!(after, Some(Columns::Exact(_))),
            "{change}: {after:?}"
        );
    }
}

#[test]
fn a_function_that_only_reads_its_argument_changes_nothing() {
    let after = |body: &str| {
        let text = format!(
            "def f(frame):\n    {body}\n\n\ndf = pd.DataFrame({{'a': [1]}})\nf(df)\nshow(df)\n"
        );
        let fact = shown(&text);
        matches!(fact.table().unwrap().columns, Columns::Exact(_))
    };
    assert!(after("return frame.sum()"));
    assert!(!after("frame['b'] = 1"));
    assert!(!after("frame.columns = ['b']"));
    assert!(!after("g(frame)"));
}

#[test]
fn only_a_frame_that_nothing_else_reaches_is_owned() {
    let owned = |text: &str| {
        let asked = ask(&format!("import pandas as pd\n\n{text}"));
        asked.facts.frame(&asked.shown_range(), Role::Owned) == Truth::Yes
    };
    assert!(owned("df = pd.read_csv('a')\nshow(df)\n"));
    assert!(owned("df = pd.read_csv('a')\ndf['b'] = 1\nshow(df)\n"));
    assert!(!owned("df = pd.read_csv('a')\nother = df\nshow(df)\n"));
    assert!(!owned("df = pd.read_csv('a')\nkeep.append(df)\nshow(df)\n"));
    assert!(!owned("df = pd.read_csv('a')\nf = lambda: df\nshow(df)\n"));
    assert!(!owned("def f(df: pd.DataFrame):\n    show(df)\n"));
}

#[test]
fn a_class_of_the_project_is_no_library_value() {
    let text = "
import pandas as pd


class Registry:
    def merge(self, other, on): ...


class Special(pd.DataFrame): ...


def use(pd: Registry, own: Special, other):
    pd.merge(other, on='k')
    own.merge(other, on='k')
    other.merge(own, on='k')
";
    let asked = ask(text);
    let foreign = |call: &str| asked.facts.calls_foreign_method(&asked.last(call));
    assert!(foreign("pd.merge(other, on='k')"));
    assert!(!foreign("own.merge(other, on='k')"));
    assert!(!foreign("other.merge(own, on='k')"));
}

#[test]
fn an_imported_function_says_what_it_returns() {
    let main = "from load import orders\n\nshow(orders())\n";
    let host = host(&[
        ("/main.py", main),
        (
            "/load.py",
            "import pandas as pd\n\n\ndef orders():\n    return pd.DataFrame({'a': [1]})\n",
        ),
    ]);
    let asked = |text: &str| Asked {
        facts: host.file(Some(Path::new("/main.py")), text),
        text: text.to_owned(),
    };
    for text in [main, &main.replace("show", "# Not saved yet.\nshow")] {
        let asked = asked(text);
        let range = asked.shown_range();
        assert_eq!(shape(&asked.facts.fact(&range)), FRAME);
        assert!(asked.facts.depends_on_other_files());
        assert_eq!(asked.facts.frame(&range, Role::Frame), Truth::Yes);
    }
}

#[test]
fn an_array_keeps_its_dtype_through_arithmetic() {
    let asked = ask(
        "import numpy as np\n\n\ndef f(a: np.ndarray):\n    x = np.asarray(a, dtype=np.float64) * 2\n    show(x)\n",
    );
    let meets = |dtype| {
        let required = ArrayReq {
            array: true,
            dtype: Some(dtype),
            ..ArrayReq::default()
        };
        asked.facts.array(&asked.shown_range(), &required, None)
    };
    assert!(meets(RequiredDtype::Float64));
    assert!(meets(RequiredDtype::Real));
    assert!(!meets(RequiredDtype::Int));
}

#[test]
fn a_join_on_a_unique_key_keeps_its_rows() {
    let keeps = |lookup: &str| {
        let asked = ask(&format!(
            "import pandas as pd\n\n\ndef f(a: pd.DataFrame, b: pd.DataFrame):\n    {lookup}\n    return a.merge(b, on='k', how='left')\n"
        ));
        (asked.facts).join_keeps_rows(&asked.last("a.merge(b, on='k', how='left')"))
    };
    assert!(keeps("b = b.drop_duplicates('k')"));
    assert!(!keeps("b = b.drop_duplicates('other')"));
    assert!(!keeps("b = b.drop_duplicates('k')\n    b['k'] = 1"));
    assert!(!keeps("pass"));
}

#[test]
fn an_explanation_follows_a_value_to_its_source() {
    let asked =
        ask("import pandas as pd\n\nraw = pd.read_csv('a')\nclean = raw.dropna()\nshow(clean)\n");
    let steps: Vec<_> = (asked.facts.explain(&asked.shown_range()).iter())
        .map(|step| (asked.text[step.range.clone()].to_owned(), shape(&step.fact)))
        .collect();
    let expected = ["clean", "raw.dropna()", "pd.read_csv('a')"];
    assert_eq!(steps, expected.map(|text| (text.to_owned(), FRAME)));
}
