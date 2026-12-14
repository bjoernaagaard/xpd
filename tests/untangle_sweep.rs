//! Frozen boundary-table acceptance tests for the xpd 11.4.0 sweep (`SPEC.md` X1, X2, X3, X5, X7,
//! X8): non-import dependency use, editable installs, a foreign `VIRTUAL_ENV`, Rust ancestor
//! edges, and project-relative MCP paths.

use std::fs;
use std::io::{BufRead as _, BufReader, Write as _};
use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::{Value, json};
use tempfile::TempDir;

const SWEEP_PYPROJECT: &str = "[project]
name = \"demo\"
version = \"0.1.0\"
dependencies = [
  \"editable-used>=0\",
  \"editable-unused>=0\",
  \"editable-nourl>=0\",
  \"cli-tool>=1\",
  \"config-tool>=1\",
  \"sampler>=1\",
  \"yaml-plugin>=1\",
  \"entry-plugin>=1\",
  \"ghost-cli>=1\",
  \"bound-cli>=1\",
  \"phrase>=1\",
]

[tool.cfgt]
strict = true
";

const SWEEP_FILES: &[(&str, &str)] = &[
    ("pkg/__init__.py", ""),
    (
        "pkg/core.py",
        "import editpkg\n\n\ndef fit(run) -> object:\n    return run(nuts_sampler=\"sampler\", note=\"a phrase here\", lib=editpkg)\n",
    ),
    (
        "mise.toml",
        "[tasks.serve]\nrun = \"cli-tool serve --port 8000\"\n\n[tasks.other]\nrun = \"bndx run\"\n",
    ),
    (
        "deploy/app.yaml",
        "storage:\n  module: yaml_plugin.storage\n",
    ),
    ("used_src/src/editpkg/__init__.py", ""),
    ("unused_src/src/otherpkg/__init__.py", ""),
];

/// Installed distributions as `(dist-info folder, file name, contents)`. `{root}` is replaced by
/// the workspace path so `direct_url.json` can point at a source tree inside it.
const SWEEP_VENV: &[(&str, &str, &str)] = &[
    (
        "editable_used-0.0.0.dist-info",
        "RECORD",
        "_editable_impl_editable_used.pth,,\n_editable_impl_editable_used.py,,\n",
    ),
    (
        "editable_used-0.0.0.dist-info",
        "direct_url.json",
        "{\"url\": \"file://{root}/used_src\", \"dir_info\": {\"editable\": true}}",
    ),
    (
        "editable_unused-0.0.0.dist-info",
        "RECORD",
        "__editable__.editable_unused-0.0.0.pth,,\n",
    ),
    (
        "editable_unused-0.0.0.dist-info",
        "direct_url.json",
        "{\"url\": \"file://{root}/unused_src\", \"dir_info\": {\"editable\": true}}",
    ),
    (
        "editable_nourl-0.0.0.dist-info",
        "RECORD",
        "_editable_impl_editable_nourl.pth,,\n_editable_impl_editable_nourl.py,,\n",
    ),
    ("cli_tool-1.0.0.dist-info", "top_level.txt", "cli_tool\n"),
    (
        "cli_tool-1.0.0.dist-info",
        "entry_points.txt",
        "[console_scripts]\ncli-tool = cli_tool.main:run\n",
    ),
    (
        "config_tool-1.0.0.dist-info",
        "top_level.txt",
        "config_tool\n",
    ),
    (
        "config_tool-1.0.0.dist-info",
        "entry_points.txt",
        "[console_scripts]\ncfgt = config_tool.cli:main\n",
    ),
    ("sampler-1.0.0.dist-info", "top_level.txt", "sampler\n"),
    (
        "yaml_plugin-1.0.0.dist-info",
        "top_level.txt",
        "yaml_plugin\n",
    ),
    (
        "entry_plugin-1.0.0.dist-info",
        "top_level.txt",
        "entry_plugin\n",
    ),
    (
        "entry_plugin-1.0.0.dist-info",
        "entry_points.txt",
        "[host.plugins]\nentry = entry_plugin.hook:register\n",
    ),
    ("ghost_cli-1.0.0.dist-info", "top_level.txt", "ghost_cli\n"),
    (
        "ghost_cli-1.0.0.dist-info",
        "entry_points.txt",
        "[console_scripts]\nghostcli = ghost_cli.main:run\n",
    ),
    ("bound_cli-1.0.0.dist-info", "top_level.txt", "bound_cli\n"),
    (
        "bound_cli-1.0.0.dist-info",
        "entry_points.txt",
        "[console_scripts]\nbnd = bound_cli.main:run\n",
    ),
    ("phrase-1.0.0.dist-info", "top_level.txt", "phrase\n"),
];

/// `pyproject.toml` lines of the dependencies that must stay flagged: `editable-unused` (6),
/// `ghost-cli` (13), `bound-cli` (14, `bndx` is not `bnd`) and `phrase` (15, a sentence is not a
/// name).
const SWEEP_EXPECTED: &[(&str, u64)] = &[
    ("pyproject.toml", 6),
    ("pyproject.toml", 13),
    ("pyproject.toml", 14),
    ("pyproject.toml", 15),
];

fn write_files(root: &Path, files: &[(&str, &str)]) {
    for &(rel, content) in files {
        let path = root.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent directories");
        }
        fs::write(&path, content).expect("write fixture file");
    }
}

fn sweep_workspace() -> TempDir {
    let dir = TempDir::new().expect("create temp workspace");
    fs::write(dir.path().join("pyproject.toml"), SWEEP_PYPROJECT).expect("write pyproject.toml");
    write_files(dir.path(), SWEEP_FILES);
    let root = dir.path().to_str().expect("utf8 workspace");
    let site = dir.path().join(".venv/lib/python3.13/site-packages");
    for &(dist_info, name, contents) in SWEEP_VENV {
        let folder = site.join(dist_info);
        fs::create_dir_all(&folder).expect("create dist-info folder");
        fs::write(folder.join(name), contents.replace("{root}", root))
            .expect("write dist-info file");
    }
    dir
}

fn run_check(root: &Path, args: &[&str], virtual_env: Option<&Path>) -> Vec<Value> {
    let mut command = Command::new(env!("CARGO_BIN_EXE_xpd"));
    command
        .current_dir(root)
        .env("XPD_NO_CACHE", "1")
        .env_remove("VIRTUAL_ENV");
    if let Some(venv) = virtual_env {
        command.env("VIRTUAL_ENV", venv);
    }
    let output = command
        .arg("check")
        .args(args)
        .args(["--rule", "untangle", "--format", "json"])
        .output()
        .expect("run xpd check");
    assert!(
        output.status.code() != Some(2),
        "xpd check failed with exit 2: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let parsed: Value = serde_json::from_slice(&output.stdout).expect("parse xpd JSON report");
    parsed["issues"]
        .as_array()
        .expect("issues array in JSON report")
        .clone()
}

fn rule_hits(issues: &[Value], rule: &str) -> Vec<(String, u64)> {
    let mut hits: Vec<(String, u64)> = issues
        .iter()
        .filter(|i| i["package"].as_str() == Some("untangle") && i["rule"].as_str() == Some(rule))
        .map(|i| {
            (
                i["file"]
                    .as_str()
                    .unwrap_or_default()
                    .replace('\\', "/")
                    .trim_start_matches("./")
                    .to_owned(),
                i["line"].as_u64().unwrap_or(0),
            )
        })
        .collect();
    hits.sort();
    hits
}

fn expected(rows: &[(&str, u64)]) -> Vec<(String, u64)> {
    rows.iter()
        .map(|&(file, line)| (file.to_owned(), line))
        .collect()
}

#[test]
fn unused_dependency_non_import_use_boundary_table() {
    let dir = sweep_workspace();
    let hits = rule_hits(&run_check(dir.path(), &["."], None), "unused-dependency");
    assert_eq!(
        hits,
        expected(SWEEP_EXPECTED),
        "unused-dependency non-import boundary table mismatch: editable-used (direct_url.json), \
         editable-nourl (skipped), cli-tool (mise.toml), config-tool ([tool.cfgt]), sampler \
         (string literal), yaml-plugin (YAML value) and entry-plugin (entry-point group) must \
         count as used; got {hits:?}"
    );
}

#[test]
fn unused_dependency_ignores_foreign_virtual_env() {
    let dir = sweep_workspace();
    let foreign = TempDir::new().expect("create foreign venv");
    fs::create_dir_all(foreign.path().join("lib/python3.13/site-packages"))
        .expect("create foreign site-packages");
    let hits = rule_hits(
        &run_check(dir.path(), &["."], Some(foreign.path())),
        "unused-dependency",
    );
    assert_eq!(
        hits,
        expected(SWEEP_EXPECTED),
        "unused-dependency foreign VIRTUAL_ENV mismatch: the project's own .venv must win over a \
         VIRTUAL_ENV that belongs to another project; got {hits:?}"
    );
}

const RUST_ANCESTOR_FILES: &[(&str, &str)] = &[
    (
        "Cargo.toml",
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    ),
    ("src/lib.rs", "mod a;\nmod b;\nmod mcp;\n"),
    (
        "src/mcp/mod.rs",
        "mod root;\nmod surfaces;\n\nconst TTL: u64 = 1;\n\npub fn f() -> u64 {\n    surfaces::g()\n}\n",
    ),
    (
        "src/mcp/surfaces.rs",
        "use super::TTL;\nuse crate::mcp::root::Policy;\n\npub fn g() -> u64 {\n    let _ = Policy;\n    TTL\n}\n",
    ),
    ("src/mcp/root.rs", "pub struct Policy;\n"),
    ("src/a.rs", "use crate::b::B;\n\npub struct A(pub B);\n"),
    (
        "src/b.rs",
        "use crate::a::A;\n\npub struct B;\n\npub fn wrap(a: A) -> A {\n    a\n}\n",
    ),
];

fn cycle_members(issues: &[Value]) -> Vec<Vec<String>> {
    let mut cycles: Vec<Vec<String>> = issues
        .iter()
        .filter(|i| i["rule"].as_str() == Some("import-cycle"))
        .map(|i| {
            let mut files: Vec<String> = std::iter::once(&i["file"])
                .chain(
                    i["related"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|r| &r["file"]),
                )
                .map(|f| {
                    f.as_str()
                        .unwrap_or_default()
                        .trim_start_matches("./")
                        .to_owned()
                })
                .collect();
            files.sort();
            files
        })
        .collect();
    cycles.sort();
    cycles
}

#[test]
fn rust_import_cycle_ancestor_boundary_table() {
    let dir = TempDir::new().expect("create temp crate");
    write_files(dir.path(), RUST_ANCESTOR_FILES);
    let cycles = cycle_members(&run_check(dir.path(), &["."], None));
    assert_eq!(
        cycles,
        vec![vec!["src/a.rs".to_owned(), "src/b.rs".to_owned()]],
        "Rust import-cycle ancestor boundary table mismatch: a child's `use super::` is not a \
         cycle, the sibling a.rs <-> b.rs cycle stays; got {cycles:?}"
    );

    fs::write(
        dir.path().join("src/mcp/root.rs"),
        "use crate::mcp::surfaces::g;\n\npub struct Policy;\n\npub fn h() -> u64 {\n    g()\n}\n",
    )
    .expect("close the sibling cycle");
    let cycles = cycle_members(&run_check(dir.path(), &["."], None));
    assert_eq!(
        cycles,
        vec![
            vec!["src/a.rs".to_owned(), "src/b.rs".to_owned()],
            vec![
                "src/mcp/root.rs".to_owned(),
                "src/mcp/surfaces.rs".to_owned()
            ],
        ],
        "Rust import-cycle ancestor boundary table mismatch: `crate::mcp::root::Policy` must \
         resolve to root.rs, so the surfaces.rs <-> root.rs sibling cycle is reported; got \
         {cycles:?}"
    );
}

fn mcp_call(root: &Path, tool_name: &str, arguments: &Value) -> Value {
    let mut child = Command::new(env!("CARGO_BIN_EXE_xpd"))
        .args(["mcp", "--root", root.to_str().expect("utf8 root")])
        .env("XPD_NO_CACHE", "1")
        .env_remove("VIRTUAL_ENV")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn xpd mcp");
    let mut stdin = child.stdin.take().expect("mcp stdin");
    let mut reader = BufReader::new(child.stdout.take().expect("mcp stdout"));
    let messages = [
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
            "protocolVersion": "2025-03-26", "capabilities": {},
            "clientInfo": {"name": "sweep-test", "version": "1.0"}}}),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": {"name": tool_name, "arguments": arguments}}),
    ];
    for message in &messages {
        writeln!(stdin, "{message}").expect("write mcp jsonrpc");
    }
    stdin.flush().expect("flush mcp stdin");
    let mut line = String::new();
    let mut found = None;
    while reader.read_line(&mut line).expect("read mcp line") > 0 {
        if let Ok(parsed) = serde_json::from_str::<Value>(&line)
            && parsed.get("id") == Some(&json!(2))
        {
            found = Some(parsed);
            break;
        }
        line.clear();
    }
    drop(stdin);
    let _ = child.kill();
    let _ = child.wait();
    found.expect("mcp response with id 2")
}

fn file_fields(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            for (key, inner) in map {
                if key == "file"
                    && let Some(text) = inner.as_str()
                {
                    out.push(text.to_owned());
                }
                file_fields(inner, out);
            }
        }
        Value::Array(items) => items.iter().for_each(|item| file_fields(item, out)),
        _ => {}
    }
}

#[test]
fn mcp_check_file_fields_are_project_relative() {
    let dir = TempDir::new().expect("create temp crate");
    write_files(dir.path(), RUST_ANCESTOR_FILES);
    let response = mcp_call(dir.path(), "check", &json!({"paths": ["."]}));
    let mut files = Vec::new();
    file_fields(&response["result"]["structuredContent"], &mut files);
    assert!(
        !files.is_empty(),
        "MCP check path boundary table mismatch: expected the a.rs <-> b.rs finding, got \
         {response}"
    );
    let absolute: Vec<&String> = files
        .iter()
        .filter(|file| Path::new(file).is_absolute())
        .collect();
    assert!(
        absolute.is_empty(),
        "MCP check path boundary table mismatch: every file field must be relative to the \
         project root, got absolute {absolute:?}"
    );
}
