//! What a file's facts say, asked the way a lint rule asks.

#[path = "facts/calls.rs"]
mod calls;
#[path = "facts/queries.rs"]
mod queries;

use std::ops::Range;
use std::path::Path;
use std::sync::{Arc, LazyLock};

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
    fn last(&self, part: &str) -> Range<usize> {
        let start = self.text.rfind(part).expect("the text holds the part");
        start..start + part.len()
    }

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
    static SHARED: LazyLock<FactsHost> = LazyLock::new(|| host(&[]));
    Asked {
        facts: SHARED.file(None, text),
        text: text.to_owned(),
    }
}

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
fn a_cached_function_returns_what_its_body_does() {
    let returned = |decorator: &str| {
        shown(&format!(
            "import functools\n\n\n{decorator}\ndef load():\n    return pd.DataFrame()\n\n\nshow(load())\n"
        ))
    };
    assert_eq!(shape(&returned("@functools.cache")), FRAME);
    assert_eq!(shape(&returned("@functools.lru_cache(maxsize=1)")), FRAME);
    assert_eq!(shape(&returned("@other")), None);
}

#[test]
fn a_number_stays_what_it_is_in_a_call() {
    let fact = shown("x = float(y)\nchange(x)\nshow(x)\n");
    assert_eq!(array(&fact).ndim, Some(0));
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
    assert!(!owned("a = df = pd.read_csv('a')\nshow(df)\n"));
    assert!(!owned("keep.append(df := pd.read_csv('a'))\nshow(df)\n"));
    assert!(owned("a = pd.read_csv('a')\ndf = a[['b']]\nshow(df)\n"));
}

#[test]
fn a_class_of_the_project_is_no_library_value() {
    let text = "
import pandas as pd


class Registry:
    def merge(self, other, on): ...


class Special(pd.DataFrame): ...


class Failure(ValueError): ...


class Open(Undefined): ...


def use(pd: Registry, own: Special, failure: Failure, open: Open, other):
    pd.merge(other, on='k')
    own.merge(other, on='k')
    other.merge(own, on='k')
    failure.merge(own)
    open.merge(own)
";
    let asked = ask(text);
    let foreign = |call: &str| {
        let receiver = call.split('.').next().unwrap();
        let start = asked.last(call).start;
        asked.facts.is_foreign(&(start..start + receiver.len()))
    };
    assert!(foreign("pd.merge(other, on='k')"));
    assert!(foreign("failure.merge(own)"));
    assert!(!foreign("open.merge(own)"));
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
fn multi_argument_numpy_ufuncs_combine_scalar_and_array_operands() {
    let scalar_f64 = ArrayReq {
        dtype: Some(RequiredDtype::Float64),
        scalar: true,
        ..ArrayReq::default()
    };
    let array_f64_1d = ArrayReq {
        array: true,
        dtype: Some(RequiredDtype::Float64),
        ndim: Some(1),
        ..ArrayReq::default()
    };
    let asked_body = |body: &str| ask(&format!("import numpy as np\n\n{body}\nshow(z)\n"));
    let check = |body: &str, req: &ArrayReq| {
        let asked = asked_body(body);
        asked.facts.array(&asked.shown_range(), req, None)
    };

    for expr in [
        "np.power(2.0, arr)",
        "np.maximum(2.0, arr)",
        "np.hypot(2.0, arr)",
        "np.logaddexp(0, arr)",
        "np.clip(2.0, arr, 5.0)",
        "np.clip(2.0, 0.0, arr)",
        "np.clip(2.0, None, arr)",
        "np.clip(2.0, a_min=arr)",
        "np.clip(2.0, max=arr)",
        "np.clip(a=arr, min=0, max=None)",
    ] {
        let asked = asked_body(&format!("arr = np.zeros(3)\nz = {expr}"));
        let range = asked.shown_range();
        assert!(
            !asked.facts.array(&range, &scalar_f64, None),
            "{expr} must not be scalar"
        );
        assert!(
            asked.facts.array(&range, &array_f64_1d, None),
            "{expr} must be 1D f64 array"
        );
    }

    for expr in [
        "np.power(2.0, 3.0)",
        "np.power(2, 3.0)",
        "np.maximum(2.0, 3)",
        "np.hypot(3.0, 4)",
        "np.logaddexp(0.0, 1)",
        "np.clip(2.0, 0.0, 5.0)",
        "np.clip(2.0, 0, None)",
        "np.clip(a=2.0, min=0.0, max=5.0)",
    ] {
        let body = format!("z = {expr}");
        assert!(check(&body, &scalar_f64), "{expr} must stay f64 scalar");
    }

    let mut nested_clip = "arr".to_owned();
    for _ in 0..25 {
        nested_clip = format!("np.clip({nested_clip}, 0.0, 1.0)");
    }
    assert!(check(
        &format!("arr = np.zeros(3)\nz = {nested_clip}"),
        &array_f64_1d
    ));

    assert!(!check("z = np.power(2.0, unknown)", &scalar_f64));
    assert!(!check("z = np.power(2.0, *pair)", &scalar_f64));
    assert!(!check("z = np.clip(2.0, 0.0, unknown)", &scalar_f64));
    assert!(!check("z = np.clip(2.0, *bounds)", &scalar_f64));

    let array_only = ArrayReq {
        array: true,
        ..ArrayReq::default()
    };
    let typed_param = ask(
        "import numpy as np\n\n\ndef f(a: np.ndarray):\n    z = np.power(2.0, a)\n    show(z)\n",
    );
    assert!(
        !typed_param
            .facts
            .array(&typed_param.shown_range(), &scalar_f64, None)
    );
    assert!(
        typed_param
            .facts
            .array(&typed_param.shown_range(), &array_only, None)
    );

    let clip_none = "arr = np.zeros(3)\nz = np.clip(arr, 0, None)";
    assert!(check(clip_none, &array_f64_1d));

    let bool_1d = ArrayReq {
        array: true,
        dtype: Some(RequiredDtype::Bool),
        ndim: Some(1),
        finite: true,
        ..ArrayReq::default()
    };
    for expr in ["np.isclose(1.0, arr)", "np.logical_and(True, arr)"] {
        let body = format!("arr = np.zeros(3)\nz = {expr}");
        assert!(check(&body, &bool_1d), "{expr} must have ndim 1");
    }

    let power_int = array(&shown("z = np.power(2, 3)\nshow(z)\n"));
    assert_eq!(
        (power_int.array, power_int.dtype, power_int.ndim),
        (false, Some(Dtype::Int), Some(0))
    );
    let hypot_int = array(&shown("z = np.hypot(3, 4)\nshow(z)\n"));
    assert_eq!(
        (hypot_int.array, hypot_int.dtype, hypot_int.ndim),
        (false, Some(Dtype::RealFloat), Some(0))
    );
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
    assert!(keeps("b = b.groupby('k').sum().reset_index()"));
    assert!(!keeps(
        "b = b.groupby('k').quantile([0.2, 0.7]).reset_index()"
    ));
    assert!(!keeps(
        "b = b.drop_duplicates('k')\n    b.drop(columns='k', **options)"
    ));
    assert!(!keeps(
        "c = b.groupby('k').sum()\n    c.index = x\n    b = c.reset_index()"
    ));
    assert!(!keeps(
        "c = b.groupby('k').sum()\n    change(c)\n    b = c.reset_index()"
    ));
}

#[test]
fn a_change_through_any_name_of_a_table_counts() {
    let keeps = |body: &str, read: &str| {
        let call = format!("a.merge({read}, on='k', how='left')");
        let asked = ask(&format!(
            "import pandas as pd\n\n\ndef f(a: pd.DataFrame, b: pd.DataFrame, c, box):\n    b = b.drop_duplicates('k')\n    {body}\n    return {call}\n"
        ));
        asked.facts.join_keeps_rows(&asked.last(&call))
    };
    for (body, read, kept) in [
        ("x = b", "x", true),
        ("x = b\n    print(b['k'])", "x", true),
        ("x = b\n    b['k'] = 1", "x", false),
        ("x = b\n    b.drop(columns='k', inplace=True)", "x", false),
        ("x = b\n    x['k'] = 1", "b", false),
        ("x = y = b", "x", true),
        ("x = y = b\n    x['k'] = 1", "b", false),
        ("x = y = b\n    b['k'] = 1", "y", false),
        ("x = y = b\n    x['k'] = 1", "y", false),
        ("x = b\n    y = b\n    x['k'] = 1", "y", false),
        ("x = b\n    y = x\n    b['k'] = 1", "y", false),
        ("x = b if c else b\n    b['k'] = 1", "x", false),
        ("x, y = b, c\n    b['k'] = 1", "x", false),
        (
            "x = b\n    def g():\n        b['k'] = 1\n    g()",
            "x",
            false,
        ),
        ("x = b\n    b = c\n    b['k'] = 1", "x", true),
        ("x = b\n    x = c\n    x['k'] = 1", "b", true),
        ("x = [b]\n    x[0]['k'] = 1", "b", false),
        ("box.table = b\n    box.change()", "b", false),
        ("if c:\n        x = b\n        x['k'] = 1", "b", false),
        ("for _ in c:\n        x = b\n        x['k'] = 1", "b", false),
    ] {
        assert_eq!(keeps(body, read), kept, "{read}\n{body}");
    }
}

#[test]
fn a_walrus_gives_one_table_two_names() {
    let keeps = |body: &str, read: &str| {
        let call = format!("a.merge({read}, on='k', how='left')");
        let asked = ask(&format!(
            "import pandas as pd\n\n\ndef f(a: pd.DataFrame, b: pd.DataFrame, c: pd.DataFrame, d):\n    {body}\n    return {call}\n"
        ));
        asked.facts.join_keeps_rows(&asked.last(&call))
    };
    let unique = "b.drop_duplicates('k')";
    for (body, read, kept) in [
        ("x = (y := {})", "x", true),
        ("x = (y := {})", "y", true),
        ("x = (y := {})\n    y['k'] = 1", "x", false),
        ("x = (y := {})\n    x['k'] = 1", "y", false),
        ("x: object = (y := {})\n    x['k'] = 1", "y", false),
        ("x = (y := (z := {}))\n    z['k'] = 1", "x", false),
        ("x = (y := (z := {}))\n    x['k'] = 1", "z", false),
        ("x = (y := (z := {}))\n    y['k'] = 1", "z", false),
        ("d.x = (y := {})\n    d.change()", "y", false),
        ("x = (y := {})\n    y = c\n    y['k'] = 1", "x", true),
        ("x = (y := {})\n    x = c\n    x['k'] = 1", "y", true),
    ] {
        let body = body.replace("{}", unique);
        assert_eq!(keeps(&body, read), kept, "{read}\n{body}");
    }
}

#[test]
fn an_array_that_changes_shape_under_another_name_keeps_no_guard() {
    let flat = |between: &str, read: &str| {
        let asked = ask(&format!(
            "import numpy as np\n\n\ndef reshape(x):\n    x.shape = (1, -1)\n\n\ndef f(a):\n    x = np.asarray(a, dtype=np.float64)\n    if x.ndim != 1:\n        return\n    {between}\n    show({read})\n"
        ));
        let required = ArrayReq {
            array: true,
            ndim: Some(1),
            ..ArrayReq::default()
        };
        (asked.facts).array(&asked.shown_range(), &required, None)
    };
    for (between, read, kept) in [
        ("y = x", "y", true),
        ("y = x\n    x.resize((2, 2))", "y", false),
        ("y = x\n    y.resize((2, 2))", "x", false),
        ("y = z = x\n    z.shape = (2, 2)", "y", false),
        ("y = [x]\n    y[0].resize((2, 2))", "x", false),
        ("reshape(x)", "x", false),
        ("print(f'{x}', -x, x[0])", "x", true),
    ] {
        assert_eq!(flat(between, read), kept, "{read}\n{between}");
    }
}

#[test]
fn a_part_of_a_shape_is_a_number_only_for_one_index() {
    let sliced = array(&shown(
        "a = np.zeros((2, 3))\npart = a.shape[:1]\nshow(part)\n",
    ));
    assert_eq!((sliced.dtype, sliced.ndim), (None, None));
    let one = array(&shown("a = np.zeros((2, 3))\nshow(a.shape[0])\n"));
    assert_eq!((one.dtype, one.ndim), (Some(Dtype::Int), Some(0)));
    let own = "class Store:\n    shape = 'ab'\n    size = 'ab'\n\n\ns = Store()\n";
    assert!(!matches!(
        shown(&format!("{own}show(s.shape[0])\n")),
        DomainFact::Array(_)
    ));
    assert!(!matches!(
        shown(&format!("{own}show(s.size)\n")),
        DomainFact::Array(_)
    ));
}

#[test]
fn a_change_inside_another_function_counts() {
    let keeps = |helper: &str, body: &str| {
        let asked = ask(&format!(
            "import pandas as pd\n\n\n{helper}\n\n\ndef f(a: pd.DataFrame, b: pd.DataFrame):\n    b = b.drop_duplicates('k')\n    {body}\n    return a.merge(b, on='k', how='left')\n"
        ));
        (asked.facts).join_keeps_rows(&asked.last("a.merge(b, on='k', how='left')"))
    };
    for (helper, body, kept) in [
        ("def g(x):\n    print(x)", "g(b)", true),
        ("def g(x):\n    print(x)", "g(x=b)", true),
        ("def g(x):\n    x['k'] = 1", "g(b)", false),
        ("def g(**x):\n    x['b']['k'] = 1", "g(b=b)", false),
        (
            "def g(x):\n    def h():\n        x['k'] = 1\n    h()",
            "g(b)",
            false,
        ),
        (
            "def g(x):\n    x.drop(columns='k', **options)",
            "g(b)",
            false,
        ),
        ("", "def h():\n        b['k'] = 1\n    h()", false),
        ("", "def h(b):\n        b['k'] = 1\n    h({})", true),
        ("", "def h():\n        print(b)\n    h()", true),
    ] {
        assert_eq!(keeps(helper, body), kept, "{helper}\n{body}");
    }
}

#[test]
fn an_object_that_the_project_keeps_is_not_owned() {
    let store = "import pandas as pd\n\nKEPT = [pd.DataFrame()]\n\n\ndef get() -> pd.DataFrame:\n    return KEPT[0]\n";
    let class = "class Store:\n    def __init__(self):\n        self.df = pd.DataFrame()\n\n    def get(self) -> pd.DataFrame:\n        return self.df\n";
    for text in [
        "import pandas as pd\nimport store\n\ndf = store.get()\nshow(df)\n".to_owned(),
        format!("import pandas as pd\n\n\n{class}\n\ns = Store()\ndf = s.get()\nshow(df)\n"),
    ] {
        let facts = host(&[("/main.py", &text), ("/store.py", store)])
            .file(Some(Path::new("/main.py")), &text);
        let asked = Asked { facts, text };
        let range = asked.shown_range();
        assert_eq!(asked.facts.frame(&range, Role::Frame), Truth::Yes);
        assert_eq!(asked.facts.frame(&range, Role::Owned), Truth::Unknown);
    }
}

#[test]
fn only_a_plain_method_gets_its_own_object_first() {
    let shown = |decorator: &str| {
        shown(&format!(
            "class Loader:\n    df: pd.DataFrame\n\n    {decorator}\n    def use(x):\n        show(x.df)\n"
        ))
    };
    assert_eq!(shape(&shown("")), FRAME);
    assert_eq!(shape(&shown("@staticmethod")), None);
}

#[test]
fn a_guard_holds_until_the_array_changes() {
    let asked = |between: &str| {
        ask(&format!(
            "import numpy as np\n\n\ndef f(a: np.ndarray):\n    if a.ndim != 1 or len(a) < 5:\n        return\n    {between}\n    show(a)\n"
        ))
    };
    for (between, ndim, guarded) in [
        ("pass", true, true),
        ("print(np.sum(a))", true, true),
        ("a[0] = 1", true, false),
        ("a.resize(0)", false, false),
        ("a.shape = (1, -1)", false, false),
        ("change(a)", true, false),
    ] {
        let asked = asked(between);
        let meets =
            |required: ArrayReq| (asked.facts).array(&asked.shown_range(), &required, Some(-3));
        let flat = ArrayReq {
            ndim: Some(1),
            ..ArrayReq::default()
        };
        assert_eq!(meets(flat), ndim, "{between}");
        let long_enough = ArrayReq {
            guarded_index: Some("-$K".to_owned()),
            ..ArrayReq::default()
        };
        assert_eq!(meets(long_enough), guarded, "{between}");
    }
}

#[test]
fn a_base_class_in_another_file_counts_as_that_file() {
    let main = "from base import Base\n\n\nclass Local(Base): ...\n\n\nx = Local()\nx.merge(y)\n";
    let host = host(&[
        ("/main.py", main),
        ("/base.py", "class Base:\n    def merge(self, other): ...\n"),
    ]);
    let facts = host.file(Some(Path::new("/main.py")), main);
    let start = main.find("x.merge").unwrap();
    assert!(facts.is_foreign(&(start..start + 1)));
    assert!(facts.depends_on_other_files());
}

#[test]
fn a_base_class_that_does_not_resolve_hides_no_later_base() {
    let base = "class Base:\n    def group(self, key):\n        return self\n";
    let host = host(&[("/base.py", base)]);
    for (bases, foreign) in [
        ("Base", true),
        ("ABC, Base", true),
        ("Generic[T], Base", true),
        ("ABC", false),
    ] {
        let text = format!(
            "from abc import ABC\nfrom typing import Generic, TypeVar\n\nfrom base import Base\n\nT = TypeVar('T')\n\n\nclass MultiAbc({bases}): ...\n\n\nx = MultiAbc()\nshow(x.group(1))\n"
        );
        let facts = host.file(Some(Path::new("/main.py")), &text);
        let asked = Asked { facts, text };
        assert_eq!(
            asked.facts.is_foreign(&asked.shown_range()),
            foreign,
            "{bases}"
        );
    }
}

#[test]
fn a_method_comes_from_the_class_that_python_would_ask() {
    let classes = "from absent import Unread, other\n\nclass A:\n    def m(self):\n        return pd.DataFrame()\n\nclass Plain(A): ...\n\nclass Other(A):\n    def m(self):\n        return pl.DataFrame()\n";
    for (class, library) in [
        ("class D(Plain): ...", Some(Library::Pandas)),
        ("class D(A, Unread): ...", Some(Library::Pandas)),
        ("class D(Plain, A): ...", Some(Library::Pandas)),
        ("class D(Other, Plain): ...", Some(Library::Polars)),
        ("class D(Plain, Other): ...", None),
        ("class D(Unread, A): ...", None),
        ("class D(A):\n    m = other", None),
    ] {
        let fact = shown(&format!("{classes}\n{class}\n\nx = D()\nshow(x.m())\n"));
        assert_eq!(shape(&fact).map(|(library, _)| library), library, "{class}");
    }
}

#[test]
fn a_method_of_a_project_class_is_found_wherever_it_is_defined() {
    let base = "class Base:\n    def group(self, key):\n        return self\n\n    def frame(self):\n        import pandas as pd\n        return pd.DataFrame()\n";
    let store = "from base import Base\n\n\nclass Store(Base):\n    def sort(self, key):\n        return self\n\n    def loop(self):\n        return self.loop()\n\n\ndef make():\n    return Store()\n";
    let package = "from store import Store, make\n";
    let host = host(&[
        ("/base.py", base),
        ("/store.py", store),
        ("/package.py", package),
    ]);
    for (setup, value, foreign) in [
        ("from store import Store\n\ns = Store()", "s.sort(1)", true),
        ("from store import Store\n\ns = Store()", "s.group(1)", true),
        (
            "from store import Store\n\ns = Store()",
            "s.group(1).sort(1).group(1)",
            true,
        ),
        (
            "from package import Store\n\ns = Store()",
            "s.sort(1)",
            true,
        ),
        ("import store\n\ns = store.Store()", "s.sort(1)", true),
        ("from package import make\n\ns = make()", "s.sort(1)", true),
        ("from store import Store\n\ns = Store()", "s.frame()", false),
        ("from store import Store\n\ns = Store()", "s.loop()", false),
        (
            "from store import Store\n\ns = Store()",
            "s.absent()",
            false,
        ),
        (
            "from absent import Store\n\ns = Store()",
            "s.sort(1)",
            false,
        ),
    ] {
        let text = format!("{setup}\nshow({value})\n");
        let facts = host.file(Some(Path::new("/main.py")), &text);
        let asked = Asked { facts, text };
        let range = asked.shown_range();
        assert_eq!(asked.facts.is_foreign(&range), foreign, "{}", asked.text);
        if foreign {
            assert!(asked.facts.depends_on_other_files());
        }
        let is_frame = asked.facts.frame(&range, Role::Frame) == Truth::Yes;
        assert_eq!(is_frame, value == "s.frame()", "{}", asked.text);
    }
}

#[test]
fn any_frame_is_one_that_the_statements_around_it_show() {
    let any = |text: &str| {
        let asked = ask(&format!(
            "import pandas as pd\n\n\ndef load():\n    return pd.DataFrame()\n\n\nclass Loader:\n    def get(self) -> pd.DataFrame:\n        return pd.DataFrame()\n\n\n{text}\nshow(df)\n"
        ));
        asked.facts.frame(&asked.shown_range(), Role::Any) == Truth::Yes
    };
    assert!(any("df = pd.DataFrame()"));
    assert!(any("df: pd.DataFrame = load()"));
    assert!(!any("df = load()"));
    assert!(!any("df = Loader().get()"));
}

#[test]
fn a_comment_inside_parentheses_changes_nothing() {
    let text =
        "import pandas as pd\n\ndf = pd.DataFrame()\nx = (\n    # Kept (as it is).\n    df\n)\n";
    let asked = ask(text);
    let start = text.find("(\n").unwrap();
    let range = start..text.trim_end().len();
    assert_eq!(shape(&asked.facts.flow(&range)), FRAME);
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

#[test]
fn a_name_with_one_assignment_leads_to_its_value() {
    for (text, value) in [
        ("x = f(1)\nshow(x)\n", Some("f(1)")),
        ("x: T = f(1)\nshow(x)\n", Some("f(1)")),
        ("(x := f(1))\nshow(x)\n", Some("f(1)")),
        ("x = 1\nx = f(1)\nshow(x)\n", Some("f(1)")),
        ("x = 1\nif y:\n    x = 2\nshow(x)\n", None),
        ("if y:\n    x = 2\nshow(x)\n", None),
        ("def g(x):\n    show(x)\n\n\ng(1)\n", None),
        ("x = 1\n\n\ndef g():\n    show(x)\n", None),
        ("for x in y:\n    show(x)\n", None),
    ] {
        let asked = ask(text);
        let found = asked.facts.assigned_value(&asked.shown_range());
        assert_eq!(found.map(|range| &text[range]), value, "{text}");
    }
}

#[test]
fn an_import_gives_an_expression_its_full_name() {
    for (text, name) in [
        (
            "import cvxpy as cp\nshow(cp.atoms.square)\n",
            Some("cvxpy.atoms.square"),
        ),
        (
            "from cvxpy import square as sq\n\n\ndef f():\n    show(sq)\n",
            Some("cvxpy.square"),
        ),
        ("import cvxpy as cp\ncp = 1\nshow(cp.square)\n", None),
        ("show(cp.square)\n", None),
    ] {
        let asked = ask(text);
        let found = asked.facts.qualified_name(&asked.shown_range());
        assert_eq!(found.as_deref(), name, "{text}");
    }
}
