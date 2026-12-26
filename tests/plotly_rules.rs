//! Behavioral regression tests for plotly rule fixes, plans, and FIG/PX/GO binding equivalence.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

use serde_json::Value;
use tempfile::TempDir;

fn xpd(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_xpd"))
        .current_dir(root)
        .env("XPD_NO_CACHE", "1")
        .env_remove("VIRTUAL_ENV")
        .args(args)
        .output()
        .expect("run xpd")
}

fn check_json(root: &Path, args: &[&str]) -> Value {
    let out = xpd(root, args);
    assert!(
        matches!(out.status.code(), Some(0 | 1)),
        "xpd failed: status={:?}\nstderr={}\nstdout={}",
        out.status,
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(&out.stdout)
    );
    serde_json::from_slice(&out.stdout).expect("parse xpd json")
}

#[test]
fn mercator_choropleth_fix_uses_equal_area_eckert4_and_clears() {
    let dir = TempDir::new().expect("tempdir");
    let root = dir.path();
    let sample = root.join("maps.py");
    fs::write(
        &sample,
        "import plotly.express as px\n\
         a = px.choropleth(df, locations=\"iso\", color=\"v\", projection=\"mercator\")\n\
         b = px.choropleth(df, locations=\"iso\", color=\"v\", projection=\"equirectangular\")\n",
    )
    .expect("write maps.py");

    let _ = check_json(
        root,
        &[
            "check",
            "maps.py",
            "--rule",
            "plotly/mercator-choropleth",
            "--fix",
            "--unsafe-fixes",
            "--format",
            "json",
        ],
    );
    let fixed = fs::read_to_string(&sample).expect("read maps.py");
    assert!(
        !fixed.contains("natural earth"),
        "must not write compromise projection: {fixed}"
    );
    assert_eq!(
        fixed.matches("projection=\"eckert4\"").count(),
        2,
        "{fixed}"
    );

    let recheck = check_json(
        root,
        &[
            "check",
            "maps.py",
            "--rule",
            "plotly/mercator-choropleth",
            "--format",
            "json",
        ],
    );
    assert!(
        recheck["issues"].as_array().expect("issues").is_empty(),
        "recheck should be clean: {recheck}"
    );

    let omitted = root.join("omitted.py");
    fs::write(
        &omitted,
        "import plotly.express as px\n\
         fig = px.choropleth(df, locations=\"iso\", color=\"v\")\n",
    )
    .expect("write omitted.py");
    let _ = check_json(
        root,
        &[
            "check",
            "omitted.py",
            "--rule",
            "plotly/mercator-choropleth",
            "--fix",
            "--unsafe-fixes",
            "--format",
            "json",
        ],
    );
    let fixed_omitted = fs::read_to_string(&omitted).expect("read omitted.py");
    assert!(
        fixed_omitted.contains("projection=\"eckert4\""),
        "omitted projection should receive eckert4: {fixed_omitted}"
    );
    let recheck_omitted = check_json(
        root,
        &[
            "check",
            "omitted.py",
            "--rule",
            "plotly/mercator-choropleth",
            "--format",
            "json",
        ],
    );
    assert!(
        recheck_omitted["issues"]
            .as_array()
            .expect("issues")
            .is_empty(),
        "omitted recheck should be clean: {recheck_omitted}"
    );
}

#[test]
fn animation_frame_go_frames_and_3d_do_not_drop_frames_or_overwrite_color() {
    let dir = TempDir::new().expect("tempdir");
    let root = dir.path();
    let go_src = "import plotly.graph_objects as go\n\
                  built = go.Figure(data=first, frames=steps)\n\
                  later = go.Figure(data=first)\n\
                  later.frames = steps\n\
                  updated = go.Figure(data=first)\n\
                  updated.update(frames=steps)\n";
    let go_file = root.join("go_frames.py");
    fs::write(&go_file, go_src).expect("write go_frames.py");

    let _ = check_json(
        root,
        &[
            "check",
            "go_frames.py",
            "--rule",
            "plotly/animation-frame",
            "--fix",
            "--unsafe-fixes",
            "--format",
            "json",
        ],
    );
    assert_eq!(
        fs::read_to_string(&go_file).expect("read go_frames.py"),
        go_src,
        "unsafe fixes must not drop figure frames"
    );

    let go_plans = check_json(
        root,
        &[
            "check",
            "go_frames.py",
            "--rule",
            "plotly/animation-frame",
            "--plan",
            "--format",
            "json",
        ],
    );
    let plans = go_plans["plans"].as_array().expect("plans array");
    assert_eq!(plans.len(), 3, "{go_plans}");
    for plan in plans {
        assert_eq!(plan["kind"], "replace-node", "{plan}");
        assert_eq!(
            plan["evidence"]["node_kind"], "expression_statement",
            "{plan}"
        );
        assert!(
            plan["evidence"]["example"]
                .as_str()
                .expect("example")
                .contains("make_subplots"),
            "{plan}"
        );
        assert_eq!(
            plan["holes"].as_array().expect("holes")[0]["kind"],
            "python-stmt",
            "{plan}"
        );
        assert!(
            plan["candidates"]
                .as_array()
                .expect("candidates")
                .is_empty(),
            "{plan}"
        );
    }

    let px_file = root.join("px_3d.py");
    fs::write(
        &px_file,
        "import plotly.express as px\n\
         fig = px.scatter_3d(gap, x=\"a\", y=\"b\", z=\"c\", color=\"k\", animation_frame=\"year\")\n",
    )
    .expect("write px_3d.py");
    let px_plans = check_json(
        root,
        &[
            "check",
            "px_3d.py",
            "--rule",
            "plotly/animation-frame",
            "--plan",
            "--format",
            "json",
        ],
    );
    let px_list = px_plans["plans"].as_array().expect("px plans array");
    assert_eq!(px_list.len(), 1, "{px_plans}");
    assert_eq!(px_list[0]["kind"], "replace-node", "{px_plans}");
    assert_eq!(
        px_list[0]["evidence"]["node_kind"], "expression_statement",
        "{px_plans}"
    );
    assert!(
        px_list[0]["evidence"]["example"]
            .as_str()
            .expect("example")
            .contains("make_subplots"),
        "{px_plans}"
    );
    assert_eq!(
        px_list[0]["holes"].as_array().expect("holes")[0]["kind"],
        "python-stmt",
        "{px_plans}"
    );
    assert!(
        px_list[0]["candidates"]
            .as_array()
            .expect("candidates")
            .is_empty(),
        "{px_plans}"
    );
    assert!(
        px_list[0]["holes"]
            .as_array()
            .expect("holes")
            .iter()
            .all(|h| h["name"] != "color"),
        "must not offer a color slot that overwrites color='k': {px_plans}"
    );
}

#[test]
fn box_plot_ink_message_matches_unsafe_fix() {
    let dir = TempDir::new().expect("tempdir");
    let root = dir.path();
    let sample = root.join("boxes.py");
    fs::write(
        &sample,
        "import plotly.graph_objects as go\n\
         fig = go.Figure(go.Box(y=values))\n",
    )
    .expect("write boxes.py");

    let report = check_json(
        root,
        &[
            "check",
            "boxes.py",
            "--rule",
            "plotly/box-plot-ink",
            "--format",
            "json",
        ],
    );
    let issues = report["issues"].as_array().expect("issues");
    assert_eq!(issues.len(), 1, "{report}");
    let message = issues[0]["message"].as_str().expect("message");
    assert!(
        !message.contains("No automatic fix is offered"),
        "message must not contradict unsafe fix: {message}"
    );
    assert!(
        message.contains("unsafe fix"),
        "message should describe the unsafe fix: {message}"
    );

    let _ = check_json(
        root,
        &[
            "check",
            "boxes.py",
            "--rule",
            "plotly/box-plot-ink",
            "--fix",
            "--unsafe-fixes",
            "--format",
            "json",
        ],
    );
    let fixed = fs::read_to_string(&sample).expect("read boxes.py");
    assert!(fixed.contains("boxpoints=False"), "{fixed}");
}

#[test]
fn folded_plotly_utilities_preserve_positive_and_negative_bindings() {
    let dir = TempDir::new().expect("tempdir");
    let root = dir.path();

    let pie_file = root.join("pie_bindings.py");
    fs::write(
        &pie_file,
        r#"import plotly.express as px
import plotly.graph_objects as go
import plotly.io as pio
pio.templates.default = "simple_white"
class Fake:
    Figure = staticmethod(lambda *a, **k: Fake())
    Pie = staticmethod(lambda *a, **k: None)
    def scatter(self, *a, **k): return self
    def add_trace(self, *a, **k): pass
    def add_traces(self, *a, **k): pass
def shadowed_go():
    go = Fake()
    go.Figure([go.Pie(values=[1, 2]), go.Pie(values=[2, 1])])
def shadowed_px_origin():
    px = Fake()
    fig = px.scatter(x=[1], y=[1])
    fig.add_trace(go.Pie(values=[1, 2]))
    fig.add_trace(go.Pie(values=[2, 1]))
def proven_and_unknown(unknown, typed: go.Figure):
    unknown.add_trace(go.Pie(values=[1, 2]))
    unknown.add_trace(go.Pie(values=[2, 1]))
    typed.add_trace(go.Pie(values=[1, 2]))
    typed.add_trace(go.Pie(values=[2, 1]))
"#,
    )
    .expect("write pie_bindings.py");
    let pie_report = check_json(
        root,
        &[
            "check",
            "pie_bindings.py",
            "--rule",
            "plotly/pie-chart",
            "--format",
            "json",
        ],
    );
    let pie_issues = pie_report["issues"].as_array().expect("pie issues");
    let pie_lines: Vec<(u64, bool)> = pie_issues
        .iter()
        .map(|i| {
            (
                i["line"].as_u64().expect("line"),
                i["message"]
                    .as_str()
                    .expect("message")
                    .starts_with("This pie is one of several"),
            )
        })
        .collect();
    assert_eq!(
        pie_lines,
        [
            (17, false),
            (18, false),
            (20, false),
            (21, false),
            (22, true),
            (23, true),
        ],
        "shadowed go must be skipped, shadowed px and unknown fig must use fallback, typed fig must report several-pies: {pie_report}"
    );

    let helpers_file = root.join("helpers_bindings.py");
    fs::write(
        &helpers_file,
        r#"import pandas as pd
import plotly.express as px
import plotly.graph_objects as go
import plotly.graph_objects as g2
import plotly.io as pio
pio.templates.default = "simple_white"
class Fake:
    def imshow(self, *a, **k): return self
    def bar(self, *a, **k): return self
    def update_layout(self, *a, **k): return self
    def update_xaxes(self, *a, **k): return self
    def update_traces(self, *a, **k): return self
    defaults = type("D", (), {})()
    templates = type("T", (), {})()
class ProjectData:
    area = [1, 2]
    rain = [3, 4]
    pop_total = [10, 20]
def positive(fig: go.Figure):
    df = pd.DataFrame({"area": [1, 2], "rain": [3, 4], "pop_total": [10, 20]})
    fig.update_layout(coloraxis_colorscale="Jet")
    fig.update_xaxes(tickangle=-90)
    fig.update_traces(line_shape="spline")
    go.Figure(go.Bar(x=["a", "b"], y=[1, 2]))
    go.Scatter(x=df.area, y=df.rain, mode="markers", marker=dict(size=df.pop_total))
def negative(unknown):
    px = Fake()
    pio = Fake()
    proj = ProjectData()
    f = px.imshow([[0, 1]])
    f.update_layout(coloraxis_colorscale="Jet")
    px.defaults.color_continuous_scale = "Jet"
    px.bar(x=[1], y=[2]).update_xaxes(tickangle=-90)
    pio.templates.default = "seaborn"
    unknown.update_layout(coloraxis_colorscale="Jet")
    unknown.update_xaxes(tickangle=-90)
    go.Figure(g2.Bar(x=["a", "b"], y=[1, 2]))
    go.Scatter(x=proj.area, y=proj.rain, mode="markers", marker=dict(size=proj.pop_total))
"#,
    )
    .expect("write helpers_bindings.py");
    let helpers_report = check_json(
        root,
        &[
            "check",
            "helpers_bindings.py",
            "--rule",
            "plotly",
            "--format",
            "json",
        ],
    );
    let hits: Vec<(u64, &str)> = helpers_report["issues"]
        .as_array()
        .expect("helper issues")
        .iter()
        .map(|i| {
            (
                i["line"].as_u64().expect("line"),
                i["rule"].as_str().expect("rule"),
            )
        })
        .collect();
    assert_eq!(
        hits,
        [
            (21, "rainbow-colorscale"),
            (22, "rotated-tick-labels"),
            (23, "spline-line"),
            (24, "table-for-small-data"),
            (25, "marker-size-diameter"),
        ],
        "only proven positive bindings should report: {helpers_report}"
    );
}
