//! Repository automation tasks for xpd (`cargo xtask ...`).

#[expect(
    dead_code,
    reason = "xtask validates library pack module names with pack_names::is_module_name"
)]
#[path = "../src/pack_names.rs"]
mod pack_names;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, bail, ensure};
use clap::{Parser, Subcommand};
use serde_json::Value;

use pack_names::{OWN_PACK, is_module_name};
use xpd::pack_tools;
use xpd_wire::WorkflowId;

const VALID_CATEGORIES: &[&str] = &[
    "data",
    "numerics",
    "statistics",
    "features",
    "models",
    "evaluation",
    "optimization",
    "visualization",
    "workflow",
];

/// The layer of each workspace crate. A crate may depend only on workspace crates of lower layers.
/// Layers 8 to 10 are free for the crates that later phases split out of
/// `xpd`. Only tests use `xpd_testkit`, so it is above `xpd`.
const CRATE_LAYERS: &[(&str, u8)] = &[
    ("xpd_wire", 0),
    ("xpd_rule_ir", 1),
    ("xpd_db", 2),
    ("xpd_models", 2),
    ("xpd_python", 3),
    ("xpd_facts", 4),
    ("xpd_rule_compiler", 5),
    ("xpd_lint", 6),
    ("xpd_rules", 7),
    ("xpd", 11),
    ("xpd_testkit", 12),
];

/// Repository automation commands for xpd.
#[derive(Debug, Parser)]
#[command(name = "xtask", about = "Repository automation tasks for xpd.")]
struct XtaskCli {
    #[command(subcommand)]
    command: XtaskCommand,
}

#[derive(Debug, Subcommand)]
enum XtaskCommand {
    /// Scaffold a new library rule pack under `rules/<module>/` and `samples/<module>/`.
    NewPack {
        /// Lowercase Python import name for the library, such as `catboost` or `optuna`.
        module: String,
        /// Default module category for `pack.yml`.
        #[arg(long, default_value = "models")]
        category: String,
        /// Comma-separated workflow slugs (such as `modeling,feature-engineering`) to wire in `pack.yml`.
        #[arg(long, value_delimiter = ',')]
        workflows: Vec<String>,
        /// Starter rule slug (lowercase kebab-case). Default: `<module>-deprecated-api`.
        #[arg(long)]
        rule: Option<String>,
    },
    /// Verify a library rule pack against sample coverage, cross-pack marks, autofixes, and repo gates.
    CheckPack {
        /// Lowercase Python import name of the pack under `rules/<module>/`.
        module: String,
        /// Skip the slower Ruff conflict matrix check (`check_rule_conflicts.py`).
        #[arg(long)]
        skip_conflicts: bool,
        /// Skip the discovery ranking check (`xpd find --check indexes/questions.json`).
        #[arg(long)]
        skip_discovery: bool,
    },
    /// Parse library source into a versioned index file without importing or running library code.
    Index(IndexArgs),
    /// Check pinned upstream preprocessing coverage in bundled or candidate indexes.
    CheckPreprocessing {
        /// Pinned inventory with upstream source evidence.
        #[arg(long, default_value = pack_tools::PREPROCESSING_INVENTORY)]
        inventory: PathBuf,
        /// Check one candidate index instead of the bundled indexes.
        #[arg(long)]
        index: Option<PathBuf>,
    },
    /// Re-link the symbols of bundled index files to the rules that target them.
    LinkRules {
        /// Index files to update. Default: every `indexes/<pack>.json` of a bundled pack.
        paths: Vec<PathBuf>,
    },
    /// Check pinned 15-role workflow taxonomy coverage against bundled indexes.
    CheckWorkflowRoles {
        /// Pinned 15-role workflow inventory.
        #[arg(long, default_value = pack_tools::WORKFLOW_ROLES_INVENTORY)]
        inventory: PathBuf,
    },
    /// Enforce AST-root indexing, `severity: error` admission, and Ruff overlap ratchets.
    CheckRuleAdmission,
    /// Check that every workspace crate depends only on workspace crates of lower layers.
    CheckLayers,
    /// Run all repository self-check gates in a single binary invocation.
    Gate {
        /// Skip the semantic search ranking check (`xpd find --check indexes/questions.json`).
        #[arg(long)]
        skip_find: bool,
    },
    /// Compare a release build against the SHA-cached baseline binary using paired runs.
    Perf {
        /// Prebuilt baseline binary to compare against instead of the SHA-cached `BASE_REV`.
        #[arg(long)]
        baseline: Option<PathBuf>,
        /// Build the candidate with `--profile perf` (`lto = false`) for faster local iteration.
        #[arg(long)]
        fast: bool,
    },
    /// Verify that rule fixes produce valid code and converge in memory.
    VerifyFixes(xpd::verify_fixes::Args),
}

#[derive(Debug, clap::Args)]
struct IndexArgs {
    /// The library's source folder or installed package folder, such as a site-packages folder.
    source: PathBuf,
    /// The Python import name of the library, such as `sklego`.
    #[arg(long)]
    package: String,
    /// The library version. Default: the version in the wheel metadata, so give it for a
    /// source checkout.
    #[arg(long)]
    version: Option<String>,
    /// The file to write. Default: indexes/<package>.json, in a folder that exists.
    #[arg(long)]
    output: Option<PathBuf>,
    /// Documentation and gallery root to harvest with the symbol index.
    #[arg(long, requires_all = ["source_url", "license"])]
    examples: Option<PathBuf>,
    /// Repository URL ending in /blob/<pinned revision> for example attribution.
    #[arg(long, requires = "examples")]
    source_url: Option<String>,
    /// The source's license file, which names the license of each recipe.
    #[arg(long, requires = "examples")]
    license: Option<PathBuf>,
    /// Check the generated index against this pinned preprocessing inventory before writing it.
    #[arg(long)]
    preprocessing_inventory: Option<PathBuf>,
    /// Report each public module's category and source on stderr.
    #[arg(long)]
    category_report: bool,
}

fn main() -> Result<()> {
    let cli = XtaskCli::parse();
    match cli.command {
        XtaskCommand::NewPack {
            module,
            category,
            workflows,
            rule,
        } => scaffold_pack(&module, &category, &workflows, rule.as_deref()),
        XtaskCommand::CheckPack {
            module,
            skip_conflicts,
            skip_discovery,
        } => check_pack(
            &module,
            CheckPackOptions {
                conflicts: if skip_conflicts {
                    GateMode::Skip
                } else {
                    GateMode::Run
                },
                discovery: if skip_discovery {
                    GateMode::Skip
                } else {
                    GateMode::Run
                },
            },
        ),
        XtaskCommand::Index(args) => pack_tools::refresh_index(pack_tools::IndexOptions {
            source: args.source,
            package: args.package,
            version: args.version,
            output: args.output,
            examples: args.examples,
            source_url: args.source_url,
            license: args.license,
            preprocessing_inventory: args.preprocessing_inventory,
            category_report: args.category_report,
        }),
        XtaskCommand::CheckPreprocessing { inventory, index } => {
            pack_tools::check_preprocessing(&inventory, index.as_deref())
        }
        XtaskCommand::LinkRules { paths } => {
            let paths = if paths.is_empty() {
                bundled_pack_indexes(&repo_root()?)?
            } else {
                paths
            };
            paths
                .iter()
                .try_for_each(|path| pack_tools::link_rules(path))
        }
        XtaskCommand::CheckWorkflowRoles { inventory } => {
            pack_tools::check_workflow_roles(&inventory)
        }
        XtaskCommand::CheckRuleAdmission => check_rule_admission(),
        XtaskCommand::CheckLayers => check_layers(),
        XtaskCommand::Gate { skip_find } => run_gate(skip_find),
        XtaskCommand::Perf { baseline, fast } => run_perf(baseline.as_deref(), fast),
        XtaskCommand::VerifyFixes(args) => {
            if let Some(jobs) = args.jobs {
                let _ = rayon::ThreadPoolBuilder::new()
                    .num_threads(jobs.get())
                    .build_global();
            }
            let code = args.run_cli()?;
            if code != std::process::ExitCode::SUCCESS {
                std::process::exit(1);
            }
            Ok(())
        }
    }
}

fn repo_root() -> Result<PathBuf> {
    let cwd = std::env::current_dir().context("cannot determine current directory")?;
    ensure!(
        cwd.join("Cargo.toml").is_file() && cwd.join("crates/xpd_wire").is_dir(),
        "run `cargo xtask` from the xpd repository root"
    );
    Ok(cwd)
}

fn check_layers() -> Result<()> {
    let output = Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
        .args(["metadata", "--no-deps", "--format-version", "1"])
        .current_dir(repo_root()?)
        .output()
        .context("cannot run cargo metadata")?;
    ensure!(
        output.status.success(),
        "cargo metadata failed: {}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    let metadata: Value =
        serde_json::from_slice(&output.stdout).context("cannot read the cargo metadata output")?;
    let packages = metadata["packages"]
        .as_array()
        .context("cargo metadata lists no packages")?;
    let violations = layer_violations(packages);
    ensure!(
        violations.is_empty(),
        "crate layers are broken:\n  {}",
        violations.join("\n  ")
    );
    println!("crate layers: {} crates, 0 violations", packages.len());
    Ok(())
}

/// Runs the repository self-check gates in one process and then checks semantic search ranking.
fn run_gate(skip_find: bool) -> Result<()> {
    let root = repo_root()?;
    check_layers()?;
    pack_tools::check_preprocessing(Path::new(pack_tools::PREPROCESSING_INVENTORY), None)?;
    pack_tools::check_workflow_roles(Path::new(pack_tools::WORKFLOW_ROLES_INVENTORY))?;
    check_rule_admission()?;
    let code = xpd::verify_fixes::Args::for_samples_gate().run_cli()?;
    ensure!(
        code == std::process::ExitCode::SUCCESS,
        "verify-fixes samples --unsafe-fixes --verify-plans failed"
    );
    if !skip_find {
        build_xpd_binary(&root)?;
        let target_dir =
            std::env::var_os("CARGO_TARGET_DIR").map_or_else(|| root.join("target"), PathBuf::from);
        let xpd_bin = target_dir.join("debug/xpd");
        let mut cmd = Command::new(&xpd_bin);
        cmd.args(["find", "--check", "indexes/questions.json"])
            .current_dir(&root);
        if std::env::var_os("XPD_EMBED_THREADS").is_none() {
            cmd.env("XPD_EMBED_THREADS", "4");
        }
        let status = cmd
            .status()
            .with_context(|| format!("cannot run {}", xpd_bin.display()))?;
        ensure!(status.success(), "xpd find --check failed ({status})");
    }
    Ok(())
}

/// Builds the candidate binary and runs the paired performance budget gate against the cached baseline.
fn run_perf(baseline: Option<&Path>, fast: bool) -> Result<()> {
    let root = repo_root()?;
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let mut build = Command::new(&cargo);
    build.current_dir(&root).args(["build", "--locked"]);
    let profile_dir = if fast {
        build.args(["--profile", "perf"]);
        "perf"
    } else {
        build.arg("--release");
        "release"
    };
    build.args(["--bin", "xpd"]);
    let status = build.status().context("cannot run cargo build")?;
    ensure!(status.success(), "cargo build failed ({status})");

    let target_dir =
        std::env::var_os("CARGO_TARGET_DIR").map_or_else(|| root.join("target"), PathBuf::from);
    let candidate = target_dir.join(profile_dir).join("xpd");
    let mut perf = Command::new("python3");
    perf.current_dir(&root)
        .arg(".github/scripts/check_perf_budget.py")
        .arg(&candidate);
    if let Some(base) = baseline {
        perf.arg("--baseline").arg(base);
    }
    let status = perf.status().context("cannot run check_perf_budget.py")?;
    ensure!(status.success(), "check_perf_budget.py failed ({status})");
    Ok(())
}

/// Compares the workspace crates in `packages` with [`CRATE_LAYERS`]. Dev-dependencies are free.
fn layer_violations(packages: &[Value]) -> Vec<String> {
    let layers: BTreeMap<&str, u8> = CRATE_LAYERS.iter().copied().collect();
    let names: BTreeSet<&str> = packages
        .iter()
        .filter_map(|package| package["name"].as_str())
        .collect();
    let mut violations: Vec<String> = layers
        .keys()
        .filter(|name| !names.contains(*name))
        .map(|name| format!("CRATE_LAYERS names `{name}`, which is not a workspace crate"))
        .collect();
    for package in packages {
        let name = package["name"].as_str().unwrap_or_default();
        let Some(layer) = layers.get(name) else {
            violations.push(format!("`{name}` has no layer in CRATE_LAYERS"));
            continue;
        };
        for dependency in package["dependencies"].as_array().into_iter().flatten() {
            let target = dependency["name"].as_str().unwrap_or_default();
            if dependency["kind"] == "dev" {
                continue;
            }
            if let Some(below) = layers.get(target)
                && below >= layer
            {
                violations.push(format!(
                    "`{name}` (layer {layer}) depends on `{target}` (layer {below})"
                ));
            }
        }
    }
    violations
}

fn write_file(path: &Path, content: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("cannot create directory {}", parent.display()))?;
    }
    fs::write(path, content).with_context(|| format!("cannot write {}", path.display()))
}

fn validate_pack_module(module: &str) -> Result<()> {
    ensure!(
        is_module_name(module) && !module.bytes().any(|byte| byte.is_ascii_uppercase()),
        "pack module `{module}` must be a lowercase Python module name"
    );
    ensure!(
        module != OWN_PACK && module != "python",
        "pack module `{module}` is reserved"
    );
    Ok(())
}

fn validate_kebab_id(slug: &str, label: &str) -> Result<()> {
    ensure!(!slug.is_empty(), "{label} must not be empty");
    let valid_start = slug.as_bytes()[0].is_ascii_lowercase();
    let valid_end = slug.as_bytes()[slug.len() - 1].is_ascii_alphanumeric();
    let valid_chars = slug
        .bytes()
        .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-');
    ensure!(
        valid_start && valid_end && valid_chars && !slug.contains("--"),
        "{label} `{slug}` must be lowercase kebab-case ([a-z][a-z0-9-]*)"
    );
    Ok(())
}

fn validate_pack_workflows(raw: &[String]) -> Result<Vec<WorkflowId>> {
    let mut seen = BTreeSet::new();
    let mut parsed = Vec::new();
    for slug in raw {
        let trimmed = slug.trim();
        if trimmed.is_empty() {
            continue;
        }
        let id: WorkflowId = trimmed.parse().with_context(|| {
            let valid: Vec<&str> = WorkflowId::ALL.iter().map(|w| w.as_str()).collect();
            format!(
                "unknown workflow `{trimmed}` (valid workflows: {})",
                valid.join(", ")
            )
        })?;
        ensure!(seen.insert(id), "duplicate workflow `{trimmed}`");
        parsed.push(id);
    }
    Ok(parsed)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum GateMode {
    Run,
    Skip,
}

#[derive(Clone, Copy)]
struct CheckPackOptions {
    conflicts: GateMode,
    discovery: GateMode,
}

fn scaffold_pack(
    module: &str,
    category: &str,
    workflows: &[String],
    rule: Option<&str>,
) -> Result<()> {
    validate_pack_module(module)?;
    ensure!(
        VALID_CATEGORIES.contains(&category),
        "unknown category `{category}` (valid categories: {})",
        VALID_CATEGORIES.join(", ")
    );
    let workflow_ids = validate_pack_workflows(workflows)?;
    let rule_id = rule.map_or_else(
        || format!("{}-deprecated-api", module.replace('_', "-")),
        str::to_owned,
    );
    validate_kebab_id(&rule_id, "rule id")?;

    let root = repo_root()?;
    let rules_dir = root.join("rules").join(module);
    let samples_dir = root.join("samples").join(module);
    ensure!(
        !rules_dir.exists(),
        "{} already exists",
        rules_dir.display()
    );
    ensure!(
        !samples_dir.exists(),
        "{} already exists",
        samples_dir.display()
    );

    write_pack_templates(
        &rules_dir,
        &samples_dir,
        module,
        category,
        &workflow_ids,
        &rule_id,
    )?;

    println!("Scaffolded library pack `{module}`:");
    println!("  rules/{module}/pack.yml");
    println!("  rules/{module}/pack.md");
    println!("  rules/{module}/{rule_id}.yml");
    println!("  rules/{module}/{rule_id}.md");
    println!("  samples/{module}/bad.py");
    println!("  samples/{module}/good.py");
    println!("Next:");
    println!("  1. Replace the starter rule and add verified rules + samples.");
    println!("  2. Generate the static API index at indexes/{module}.json:");
    println!(
        "     uv venv /var/tmp/xpd-source/venv && uv pip install --python /var/tmp/xpd-source/venv/bin/python --no-deps {module}"
    );
    println!(
        "     uv run --no-project --with griffe==2.4.1 cargo xtask index /var/tmp/xpd-source/venv/lib/python*/site-packages --package {module}"
    );
    println!("  3. Add discovery questions to indexes/questions.json and run:");
    println!("     cargo run --quiet -- find --write-vectors indexes/vectors.bin");
    println!("  4. Verify the pack with:");
    println!("     cargo xtask check-pack {module}");
    Ok(())
}

fn write_pack_templates(
    rules_dir: &Path,
    samples_dir: &Path,
    module: &str,
    category: &str,
    workflow_ids: &[WorkflowId],
    rule_id: &str,
) -> Result<()> {
    let workflows_line = if workflow_ids.is_empty() {
        String::new()
    } else {
        let joined: Vec<&str> = workflow_ids.iter().map(|id| id.as_str()).collect();
        format!("workflows: [{}]\n", joined.join(", "))
    };
    let pack_yml = format!(
        "defaultCategory: {category}\n{workflows_line}categoryPrefixes: {{}}\n\naliases: {{}}\nmembers: {{}}\npackages: []\n"
    );
    let pack_md = format!(
        "# {module}\n\nThe {module} pack checks files that import `{module}`.\n\n## Rules\n\n- {rule_id}\n"
    );
    let rule_yml = format!(
        r"id: {rule_id}
language: python
severity: warning
message: Replace deprecated `{module}.deprecated_example` with `{module}.replacement_example`.
rule:
  kind: call
  all:
    - has:
        field: function
        pattern: $FN
metadata:
  holds:
    FN:
      regex: '(^|\.)deprecated_example$'
"
    );
    let rule_doc = format!(
        r"Replace `{module}.deprecated_example(...)` with `{module}.replacement_example(...)`.

```diff
-{module}.deprecated_example(x)
+{module}.replacement_example(x)
```

## What the rule reports

Calls to `{module}.deprecated_example` through a module import or alias.

## How to fix it

Call `{module}.replacement_example` instead.
"
    );
    let bad_py = format!(
        r#""""Positive samples covering every rule in the {module} pack."""

import {module}
import {module} as lib_alias


def direct_and_aliased(x):
    {module}.deprecated_example(x)  # xpd: {rule_id}
    lib_alias.deprecated_example(x)  # xpd: {rule_id}
"#
    );
    let good_py = format!(
        r#""""Negative samples: valid calls, shadowed aliases, and unrelated guards."""

import {module}


def valid_call(x, scale):
    result = {module}.replacement_example(x)
    return result * scale


def shadowed_binding(x):
    def deprecated_example(value):
        return value + 1

    return deprecated_example(x)


def unrelated_guard(x):
    try:
        result = {module}.replacement_example(x)
        return result
    except OSError:
        return None
"#
    );

    write_file(&rules_dir.join("pack.yml"), &pack_yml)?;
    write_file(&rules_dir.join("pack.md"), &pack_md)?;
    write_file(&rules_dir.join(format!("{rule_id}.yml")), &rule_yml)?;
    write_file(&rules_dir.join(format!("{rule_id}.md")), &rule_doc)?;
    write_file(&samples_dir.join("bad.py"), &bad_py)?;
    write_file(&samples_dir.join("good.py"), &good_py)?;
    Ok(())
}

struct TempDirGuard(PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn collect_files(dir: &Path, ext: &str, out: &mut Vec<PathBuf>) -> Result<()> {
    for entry in fs::read_dir(dir).with_context(|| format!("cannot read {}", dir.display()))? {
        let path = entry?.path();
        if path.is_dir() {
            collect_files(&path, ext, out)?;
        } else if path.extension().and_then(|s| s.to_str()) == Some(ext) {
            out.push(path);
        }
    }
    Ok(())
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<()> {
    fs::create_dir_all(dst).with_context(|| format!("cannot create {}", dst.display()))?;
    for entry in fs::read_dir(src).with_context(|| format!("cannot read {}", src.display()))? {
        let entry = entry?;
        let path = entry.path();
        let target = dst.join(entry.file_name());
        if path.is_dir() {
            copy_dir_recursive(&path, &target)?;
        } else {
            fs::copy(&path, &target).with_context(|| {
                format!("cannot copy {} to {}", path.display(), target.display())
            })?;
        }
    }
    Ok(())
}

fn build_xpd_binary(root: &Path) -> Result<()> {
    let use_mbx = std::env::var_os("MBX_DISABLE").as_deref() != Some(std::ffi::OsStr::new("1"));
    if use_mbx {
        match Command::new("mbx")
            .args(["build", "--quiet", "--bin", "xpd"])
            .current_dir(root)
            .output()
        {
            Ok(output) if output.status.success() => return Ok(()),
            Ok(output) => {
                let stderr = String::from_utf8_lossy(&output.stderr);
                let stdout = String::from_utf8_lossy(&output.stdout);
                bail!("mbx build failed ({}):\n{stdout}{stderr}", output.status);
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(err).context("cannot start mbx build"),
        }
    }
    run_checked_command(
        "cargo",
        &["build", "--locked", "--quiet", "--bin", "xpd"],
        root,
        "cargo build",
    )
}

fn run_checked_command(program: &str, args: &[&str], root: &Path, label: &str) -> Result<()> {
    let output = Command::new(program)
        .args(args)
        .current_dir(root)
        .output()
        .with_context(|| format!("cannot start {label} ({program})"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        bail!("{label} failed ({}):\n{stdout}{stderr}", output.status);
    }
    Ok(())
}

fn run_xpd_issues(xpd_bin: &Path, target: &Path, root: &Path) -> Result<Vec<Value>> {
    let output = Command::new(xpd_bin)
        .arg("check")
        .arg(target)
        .arg("--format")
        .arg("json")
        .current_dir(root)
        .output()
        .with_context(|| format!("cannot run {}", xpd_bin.display()))?;
    ensure!(
        matches!(output.status.code(), Some(0 | 1)),
        "xpd check {} exited with {}:\n{}",
        target.display(),
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    let parsed: Value =
        serde_json::from_slice(&output.stdout).context("cannot parse xpd check JSON output")?;
    let issues = parsed
        .get("issues")
        .and_then(Value::as_array)
        .cloned()
        .context("xpd check JSON output is missing `issues`")?;
    Ok(issues)
}

fn inspect_pack_rules(rules_dir: &Path) -> Result<(BTreeSet<String>, BTreeSet<String>)> {
    let mut rule_ids = BTreeSet::new();
    let mut fixable_ids = BTreeSet::new();
    for entry in
        fs::read_dir(rules_dir).with_context(|| format!("cannot read {}", rules_dir.display()))?
    {
        let path = entry?.path();
        if path.is_dir() || path.extension().and_then(|s| s.to_str()) != Some("yml") {
            continue;
        }
        let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        if name == "pack.yml" {
            continue;
        }
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .context("non-UTF-8 rule filename")?;
        let yaml =
            fs::read_to_string(&path).with_context(|| format!("cannot read {}", path.display()))?;
        let docs: Vec<Value> = ast_grep_config::from_multiple(&yaml)
            .with_context(|| format!("cannot parse {}", path.display()))?;
        let public_id = docs
            .first()
            .and_then(|doc| doc.get("metadata"))
            .and_then(|meta| meta.get("publicId"))
            .and_then(Value::as_str)
            .unwrap_or(stem)
            .to_owned();
        let has_fix = docs.iter().any(|doc| {
            doc.get("fix").is_some_and(|val| !val.is_null())
                || doc.get("rewriters").is_some_and(|val| !val.is_null())
        });
        rule_ids.insert(public_id.clone());
        if has_fix {
            fixable_ids.insert(public_id);
        }
    }
    ensure!(
        !rule_ids.is_empty(),
        "{} contains no rule YAML files",
        rules_dir.display()
    );
    Ok((rule_ids, fixable_ids))
}

fn sample_markers(samples_dir: &Path) -> Result<(BTreeSet<String>, usize)> {
    let mut py_files = Vec::new();
    collect_files(samples_dir, "py", &mut py_files)?;
    ensure!(
        !py_files.is_empty(),
        "{} contains no Python sample files",
        samples_dir.display()
    );
    let mut marked = BTreeSet::new();
    let mut unmarked_code_lines = 0usize;
    for path in &py_files {
        let text =
            fs::read_to_string(path).with_context(|| format!("cannot read {}", path.display()))?;
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            if let Some((_, comment)) = line.split_once("# xpd:") {
                for rule in comment.split(',') {
                    let name = rule.trim();
                    if !name.is_empty() {
                        marked.insert(name.to_owned());
                    }
                }
            } else if !trimmed.starts_with("import ")
                && !trimmed.starts_with("from ")
                && !trimmed.starts_with("def ")
                && !trimmed.starts_with("class ")
                && !trimmed.starts_with("\"\"\"")
            {
                unmarked_code_lines += 1;
            }
        }
    }
    Ok((marked, unmarked_code_lines))
}

fn verify_autofixes_in_temp(
    xpd_bin: &Path,
    samples_dir: &Path,
    module: &str,
    root: &Path,
) -> Result<(usize, usize)> {
    let before = run_xpd_issues(xpd_bin, samples_dir, root)?;
    let mut fixable_before: BTreeMap<String, usize> = BTreeMap::new();
    for issue in &before {
        let pkg = issue.get("package").and_then(Value::as_str).unwrap_or("");
        let rule = issue.get("rule").and_then(Value::as_str).unwrap_or("");
        let has_fix = issue.get("fix").is_some_and(|val| !val.is_null());
        if pkg == module && has_fix {
            *fixable_before.entry(rule.to_owned()).or_insert(0) += 1;
        }
    }
    if fixable_before.is_empty() {
        return Ok((0, 0));
    }
    let tmp_path =
        std::env::temp_dir().join(format!("xpd-check-pack-{module}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp_path);
    let _guard = TempDirGuard(tmp_path.clone());
    copy_dir_recursive(samples_dir, &tmp_path)?;

    let fix_out = Command::new(xpd_bin)
        .arg("check")
        .arg(&tmp_path)
        .arg("--fix")
        .arg("--unsafe-fixes")
        .current_dir(root)
        .output()
        .with_context(|| format!("cannot run {} --fix", xpd_bin.display()))?;
    ensure!(
        matches!(fix_out.status.code(), Some(0 | 1)),
        "xpd check --fix --unsafe-fixes failed ({}):\n{}",
        fix_out.status,
        String::from_utf8_lossy(&fix_out.stderr)
    );

    let mut tmp_py = Vec::new();
    collect_files(&tmp_path, "py", &mut tmp_py)?;
    let py_args: Vec<&str> = tmp_py
        .iter()
        .map(|p| p.to_str().context("non-UTF-8 temp path"))
        .collect::<Result<_>>()?;
    let mut compile_args = vec!["-m", "py_compile"];
    compile_args.extend(py_args);
    run_checked_command("python3", &compile_args, root, "python3 -m py_compile")?;

    let after = run_xpd_issues(xpd_bin, &tmp_path, root)?;
    let mut remaining_fixable: BTreeMap<String, usize> = BTreeMap::new();
    for issue in &after {
        let pkg = issue.get("package").and_then(Value::as_str).unwrap_or("");
        let rule = issue.get("rule").and_then(Value::as_str).unwrap_or("");
        let has_fix = issue.get("fix").is_some_and(|val| !val.is_null());
        if pkg == module && has_fix {
            *remaining_fixable.entry(rule.to_owned()).or_insert(0) += 1;
        }
    }
    if !remaining_fixable.is_empty() {
        let summary: Vec<String> = remaining_fixable
            .iter()
            .map(|(rule, count)| format!("{module}/{rule} ({count} still fixable after --fix)"))
            .collect();
        bail!(
            "autofixes did not clear all fixable diagnostics on temp copies: {}",
            summary.join(", ")
        );
    }
    let cleared: usize = fixable_before.values().sum();
    Ok((fixable_before.len(), cleared))
}

/// `indexes/<module>.json` for every `rules/<module>/` pack that has one.
fn bundled_pack_indexes(root: &Path) -> Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    for entry in fs::read_dir(root.join("rules"))? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            let index = root
                .join("indexes")
                .join(entry.file_name())
                .with_extension("json");
            if index.is_file() {
                paths.push(index);
            }
        }
    }
    paths.sort();
    Ok(paths)
}

fn inspect_pack_index(root: &Path, module: &str) -> Result<usize> {
    let index_path = root.join("indexes").join(format!("{module}.json"));
    ensure!(
        index_path.is_file(),
        "{} does not exist; generate it with `uv run --no-project --with griffe==2.4.1 cargo xtask index <site-packages> --package {module}`",
        index_path.display()
    );
    let raw = fs::read_to_string(&index_path)
        .with_context(|| format!("cannot read {}", index_path.display()))?;
    let parsed: Value = serde_json::from_str(&raw)
        .with_context(|| format!("cannot parse {}", index_path.display()))?;
    let package = parsed
        .get("package")
        .and_then(Value::as_str)
        .with_context(|| format!("{} is missing `package`", index_path.display()))?;
    ensure!(
        package == module,
        "{} has package `{package}`, expected `{module}`",
        index_path.display()
    );
    let entries = parsed
        .get("entries")
        .and_then(Value::as_array)
        .with_context(|| format!("{} is missing `entries`", index_path.display()))?;
    let symbols = entries
        .iter()
        .filter(|entry| entry.get("kind").and_then(Value::as_str) == Some("symbol"))
        .count();
    ensure!(
        symbols > 0,
        "{} contains no public symbols",
        index_path.display()
    );
    Ok(symbols)
}

fn check_pack(module: &str, options: CheckPackOptions) -> Result<()> {
    validate_pack_module(module)?;
    let root = repo_root()?;
    let rules_dir = root.join("rules").join(module);
    let samples_dir = root.join("samples").join(module);
    ensure!(rules_dir.is_dir(), "{} does not exist", rules_dir.display());
    ensure!(
        samples_dir.is_dir(),
        "{} does not exist",
        samples_dir.display()
    );
    let indexed_symbols = inspect_pack_index(&root, module)?;

    let (rule_ids, fixable_ids) = inspect_pack_rules(&rules_dir)?;
    let (marked, unmarked_lines) = sample_markers(&samples_dir)?;
    let missing_marks: Vec<&String> = rule_ids.iter().filter(|id| !marked.contains(*id)).collect();
    ensure!(
        missing_marks.is_empty(),
        "samples/{module}/ is missing `# xpd:` coverage for rules: {}",
        missing_marks
            .iter()
            .map(|id| id.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    );
    ensure!(
        unmarked_lines > 0,
        "samples/{module}/ has no unmarked negative sample code"
    );

    build_xpd_binary(&root)?;
    let target_dir =
        std::env::var_os("CARGO_TARGET_DIR").map_or_else(|| root.join("target"), PathBuf::from);
    let xpd_bin = target_dir.join("debug/xpd");
    let xpd_str = xpd_bin.to_str().context("non-UTF-8 debug/xpd path")?;

    let issues = run_xpd_issues(&xpd_bin, &samples_dir, &root)?;
    let fired: BTreeSet<String> = issues
        .iter()
        .filter(|issue| issue.get("package").and_then(Value::as_str) == Some(module))
        .filter_map(|issue| issue.get("rule").and_then(Value::as_str).map(str::to_owned))
        .collect();
    let silent: Vec<&String> = rule_ids.iter().filter(|id| !fired.contains(*id)).collect();
    ensure!(
        silent.is_empty(),
        "rules in rules/{module}/ fired 0 diagnostics on samples/{module}/: {}",
        silent
            .iter()
            .map(|id| id.as_str())
            .collect::<Vec<_>>()
            .join(", ")
    );

    run_checked_command(
        "cargo",
        &["nextest", "run", "--test", "sample_marks"],
        &root,
        "repo-wide sample marks",
    )?;

    let (fixed_rules, cleared_diags) =
        verify_autofixes_in_temp(&xpd_bin, &samples_dir, module, &root)?;

    run_checked_command(
        "uv",
        &["run", "tools/comments.py", "lint"],
        &root,
        "comments lint",
    )?;

    if options.discovery == GateMode::Run {
        run_checked_command(
            xpd_str,
            &["find", "--check", "indexes/questions.json"],
            &root,
            "discovery ranking",
        )?;
    }

    if options.conflicts == GateMode::Run {
        run_checked_command(
            "python3",
            &[".github/scripts/check_rule_conflicts.py", "--xpd", xpd_str],
            &root,
            "rule conflicts",
        )?;
    }

    println!(
        "PASS pack `{module}`: {indexed_symbols} indexed symbols, {} rules ({} with YAML fix), {} fixable rules cleared ({} diagnostics), repo sample marks + comments{} ok",
        rule_ids.len(),
        fixable_ids.len(),
        fixed_rules,
        cleared_diags,
        match (options.discovery, options.conflicts) {
            (GateMode::Run, GateMode::Run) => " + discovery + conflicts",
            (GateMode::Run, GateMode::Skip) => " + discovery",
            (GateMode::Skip, GateMode::Run) => " + conflicts",
            (GateMode::Skip, GateMode::Skip) => "",
        }
    );
    Ok(())
}

fn read_string_set(data: &Value, key: &str, path: &Path) -> Result<BTreeSet<String>> {
    let entries = data
        .get(key)
        .and_then(Value::as_array)
        .with_context(|| format!("{}: `{key}` must be an array of strings", path.display()))?;
    let mut set = BTreeSet::new();
    for entry in entries {
        let item = entry
            .as_str()
            .with_context(|| format!("{}: `{key}` entries must be strings", path.display()))?;
        ensure!(
            set.insert(item.to_owned()),
            "{}: `{key}` lists `{item}` twice",
            path.display()
        );
    }
    Ok(set)
}

fn read_admitted_error_rules(
    data: &Value,
    path: &Path,
) -> Result<BTreeMap<String, (String, String)>> {
    let mut admitted = BTreeMap::new();
    let Some(map) = data.get("admitted_error_rules") else {
        return Ok(admitted);
    };
    let obj = map.as_object().with_context(|| {
        format!(
            "{}: `admitted_error_rules` must be an object mapping doc_id -> {{justification, negative_sample}}",
            path.display()
        )
    })?;
    for (doc_id, entry) in obj {
        let fields = entry.as_object().with_context(|| {
            format!(
                "{}: admitted_error_rules.{doc_id} must be an object",
                path.display()
            )
        })?;
        let justification = fields
            .get("justification")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .with_context(|| {
                format!(
                    "{}: admitted_error_rules.{doc_id}.justification must be a non-empty string",
                    path.display()
                )
            })?;
        let negative_sample = fields
            .get("negative_sample")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .with_context(|| {
                format!(
                    "{}: admitted_error_rules.{doc_id}.negative_sample must be a non-empty string",
                    path.display()
                )
            })?;
        admitted.insert(
            doc_id.clone(),
            (justification.to_owned(), negative_sample.to_owned()),
        );
    }
    Ok(admitted)
}

fn stance_overlaps(root: &Path) -> Result<BTreeSet<String>> {
    let mut overlaps = BTreeSet::new();
    let stances_path = root.join(".github/ruff-xpd-stances.json");
    let stances: Value = serde_json::from_str(
        &fs::read_to_string(&stances_path)
            .with_context(|| format!("cannot read {}", stances_path.display()))?,
    )
    .with_context(|| format!("invalid JSON in {}", stances_path.display()))?;
    let obj = stances
        .as_object()
        .context(".github/ruff-xpd-stances.json must be a JSON object")?;
    for (ruff_code, rules) in obj {
        let Some(rule_map) = rules.as_object() else {
            continue;
        };
        for rule_id in rule_map.keys() {
            if rule_id.starts_with("python/")
                || ruff_code.starts_with("NPY")
                || ruff_code.starts_with("PD")
            {
                overlaps.insert(rule_id.clone());
            }
        }
    }
    Ok(overlaps)
}

fn validate_admitted_error_doc(
    root: &Path,
    fact: &xpd::pack_admission::EmbeddedRuleDocFact,
    negative_sample: &str,
    failures: &mut Vec<String>,
) -> Result<()> {
    if fact.has_empty_or_generic_tokens {
        failures.push(format!(
            "admitted_error_rules: `{}` has empty or generic-only doc_tokens",
            fact.doc_id
        ));
    }
    if fact.has_unindexed_ast_root {
        failures.push(format!(
            "admitted_error_rules: `{}` has unindexed AST root (potential_kinds() == None)",
            fact.doc_id
        ));
    }
    let expected_prefix = format!("samples/{}/", fact.pack_module);
    if !negative_sample.starts_with(&expected_prefix) {
        failures.push(format!(
            "admitted_error_rules: `{}` negative_sample `{negative_sample}` must live under `{expected_prefix}`",
            fact.doc_id
        ));
        return Ok(());
    }
    let sample_abs = root.join(negative_sample);
    if !sample_abs.is_file() {
        failures.push(format!(
            "admitted_error_rules: `{}` negative_sample `{negative_sample}` does not exist",
            fact.doc_id
        ));
        return Ok(());
    }
    let (eligible, matches) =
        xpd::pack_admission::scan_sample_for_rule(&fact.pack_module, &fact.rule_id, &sample_abs)?;
    if !eligible {
        failures.push(format!(
            "admitted_error_rules: `{}` negative_sample `{negative_sample}` does not activate pack `{}`",
            fact.doc_id, fact.pack_module
        ));
    } else if matches > 0 {
        failures.push(format!(
            "admitted_error_rules: `{}` negative_sample `{negative_sample}` emitted {matches} diagnostics for `{}` (must emit 0)",
            fact.doc_id, fact.rule_id
        ));
    }
    Ok(())
}

fn check_rule_admission() -> Result<()> {
    let root = repo_root()?;
    let ratchet_path = root.join(".github/rule-admission-ratchet.json");
    let ratchet: Value = serde_json::from_str(
        &fs::read_to_string(&ratchet_path)
            .with_context(|| format!("cannot read {}", ratchet_path.display()))?,
    )
    .with_context(|| format!("invalid JSON in {}", ratchet_path.display()))?;

    let pinned_unindexed = read_string_set(&ratchet, "unindexed_ast_rules", &ratchet_path)?;
    let pinned_errors = read_string_set(&ratchet, "legacy_error_rules", &ratchet_path)?;
    let pinned_overlap = read_string_set(&ratchet, "legacy_python_overlap", &ratchet_path)?;
    let admitted_errors = read_admitted_error_rules(&ratchet, &ratchet_path)?;

    let facts = xpd::pack_admission::embedded_rule_doc_facts()?;
    let mut seen_unindexed = BTreeSet::new();
    let mut seen_errors = BTreeSet::new();
    let mut failures = Vec::new();

    for fact in &facts {
        if fact.has_unindexed_ast_root {
            seen_unindexed.insert(fact.doc_id.clone());
            if !pinned_unindexed.contains(&fact.doc_id) {
                failures.push(format!(
                    "unindexed_ast_rules: `{}` has potential_kinds() == None and is not pinned",
                    fact.doc_id
                ));
            }
        }
        if fact.severity == "error" {
            seen_errors.insert(fact.doc_id.clone());
            if pinned_errors.contains(&fact.doc_id) {
                continue;
            }
            let Some((_justification, negative_sample)) = admitted_errors.get(&fact.doc_id) else {
                failures.push(format!(
                    "legacy_error_rules: new severity:error doc `{}` is neither pinned nor in admitted_error_rules",
                    fact.doc_id
                ));
                continue;
            };
            validate_admitted_error_doc(&root, fact, negative_sample, &mut failures)?;
        }
    }

    for stale in pinned_unindexed.difference(&seen_unindexed) {
        failures.push(format!("unindexed_ast_rules: stale entry `{stale}`"));
    }
    for stale in pinned_errors.difference(&seen_errors) {
        failures.push(format!("legacy_error_rules: stale entry `{stale}`"));
    }
    for doc_id in admitted_errors.keys() {
        if !seen_errors.contains(doc_id) {
            failures.push(format!("admitted_error_rules: stale entry `{doc_id}`"));
        }
    }

    let tiers = check_severity_tiers(&ratchet, &ratchet_path, &facts, &mut failures)?;

    let seen_overlap = stance_overlaps(&root)?;
    for item in seen_overlap.difference(&pinned_overlap) {
        failures.push(format!(
            "legacy_python_overlap: unpinned Ruff overlap `{item}`"
        ));
    }
    for stale in pinned_overlap.difference(&seen_overlap) {
        failures.push(format!("legacy_python_overlap: stale entry `{stale}`"));
    }

    if !failures.is_empty() {
        bail!(
            "rule admission failed ({} issue(s)):\n  - {}",
            failures.len(),
            failures.join("\n  - ")
        );
    }

    println!(
        "rule admission: {} docs checked, {} unindexed_ast_rules, {} legacy_error_rules, {} admitted_error_rules, {} legacy_python_overlap, {}, 0 failures",
        facts.len(),
        seen_unindexed.len(),
        seen_errors.len(),
        admitted_errors.len(),
        seen_overlap.len(),
        tiers
    );
    Ok(())
}

/// Reads an object of `rule -> justification` and rejects empty justifications.
fn read_justified_rules(data: &Value, key: &str, path: &Path) -> Result<BTreeMap<String, String>> {
    let map = data
        .get(key)
        .and_then(Value::as_object)
        .with_context(|| format!("{}: `{key}` must be an object", path.display()))?;
    let mut out = BTreeMap::new();
    for (rule, why) in map {
        let why = why.as_str().unwrap_or_default().trim();
        ensure!(
            !why.is_empty(),
            "{}: `{key}.{rule}` needs a non-empty justification string",
            path.display()
        );
        out.insert(rule.clone(), why.to_owned());
    }
    Ok(out)
}

/// Reads an object of `rule -> count`.
fn read_rule_counts(data: &Value, key: &str, path: &Path) -> Result<BTreeMap<String, u64>> {
    let map = data
        .get(key)
        .and_then(Value::as_object)
        .with_context(|| format!("{}: `{key}` must be an object", path.display()))?;
    map.iter()
        .map(|(rule, count)| {
            let count = count.as_u64().with_context(|| {
                format!("{}: `{key}.{rule}` must be a whole number", path.display())
            })?;
            Ok((rule.clone(), count))
        })
        .collect()
}

/// The severity tier gate. `info` is for house style (`metadata.style: house`, a `warning` under
/// `style = "strict"`) and the rules in `admitted_info_rules`; `hint` only for the rules in
/// `admitted_hint_rules`. No rule mixes `info`/`hint` documents with `warning`/`error` ones, and
/// `admitted_refactor_briefs` pins how many `refactorBrief` plans each rule declares: the count
/// may only fall, and the pin must fall with it.
fn check_severity_tiers(
    ratchet: &Value,
    ratchet_path: &Path,
    facts: &[xpd::pack_admission::EmbeddedRuleDocFact],
    failures: &mut Vec<String>,
) -> Result<String> {
    let admitted_info = read_justified_rules(ratchet, "admitted_info_rules", ratchet_path)?;
    let admitted_hint = read_string_set(ratchet, "admitted_hint_rules", ratchet_path)?;
    let pinned_briefs = read_rule_counts(ratchet, "admitted_refactor_briefs", ratchet_path)?;

    let mut used_info = BTreeSet::new();
    let mut seen_hint = BTreeSet::new();
    let mut house = BTreeSet::new();
    let mut briefs: BTreeMap<String, u64> = BTreeMap::new();
    let mut severities: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();

    for fact in facts {
        let rule = fact.rule_id.as_str();
        severities.entry(rule).or_default().insert(fact.severity);
        if fact.has_refactor_brief {
            *briefs.entry(fact.rule_id.clone()).or_default() += 1;
        }
        if fact.style == Some("house") {
            house.insert(rule);
            if fact.severity != "info" {
                failures.push(format!(
                    "severity_tiers: `{}` sets metadata.style: house at severity {}; house style is info (warning under style = \"strict\")",
                    fact.doc_id, fact.severity
                ));
            }
            continue;
        }
        match fact.severity {
            "info" if admitted_info.contains_key(rule) => {
                used_info.insert(fact.rule_id.clone());
            }
            "info" => failures.push(format!(
                "severity_tiers: `{}` (`{rule}`) is info without metadata.style: house or an admitted_info_rules entry; make it warning",
                fact.doc_id
            )),
            "hint" => {
                seen_hint.insert(fact.rule_id.clone());
                if !admitted_hint.contains(rule) {
                    failures.push(format!(
                        "severity_tiers: `{}` (`{rule}`) is hint without an admitted_hint_rules entry; make it warning",
                        fact.doc_id
                    ));
                }
            }
            _ => {}
        }
    }

    if xpd::pack_admission::package_check_severity() == "info" {
        for id in xpd::pack_admission::embedded_package_check_ids()? {
            if admitted_info.contains_key(&id) {
                used_info.insert(id);
            } else {
                failures.push(format!(
                    "severity_tiers: package check `{id}` is info without an admitted_info_rules entry"
                ));
            }
        }
    }

    for (rule, levels) in &severities {
        let quiet = levels.contains("info") || levels.contains("hint");
        let loud = levels.contains("warning") || levels.contains("error");
        if quiet && loud {
            failures.push(format!(
                "mixed_severity_docs: `{rule}` mixes {} documents; give every document one severity",
                levels.iter().copied().collect::<Vec<_>>().join(" and ")
            ));
        }
    }

    for stale in admitted_info
        .keys()
        .filter(|rule| !used_info.contains(*rule))
    {
        failures.push(format!("admitted_info_rules: stale entry `{stale}`"));
    }
    for stale in admitted_hint.difference(&seen_hint) {
        failures.push(format!("admitted_hint_rules: stale entry `{stale}`"));
    }
    check_refactor_brief_pins(&briefs, &pinned_briefs, failures);

    Ok(format!(
        "{} house rules, {} admitted_info_rules, {} admitted_hint_rules, {} admitted_refactor_briefs",
        house.len(),
        used_info.len(),
        seen_hint.len(),
        briefs.len()
    ))
}

/// Fails when a rule's count of declared `refactorBrief` plans differs from its pin in
/// `admitted_refactor_briefs`: a new or grown count needs a real fix, and a fallen count needs
/// the pin lowered so it cannot grow back.
fn check_refactor_brief_pins(
    briefs: &BTreeMap<String, u64>,
    pinned_briefs: &BTreeMap<String, u64>,
    failures: &mut Vec<String>,
) {
    for (rule, &count) in briefs {
        match pinned_briefs.get(rule) {
            None => failures.push(format!(
                "admitted_refactor_briefs: `{rule}` declares {count} refactorBrief plan(s) and is not pinned; ship a direct fix or a typed fixPlan"
            )),
            Some(&pin) if count > pin => failures.push(format!(
                "admitted_refactor_briefs: `{rule}` grew from {pin} to {count} refactorBrief plan(s)"
            )),
            Some(&pin) if count < pin => failures.push(format!(
                "admitted_refactor_briefs: `{rule}` fell from {pin} to {count} refactorBrief plan(s); lower the pin to {count}"
            )),
            Some(_) => {}
        }
    }
    for stale in pinned_briefs
        .keys()
        .filter(|rule| !briefs.contains_key(*rule))
    {
        failures.push(format!("admitted_refactor_briefs: stale entry `{stale}`"));
    }
}
