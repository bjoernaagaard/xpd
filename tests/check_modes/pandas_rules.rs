use super::{advisory, project, read, report, rows, xpd};

#[test]
fn removed_in_pandas_3_preserves_options_without_autofix_and_fixes_valid_cases() {
    let unfixable_src = r#"import pandas as pd

def keep(df, ts, parser, side):
    a = pd.to_datetime(df["raw"], errors="ignore")
    b = ts.between_time("08:00", "16:00", include_start=False)
    c = ts.between_time("08:00", "16:00", include_end=False)
    d = df["b"].pct_change(fill_method="ffill")
    e = pd.read_csv("a.csv", date_parser=parser)
    f = ts.resample("D", loffset="1h").sum()
    g = ts.resample("D", base=17).sum()
    h = ts.resample("D", kind="period").sum()
    i = pd.date_range("2024-01-01", periods=3, closed=side)
    j = pd.date_range("2024-01-01", periods=3, closed="left", inclusive="both")
    k = pd.date_range("2024-01-01", periods=3, closed=None, inclusive="both")
    l = pd.date_range(closed=None, start="2024-01-01", periods=3)
    return a, b, c, d, e, f, g, h, i, j, k, l
"#;
    let fixable_src = r#"import pandas as pd

def valid(df):
    a = pd.date_range("2024-01-01", periods=3, freq="D", closed=None)
    b = pd.date_range("2024-01-01", periods=3, closed="left")
    c = pd.bdate_range("2024-01-01", periods=3, closed=None)
    d = pd.to_datetime(df["raw"], infer_datetime_format=True)
    e = pd.Timestamp("2024-01-01", freq="h")
    return a, b, c, d, e
"#;
    let dir = project(
        "",
        &[("unfixable.py", unfixable_src), ("fixable.py", fixable_src)],
    );
    let root = dir.path();
    let rule = "pandas/removed-in-pandas-3";

    let unfixable = report(
        xpd(root).args([
            "check",
            "unfixable.py",
            "--rule",
            rule,
            "--fix",
            "--unsafe-fixes",
        ]),
        &[1],
    );
    assert_eq!(unfixable["fixed"], 0, "{unfixable}");
    let issues = rows(&unfixable, "issues");
    assert_eq!(issues.len(), 12, "{unfixable}");
    for issue in issues {
        advisory(issue, "replace-node");
    }
    assert_eq!(read(root, "unfixable.py"), unfixable_src);

    let fixable = report(
        xpd(root).args([
            "check",
            "fixable.py",
            "--rule",
            rule,
            "--fix",
            "--unsafe-fixes",
        ]),
        &[0],
    );
    assert_eq!(fixable["fixed"], 5, "{fixable}");
    assert!(rows(&fixable, "issues").is_empty(), "{fixable}");
    let after = read(root, "fixable.py");
    for expected in [
        r#"pd.date_range("2024-01-01", periods=3, freq="D")"#,
        r#"pd.date_range("2024-01-01", periods=3, inclusive="left")"#,
        r#"pd.bdate_range("2024-01-01", periods=3)"#,
        r#"pd.to_datetime(df["raw"])"#,
        r#"pd.Timestamp("2024-01-01")"#,
    ] {
        assert!(after.contains(expected), "missing `{expected}`:\n{after}");
    }
}

#[test]
fn removed_in_pandas_3_squeeze_rejects_unprovable_and_fixes_valid_forms() {
    let keep_src = r#"import pandas as pd

def keep(kw, flag):
    a = pd.read_csv(
        "a.csv",
        squeeze=True,
    )
    b = pd.read_csv("a.csv", squeeze=True, **kw)
    c = pd.read_csv("a.csv", squeeze=True, chunksize=100)
    d = pd.read_csv("a.csv", squeeze=flag)
    return a, b, c, d
"#;
    let fix_src = r#"import pandas as pd

def valid():
    a = pd.read_csv("a.csv", squeeze=True)
    b = pd.read_csv("a.csv", squeeze=False)
    c = pd.read_csv(squeeze=False, filepath_or_buffer="a.csv")
    d = pd.read_csv(
        "a.csv",
        squeeze=False,
    )
    e = pd.read_csv(delim_whitespace=False, filepath_or_buffer="a.csv")
    return a, b, c, d, e
"#;
    let dir = project(
        "",
        &[("squeeze_keep.py", keep_src), ("squeeze_fix.py", fix_src)],
    );
    let root = dir.path();
    let rule = "pandas/removed-in-pandas-3";

    let kept = report(
        xpd(root).args([
            "check",
            "squeeze_keep.py",
            "--rule",
            rule,
            "--fix",
            "--unsafe-fixes",
        ]),
        &[1],
    );
    assert_eq!(kept["fixed"], 0, "{kept}");
    let issues = rows(&kept, "issues");
    assert_eq!(issues.len(), 4, "{kept}");
    for issue in issues {
        advisory(issue, "replace-node");
    }
    assert_eq!(read(root, "squeeze_keep.py"), keep_src);

    let fixed = report(
        xpd(root).args([
            "check",
            "squeeze_fix.py",
            "--rule",
            rule,
            "--fix",
            "--unsafe-fixes",
        ]),
        &[0],
    );
    assert_eq!(fixed["fixed"], 5, "{fixed}");
    assert!(rows(&fixed, "issues").is_empty(), "{fixed}");
    let after = read(root, "squeeze_fix.py");
    for expected in [
        r#"a = pd.read_csv("a.csv").squeeze("columns")"#,
        r#"b = pd.read_csv("a.csv")"#,
        r#"c = pd.read_csv(filepath_or_buffer="a.csv")"#,
        r#"e = pd.read_csv(filepath_or_buffer="a.csv")"#,
    ] {
        assert!(after.contains(expected), "missing `{expected}`:\n{after}");
    }
    assert!(!after.contains("squeeze=False"), "{after}");
}

#[test]
fn stack_dropna_never_silently_drops_dropna_argument() {
    let dir = project(
        "",
        &[(
            "stack_cases.py",
            "import pandas as pd\n\ndef reshape(wide, flag):\n    a = wide.stack(dropna=True)\n    b = wide.stack(dropna=flag)\n    c = wide.stack(dropna=False)\n    d = wide.stack(future_stack=False)\n    return a, b, c, d\n",
        )],
    );
    let root = dir.path();

    let data = report(
        xpd(root).args([
            "check",
            "stack_cases.py",
            "--rule",
            "pandas/stack-dropna",
            "--fix",
            "--unsafe-fixes",
        ]),
        &[1],
    );
    assert_eq!(data["fixed"], 1, "{data}");
    let issues = rows(&data, "issues");
    assert_eq!(issues.len(), 3, "{data}");
    for issue in issues {
        advisory(issue, "replace-node");
    }
    let after = read(root, "stack_cases.py");
    for expected in [
        "wide.stack(dropna=True)",
        "wide.stack(dropna=flag)",
        "wide.stack(dropna=False)",
        "d = wide.stack()",
    ] {
        assert!(after.contains(expected), "missing `{expected}`:\n{after}");
    }
}

#[test]
fn builtin_on_column_reports_proven_non_df_frames_and_guards_dicts() {
    let dir = project(
        "",
        &[(
            "columns.py",
            r#"import pandas as pd

def proven():
    orders = pd.DataFrame({"a": [1, 2, 1]})
    return set(orders["a"]), list(orders["a"]), set(orders["a"].values)

def dict_untouched():
    orders = {"a": [1, 2, 1]}
    return set(orders["a"]), list(orders["a"])

def unproven_df(df):
    return set(df["a"]), list(df["a"])
"#,
        )],
    );
    let root = dir.path();
    let rule = "pandas/builtin-on-column";

    let data = report(
        xpd(root).args(["check", "columns.py", "--rule", rule]),
        &[0],
    );
    let issues = rows(&data, "issues");
    assert_eq!(issues.len(), 5, "{data}");
    assert_eq!(
        issues
            .iter()
            .filter(|issue| issue["line"] == 5 && issue["fix"] == "unsafe")
            .count(),
        3,
        "{data}"
    );
    assert_eq!(
        issues.iter().filter(|issue| issue["line"] == 9).count(),
        0,
        "{data}"
    );
    let line12: Vec<_> = issues.iter().filter(|issue| issue["line"] == 12).collect();
    assert_eq!(line12.len(), 2, "{data}");
    for issue in line12 {
        advisory(issue, "replace-node");
    }

    let fixed = report(
        xpd(root).args([
            "check",
            "columns.py",
            "--rule",
            rule,
            "--fix",
            "--unsafe-fixes",
        ]),
        &[0],
    );
    assert_eq!(fixed["fixed"], 3, "{fixed}");
    let after = read(root, "columns.py");
    assert!(
        after.contains(
            r#"return set(orders["a"].unique()), orders["a"].tolist(), set(orders["a"].unique())"#
        ),
        "{after}"
    );
    assert!(
        after.contains(r#"return set(df["a"]), list(df["a"])"#),
        "{after}"
    );
}

#[test]
fn matplotlib_on_frame_messages_and_pack_utils_behave_consistently() {
    let dir = project(
        "",
        &[
            (
                "setup_plot.py",
                "import pandas as pd\npd.options.plotting.backend = \"plotly\"\n",
            ),
            (
                "suppressed.py",
                r#"import pandas as pd
import setup_plot

def draw(df):
    df.plot.bar(x="a", y="b")
"#,
            ),
            (
                "reported.py",
                r#"import matplotlib.pyplot as plt
import pandas as pd
import seaborn as sns

def draw(df):
    plt.scatter(df["a"], df["b"])
    plt.hist(df["a"], bins=5)
    sns.histplot(data=df, x="a")
    df[((df["a"] > 1))]["b"] = 0
"#,
            ),
        ],
    );
    let root = dir.path();

    let suppressed = report(
        xpd(root).args([
            "check",
            "suppressed.py",
            "--rule",
            "pandas/plot-without-plotly-backend",
        ]),
        &[0],
    );
    assert!(rows(&suppressed, "issues").is_empty(), "{suppressed}");

    let mpl = report(
        xpd(root).args([
            "check",
            "reported.py",
            "--rule",
            "pandas/matplotlib-on-frame",
        ]),
        &[0],
    );
    let msgs: Vec<&str> = rows(&mpl, "issues")
        .iter()
        .filter_map(|issue| issue["message"].as_str())
        .collect();
    assert_eq!(msgs.len(), 3, "{mpl}");
    for expected in [
        r#"px.scatter(df, x="a", y="b")"#,
        r#"px.histogram(df, x="a")"#,
        "px.histogram(df, ...)",
    ] {
        assert!(
            msgs.iter().any(|msg| msg.contains(expected)),
            "missing `{expected}` in {msgs:?}"
        );
    }

    let chained = report(
        xpd(root).args([
            "check",
            "reported.py",
            "--rule",
            "pandas/chained-assignment",
            "--fix",
            "--unsafe-fixes",
        ]),
        &[0],
    );
    assert_eq!(chained["fixed"], 1, "{chained}");
    assert!(rows(&chained, "issues").is_empty(), "{chained}");
    let after = read(root, "reported.py");
    assert!(
        after.contains(r#"df.loc[((df["a"] > 1)), "b"] = 0"#),
        "{after}"
    );
}

#[test]
fn frame_writes_keep_inline_comments_and_read_new_columns_in_order() {
    let source = r#"import pandas as pd
df = pd.DataFrame({"n": [2]})
df["a"] = df["n"] * 2  # derived
df["b"] = df["a"] + 1
df["c"] = df["a"] / df["a"].sum()
"#;
    let dir = project("", &[("columns.py", source)]);
    let result = super::check(
        dir.path(),
        &[
            "columns.py",
            "--rule",
            "pandas/frame-column-write",
            "--fix",
            "--unsafe-fixes",
        ],
    );
    assert_eq!(result["fixed"], 1);
    assert!(rows(&result, "issues").is_empty());
    assert_eq!(
        read(dir.path(), "columns.py"),
        r#"import pandas as pd
df = pd.DataFrame({"n": [2]})
df = df.assign(
    a=df["n"] * 2,  # derived
    b=pd.col("a") + 1,
    c=pd.col("a") / pd.col("a").sum(),
)
"#
    );
}
