//! Behavioral regression tests for the pandas rule pack cleanups and defect fixes.
use std::fs;
use std::path::Path;
use std::process::Command;

use serde_json::Value;
use tempfile::TempDir;

fn run_xpd(dir: &Path, args: &[&str]) -> Value {
    let output = Command::new(env!("CARGO_BIN_EXE_xpd"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        matches!(output.status.code(), Some(0 | 1)),
        "xpd failed ({:?}): {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn removed_in_pandas_3_preserves_options_without_autofix_and_fixes_valid_cases() {
    let dir = TempDir::new().unwrap();
    let unfixable_path = dir.path().join("unfixable.py");
    let unfixable_src = concat!(
        "import pandas as pd\n\n",
        "def keep(df, ts, parser, side):\n",
        "    a = pd.to_datetime(df[\"raw\"], errors=\"ignore\")\n",
        "    b = ts.between_time(\"08:00\", \"16:00\", include_start=False)\n",
        "    c = ts.between_time(\"08:00\", \"16:00\", include_end=False)\n",
        "    d = df[\"b\"].pct_change(fill_method=\"ffill\")\n",
        "    e = pd.read_csv(\"a.csv\", date_parser=parser)\n",
        "    f = ts.resample(\"D\", loffset=\"1h\").sum()\n",
        "    g = ts.resample(\"D\", base=17).sum()\n",
        "    h = ts.resample(\"D\", kind=\"period\").sum()\n",
        "    i = pd.date_range(\"2024-01-01\", periods=3, closed=side)\n",
        "    j = pd.date_range(\"2024-01-01\", periods=3, closed=\"left\", inclusive=\"both\")\n",
        "    k = pd.date_range(\"2024-01-01\", periods=3, closed=None, inclusive=\"both\")\n",
        "    l = pd.date_range(closed=None, start=\"2024-01-01\", periods=3)\n",
        "    return a, b, c, d, e, f, g, h, i, j, k, l\n",
    );
    fs::write(&unfixable_path, unfixable_src).unwrap();

    let report = run_xpd(
        dir.path(),
        &[
            "check",
            "unfixable.py",
            "--rule",
            "pandas/removed-in-pandas-3",
            "--fix",
            "--unsafe-fixes",
            "--format",
            "json",
        ],
    );
    assert_eq!(report["fixed"].as_u64(), Some(0), "{report}");
    let issues = report["issues"].as_array().unwrap();
    assert_eq!(issues.len(), 12, "{report}");
    assert!(
        issues
            .iter()
            .all(|issue| issue["fix"].is_null() && issue["fix_plan"] == "replace-node"),
        "{report}"
    );
    assert_eq!(fs::read_to_string(&unfixable_path).unwrap(), unfixable_src);

    let fixable_path = dir.path().join("fixable.py");
    let fixable_src = concat!(
        "import pandas as pd\n\n",
        "def valid(df):\n",
        "    a = pd.date_range(\"2024-01-01\", periods=3, freq=\"D\", closed=None)\n",
        "    b = pd.date_range(\"2024-01-01\", periods=3, closed=\"left\")\n",
        "    c = pd.bdate_range(\"2024-01-01\", periods=3, closed=None)\n",
        "    d = pd.to_datetime(df[\"raw\"], infer_datetime_format=True)\n",
        "    e = pd.Timestamp(\"2024-01-01\", freq=\"h\")\n",
        "    return a, b, c, d, e\n",
    );
    fs::write(&fixable_path, fixable_src).unwrap();

    let report = run_xpd(
        dir.path(),
        &[
            "check",
            "fixable.py",
            "--rule",
            "pandas/removed-in-pandas-3",
            "--fix",
            "--unsafe-fixes",
            "--format",
            "json",
        ],
    );
    assert_eq!(report["fixed"].as_u64(), Some(5), "{report}");
    assert!(report["issues"].as_array().unwrap().is_empty(), "{report}");
    let after = fs::read_to_string(&fixable_path).unwrap();
    assert!(
        after.contains("pd.date_range(\"2024-01-01\", periods=3, freq=\"D\")"),
        "{after}"
    );
    assert!(
        after.contains("pd.date_range(\"2024-01-01\", periods=3, inclusive=\"left\")"),
        "{after}"
    );
    assert!(
        after.contains("pd.bdate_range(\"2024-01-01\", periods=3)"),
        "{after}"
    );
    assert!(after.contains("pd.to_datetime(df[\"raw\"])"), "{after}");
    assert!(after.contains("pd.Timestamp(\"2024-01-01\")"), "{after}");
}

#[test]
fn removed_in_pandas_3_squeeze_rejects_unprovable_and_fixes_valid_forms() {
    let dir = TempDir::new().unwrap();
    let keep_path = dir.path().join("squeeze_keep.py");
    let keep_src = concat!(
        "import pandas as pd\n\n",
        "def keep(kw, flag):\n",
        "    a = pd.read_csv(\n",
        "        \"a.csv\",\n",
        "        squeeze=True,\n",
        "    )\n",
        "    b = pd.read_csv(\"a.csv\", squeeze=True, **kw)\n",
        "    c = pd.read_csv(\"a.csv\", squeeze=True, chunksize=100)\n",
        "    d = pd.read_csv(\"a.csv\", squeeze=flag)\n",
        "    return a, b, c, d\n",
    );
    fs::write(&keep_path, keep_src).unwrap();

    let report = run_xpd(
        dir.path(),
        &[
            "check",
            "squeeze_keep.py",
            "--rule",
            "pandas/removed-in-pandas-3",
            "--fix",
            "--unsafe-fixes",
            "--format",
            "json",
        ],
    );
    assert_eq!(report["fixed"].as_u64(), Some(0), "{report}");
    let issues = report["issues"].as_array().unwrap();
    assert_eq!(issues.len(), 4, "{report}");
    assert!(
        issues
            .iter()
            .all(|issue| issue["fix"].is_null() && issue["fix_plan"] == "replace-node"),
        "{report}"
    );
    assert_eq!(fs::read_to_string(&keep_path).unwrap(), keep_src);

    let fix_path = dir.path().join("squeeze_fix.py");
    let fix_src = concat!(
        "import pandas as pd\n\n",
        "def valid():\n",
        "    a = pd.read_csv(\"a.csv\", squeeze=True)\n",
        "    b = pd.read_csv(\"a.csv\", squeeze=False)\n",
        "    c = pd.read_csv(squeeze=False, filepath_or_buffer=\"a.csv\")\n",
        "    d = pd.read_csv(\n",
        "        \"a.csv\",\n",
        "        squeeze=False,\n",
        "    )\n",
        "    e = pd.read_csv(delim_whitespace=False, filepath_or_buffer=\"a.csv\")\n",
        "    return a, b, c, d, e\n",
    );
    fs::write(&fix_path, fix_src).unwrap();

    let report = run_xpd(
        dir.path(),
        &[
            "check",
            "squeeze_fix.py",
            "--rule",
            "pandas/removed-in-pandas-3",
            "--fix",
            "--unsafe-fixes",
            "--format",
            "json",
        ],
    );
    assert_eq!(report["fixed"].as_u64(), Some(5), "{report}");
    assert!(report["issues"].as_array().unwrap().is_empty(), "{report}");
    let after = fs::read_to_string(&fix_path).unwrap();
    assert!(
        after.contains("a = pd.read_csv(\"a.csv\").squeeze(\"columns\")"),
        "{after}"
    );
    assert!(after.contains("b = pd.read_csv(\"a.csv\")"), "{after}");
    assert!(
        after.contains("c = pd.read_csv(filepath_or_buffer=\"a.csv\")"),
        "{after}"
    );
    assert!(
        after.contains("e = pd.read_csv(filepath_or_buffer=\"a.csv\")"),
        "{after}"
    );
    assert!(!after.contains("squeeze=False"), "{after}");
}

#[test]
fn stack_dropna_never_silently_drops_dropna_argument() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("stack_cases.py");
    let src = concat!(
        "import pandas as pd\n\n",
        "def reshape(wide, flag):\n",
        "    a = wide.stack(dropna=True)\n",
        "    b = wide.stack(dropna=flag)\n",
        "    c = wide.stack(dropna=False)\n",
        "    d = wide.stack(future_stack=False)\n",
        "    return a, b, c, d\n",
    );
    fs::write(&path, src).unwrap();

    let report = run_xpd(
        dir.path(),
        &[
            "check",
            "stack_cases.py",
            "--rule",
            "pandas/stack-dropna",
            "--fix",
            "--unsafe-fixes",
            "--format",
            "json",
        ],
    );
    assert_eq!(report["fixed"].as_u64(), Some(1), "{report}");
    let issues = report["issues"].as_array().unwrap();
    assert_eq!(issues.len(), 3, "{report}");
    assert!(
        issues
            .iter()
            .all(|issue| issue["fix"].is_null() && issue["fix_plan"] == "replace-node"),
        "{report}"
    );
    let after = fs::read_to_string(&path).unwrap();
    assert!(after.contains("wide.stack(dropna=True)"), "{after}");
    assert!(after.contains("wide.stack(dropna=flag)"), "{after}");
    assert!(after.contains("wide.stack(dropna=False)"), "{after}");
    assert!(after.contains("d = wide.stack()"), "{after}");
}

#[test]
fn builtin_on_column_reports_proven_non_df_frames_and_guards_dicts() {
    let dir = TempDir::new().unwrap();
    let path = dir.path().join("columns.py");
    let src = concat!(
        "import pandas as pd\n\n",
        "def proven():\n",
        "    orders = pd.DataFrame({\"a\": [1, 2, 1]})\n",
        "    return set(orders[\"a\"]), list(orders[\"a\"]), set(orders[\"a\"].values)\n\n",
        "def dict_untouched():\n",
        "    orders = {\"a\": [1, 2, 1]}\n",
        "    return set(orders[\"a\"]), list(orders[\"a\"])\n\n",
        "def unproven_df(df):\n",
        "    return set(df[\"a\"]), list(df[\"a\"])\n",
    );
    fs::write(&path, src).unwrap();

    let check = run_xpd(
        dir.path(),
        &[
            "check",
            "columns.py",
            "--rule",
            "pandas/builtin-on-column",
            "--format",
            "json",
        ],
    );
    let issues = check["issues"].as_array().unwrap();
    assert_eq!(issues.len(), 5, "{check}");
    assert_eq!(
        issues
            .iter()
            .filter(|issue| issue["line"] == 5 && issue["fix"] == "unsafe")
            .count(),
        3,
        "{check}"
    );
    assert_eq!(
        issues.iter().filter(|issue| issue["line"] == 9).count(),
        0,
        "{check}"
    );
    assert_eq!(
        issues
            .iter()
            .filter(|issue| issue["line"] == 12 && issue["fix_plan"] == "replace-node")
            .count(),
        2,
        "{check}"
    );

    let fixed = run_xpd(
        dir.path(),
        &[
            "check",
            "columns.py",
            "--rule",
            "pandas/builtin-on-column",
            "--fix",
            "--unsafe-fixes",
            "--format",
            "json",
        ],
    );
    assert_eq!(fixed["fixed"].as_u64(), Some(3), "{fixed}");
    let after = fs::read_to_string(&path).unwrap();
    assert!(
        after.contains(
            "return set(orders[\"a\"].unique()), orders[\"a\"].tolist(), set(orders[\"a\"].unique())"
        ),
        "{after}"
    );
    assert!(
        after.contains("return set(df[\"a\"]), list(df[\"a\"])"),
        "{after}"
    );
}

#[test]
fn matplotlib_on_frame_messages_and_pack_utils_behave_consistently() {
    let dir = TempDir::new().unwrap();
    fs::write(
        dir.path().join("setup_plot.py"),
        "import pandas as pd\npd.options.plotting.backend = \"plotly\"\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("suppressed.py"),
        concat!(
            "import pandas as pd\n",
            "import setup_plot\n\n",
            "def draw(df):\n",
            "    df.plot.bar(x=\"a\", y=\"b\")\n",
        ),
    )
    .unwrap();
    fs::write(
        dir.path().join("reported.py"),
        concat!(
            "import matplotlib.pyplot as plt\n",
            "import pandas as pd\n",
            "import seaborn as sns\n\n",
            "def draw(df):\n",
            "    plt.scatter(df[\"a\"], df[\"b\"])\n",
            "    plt.hist(df[\"a\"], bins=5)\n",
            "    sns.histplot(data=df, x=\"a\")\n",
            "    df[((df[\"a\"] > 1))][\"b\"] = 0\n",
        ),
    )
    .unwrap();

    let suppressed = run_xpd(
        dir.path(),
        &[
            "check",
            "suppressed.py",
            "--rule",
            "pandas/plot-without-plotly-backend",
            "--format",
            "json",
        ],
    );
    assert!(
        suppressed["issues"].as_array().unwrap().is_empty(),
        "{suppressed}"
    );

    let mpl = run_xpd(
        dir.path(),
        &[
            "check",
            "reported.py",
            "--rule",
            "pandas/matplotlib-on-frame",
            "--format",
            "json",
        ],
    );
    let msgs: Vec<&str> = mpl["issues"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|issue| issue["message"].as_str())
        .collect();
    assert_eq!(msgs.len(), 3, "{mpl}");
    assert!(
        msgs.iter()
            .any(|msg| msg.contains("px.scatter(df, x=\"a\", y=\"b\")")),
        "{msgs:?}"
    );
    assert!(
        msgs.iter()
            .any(|msg| msg.contains("px.histogram(df, x=\"a\")")),
        "{msgs:?}"
    );
    assert!(
        msgs.iter().any(|msg| msg.contains("px.histogram(df, ...)")),
        "{msgs:?}"
    );

    let chained = run_xpd(
        dir.path(),
        &[
            "check",
            "reported.py",
            "--rule",
            "pandas/chained-assignment",
            "--fix",
            "--unsafe-fixes",
            "--format",
            "json",
        ],
    );
    assert_eq!(chained["fixed"].as_u64(), Some(1), "{chained}");
    let after = fs::read_to_string(dir.path().join("reported.py")).unwrap();
    assert!(
        after.contains("df.loc[((df[\"a\"] > 1)), \"b\"] = 0"),
        "{after}"
    );
}
