//! Apply Python fixes in tool order and format only files changed by those fixes.

use std::collections::BTreeMap;
use std::fs;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use anyhow::{Context, Result, ensure};
use clap::ValueEnum;
use serde::Serialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::catalog::Filters;
use crate::doctor::{catalog::Tool, probe::Checker};
use crate::fix_safety::Applicability;
use crate::output::Format;
use crate::severity::Severity;
use crate::workspace::Workspace;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum FixTool {
    Ruff,
    Xpd,
    Ty,
}

#[derive(Debug, clap::Args)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent command line switches"
)]
pub(crate) struct FixOptions {
    /// Python files or directories. Directories respect .gitignore.
    #[arg(default_value = ".")]
    paths: Vec<PathBuf>,
    /// Include fixes that may change behavior.
    #[arg(long)]
    unsafe_fixes: bool,
    /// Apply xpd workspace codemods across local callers. Requires --unsafe-fixes.
    #[arg(long, requires = "unsafe_fixes")]
    workspace: bool,
    /// Emit parameterized fix plans (JSON) for domain-judgment rules without editing files.
    #[arg(long, conflicts_with = "apply_plan")]
    plan: bool,
    /// Apply answered fix plans from a JSON file (`-` reads stdin) atomically via rollback journal.
    #[arg(long, value_name = "PATH", conflicts_with = "plan")]
    apply_plan: Option<PathBuf>,
    /// Select a rule or package when running `--plan` or `--apply-plan`.
    #[arg(long = "rule", value_name = "NAME")]
    rules: Vec<String>,
    /// Select checkers. They always run in Ruff, xpd, ty order.
    #[arg(long, value_enum, value_delimiter = ',', default_value = "ruff,xpd,ty")]
    tools: Vec<FixTool>,
    /// Skip Ruff formatting of files changed by a fix.
    #[arg(long)]
    no_format: bool,
    /// Report any selected tool's issues with exit code 1, without writing fixes or formatting.
    #[arg(long)]
    check: bool,
    /// Exit 1 after applying fixes if a remaining issue meets this severity.
    #[arg(long, value_enum, default_value = "error")]
    fail_on: Severity,
    /// Output format. Default: text on a terminal, json otherwise.
    #[arg(long, value_enum)]
    format: Option<Format>,
    /// Maximum worker threads.
    #[arg(short = 'j', long, value_name = "NUM")]
    pub(crate) jobs: Option<NonZeroUsize>,
}

type Snapshot = BTreeMap<PathBuf, [u8; 32]>;

fn snapshot<'a>(paths: impl Iterator<Item = &'a PathBuf>) -> Result<Snapshot> {
    paths
        .map(|p| {
            let bytes = fs::read(p).with_context(|| crate::source::cannot_read(p))?;
            Ok((p.clone(), Sha256::digest(bytes).into()))
        })
        .collect()
}

fn changed(before: &Snapshot, after: &Snapshot) -> Vec<PathBuf> {
    after
        .iter()
        .filter(|(p, hash)| before.get(*p) != Some(*hash))
        .map(|(p, _)| p.clone())
        .collect()
}

#[derive(Debug, Serialize)]
struct Step {
    tool: &'static str,
    status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<&'static str>,
    changed_files: usize,
    remaining: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    fixed: Option<usize>,
    #[serde(skip)]
    failed: bool,
}

impl Step {
    fn completed(tool: &'static str) -> Self {
        Self {
            tool,
            status: "completed",
            reason: None,
            changed_files: 0,
            remaining: 0,
            fixed: None,
            failed: false,
        }
    }

    fn skipped(tool: &'static str) -> Self {
        Self {
            status: "skipped",
            reason: Some("not installed"),
            ..Self::completed(tool)
        }
    }
}

fn executable(tool: Tool, root: &Path) -> Result<Option<PathBuf>> {
    let checker = Checker::find(tool, root);
    if let Some(error) = checker.probe_error {
        anyhow::bail!("{error}");
    }
    Ok(checker.installed.map(|installed| installed.path))
}

fn external_step(
    tool: Tool,
    binary: Option<&Path>,
    files: &[PathBuf],
    options: &FixOptions,
) -> Result<Step> {
    let Some(binary) = binary else {
        return Ok(Step::skipped(tool.name()));
    };
    let mut args = vec!["check"];
    if tool == Tool::Ruff {
        args.extend(["--no-cache", "--no-fix-only", "--output-format", "json"]);
        args.push(if options.check { "--no-fix" } else { "--fix" });
        args.push(if options.unsafe_fixes {
            "--unsafe-fixes"
        } else {
            "--no-unsafe-fixes"
        });
    } else {
        args.extend(["--output-format", "concise", "--color", "never"]);
        if !options.check && !files.is_empty() {
            let help = Command::new(binary).args(["check", "--help"]).output()?;
            ensure!(
                help.status.success(),
                "ty check --help failed: {}",
                String::from_utf8_lossy(&help.stderr)
            );
            if String::from_utf8_lossy(&help.stdout)
                .split_whitespace()
                .any(|word| word == "--fix")
            {
                args.push("--fix");
            }
        }
    }
    let mut step = Step::completed(tool.name());
    for batch in files.chunks(64) {
        let output = Command::new(binary)
            .args(&args)
            .arg("--")
            .args(batch)
            .output()
            .with_context(|| format!("could not start {}", binary.display()))?;
        ensure!(
            matches!(output.status.code(), Some(0 | 1)),
            "{} check failed ({}): {}",
            tool.name(),
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
        if tool == Tool::Ruff {
            let diagnostics: Vec<Value> =
                serde_json::from_slice(&output.stdout).context("invalid Ruff JSON diagnostics")?;
            step.remaining += diagnostics.len();
            step.failed |= !diagnostics.is_empty();
        } else {
            let text = String::from_utf8_lossy(&output.stdout);
            let mut recognized = 0;
            for severity in text.lines().filter_map(ty_severity) {
                recognized += 1;
                step.failed |= options.check || severity >= options.fail_on;
            }
            ensure!(
                output.status.success() || recognized > 0,
                "unrecognized ty diagnostics: {text} {}",
                String::from_utf8_lossy(&output.stderr)
            );
            step.remaining += recognized;
        }
    }
    Ok(step)
}

/// Concise ty diagnostics place the severity before or after the location, depending on version.
fn ty_severity(line: &str) -> Option<Severity> {
    line.split_whitespace().find_map(|word| {
        let (level, _) = word.split_once('[')?;
        Severity::parse(level).ok()
    })
}

fn xpd_step(root: &Path, files: &[PathBuf], options: &FixOptions) -> Result<Step> {
    let allowed = if options.unsafe_fixes {
        Applicability::Unsafe
    } else {
        Applicability::Safe
    };
    let (workspace, scanned) = Workspace::scan_check_with_fix(
        root.to_owned(),
        None,
        &Filters::default(),
        files,
        (!options.check).then_some(allowed),
    )?;
    let count = scanned.fixed;
    let report = if options.workspace && !options.check && !files.is_empty() {
        workspace.fix_workspace(files, count)?
    } else {
        workspace.check_report(scanned, count)?
    };
    ensure!(
        report.skipped == 0,
        "xpd could not scan {} files",
        report.skipped
    );
    Ok(Step {
        fixed: Some(report.fixed),
        remaining: report.issues.len(),
        failed: if options.check {
            !report.issues.is_empty()
        } else {
            report.has_issues_from(options.fail_on)
        },
        ..Step::completed("xpd")
    })
}

fn format_step(ruff: Option<&Path>, touched: &[PathBuf]) -> Result<Step> {
    let Some(binary) = ruff else {
        return Ok(Step::skipped("ruff format"));
    };
    for batch in touched.chunks(64) {
        let output = Command::new(binary)
            .args(["format", "--no-cache", "--"])
            .args(batch)
            .output()?;
        ensure!(
            output.status.success(),
            "ruff format failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr)
        );
    }
    Ok(Step::completed("ruff format"))
}

fn run_plan(root: &Path, options: &FixOptions) -> Result<ExitCode> {
    let filters = Filters {
        rules: options.rules.clone(),
        severity: None,
    };
    let bundle = crate::rewrite::plan::collect_plans(root, None, &filters, &options.paths)?;
    match options.format.unwrap_or(Format::Json) {
        Format::Json => println!("{}", serde_json::to_string_pretty(&bundle)?),
        Format::Text => {
            println!("{} fix plan(s) found", bundle.total_plans);
            for item in &bundle.plans {
                println!(
                    "{}:{}:{} [{}] ({}) id={}",
                    item.file.display(),
                    item.line,
                    item.column,
                    item.rule,
                    item.kind,
                    item.plan_id
                );
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn run_apply_plan(
    root: &Path,
    plan_path: &Path,
    options: &FixOptions,
    default_format: Format,
) -> Result<ExitCode> {
    let raw = if plan_path == Path::new("-") {
        use std::io::Read as _;
        let mut buf = String::new();
        std::io::stdin().read_to_string(&mut buf)?;
        buf
    } else {
        fs::read_to_string(plan_path)
            .with_context(|| format!("cannot read plan answers {}", plan_path.display()))?
    };
    let bundle: crate::rewrite::plan::AnswerBundle =
        serde_json::from_str(&raw).context("invalid plan answers JSON")?;
    let filters = Filters {
        rules: options.rules.clone(),
        severity: None,
    };
    let report =
        crate::rewrite::plan_apply::apply_answers(root, None, &filters, &options.paths, &bundle)?;
    match options.format.unwrap_or(default_format) {
        Format::Json => println!("{}", serde_json::to_string_pretty(&report)?),
        Format::Text => {
            println!(
                "Applied {} plan(s) across {} file(s)",
                report.applied, report.files_changed
            );
        }
    }
    Ok(ExitCode::SUCCESS)
}

pub(crate) fn run(options: &FixOptions, default_format: Format) -> Result<ExitCode> {
    let root = std::env::current_dir()?;
    if options.plan {
        return run_plan(&root, options);
    }
    if let Some(plan_path) = &options.apply_plan {
        return run_apply_plan(&root, plan_path, options, default_format);
    }
    let files = crate::source::python_files(&options.paths)?;
    let mut tracked = files
        .iter()
        .map(fs::canonicalize)
        .collect::<std::io::Result<Vec<_>>>()?;
    if options.workspace
        && !options.check
        && options.tools.contains(&FixTool::Xpd)
        && !files.is_empty()
    {
        let project = crate::rewrite::workspace::project_root(&root, &files)?;
        tracked.extend(crate::rewrite::files::collect_python_files(&project)?);
        tracked.sort();
        tracked.dedup();
    }
    let original = snapshot(tracked.iter())?;
    let mut previous = original.clone();
    let mut steps = Vec::new();
    let format_files = !options.no_format && !options.check;
    let ruff = if options.tools.contains(&FixTool::Ruff) || format_files {
        executable(Tool::Ruff, &root)?
    } else {
        None
    };
    for tool in [FixTool::Ruff, FixTool::Xpd, FixTool::Ty] {
        if !options.tools.contains(&tool) {
            continue;
        }
        let mut step = match tool {
            FixTool::Ruff => external_step(Tool::Ruff, ruff.as_deref(), &files, options)?,
            FixTool::Xpd => xpd_step(&root, &files, options)?,
            FixTool::Ty => external_step(
                Tool::Ty,
                executable(Tool::Ty, &root)?.as_deref(),
                &files,
                options,
            )?,
        };
        if !options.check && step.reason.is_none() {
            let next = snapshot(tracked.iter())?;
            step.changed_files = changed(&previous, &next).len();
            previous = next;
        }
        steps.push(step);
    }
    let touched = changed(&original, &previous);
    if format_files {
        let mut step = format_step(ruff.as_deref(), &touched)?;
        for (path, hash) in snapshot(touched.iter())? {
            step.changed_files += usize::from(previous.insert(path, hash) != Some(hash));
        }
        steps.push(step);
    }
    let count = changed(&original, &previous).len();
    match options.format.unwrap_or(default_format) {
        Format::Json => println!("{}", json!({ "tools": steps, "changed_files": count })),
        Format::Text => {
            for step in &steps {
                if let Some(reason) = step.reason {
                    println!("{}: skipped ({reason})", step.tool);
                } else {
                    println!(
                        "{}: {} files changed, {} issues remaining",
                        step.tool, step.changed_files, step.remaining
                    );
                }
            }
            println!("{count} files changed");
        }
    }
    Ok(if steps.iter().any(|step| step.failed) {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}
