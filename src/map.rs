//! Deterministic structural codebase map for `xpd map`.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::Result;
use ast_grep_language::SupportLang;
use rayon::prelude::*;
use schemars::JsonSchema;
use serde::Serialize;
use xpd_python::SyntaxView;
use xpd_rules::steps;

use crate::output::Format;
use crate::repo_tree::gix_source::Listing;
use crate::repo_tree::{self, Tree};
use crate::service::Session;
use crate::source;
use crate::untangle::{self, PythonMapFile};

/// Options controlling `xpd map`.
#[derive(Debug)]
pub(crate) struct MapOptions {
    pub(crate) paths: Vec<PathBuf>,
    pub(crate) oversized_lines: usize,
}

/// Oversized Python module reported in `MapLeads`.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct OversizedModule {
    pub(crate) path: String,
    pub(crate) lines: usize,
    pub(crate) statements: usize,
}

/// High-leverage structural cleanup leads summarized at the top of `xpd map`.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct MapLeads {
    pub(crate) oversized_threshold_lines: usize,
    pub(crate) oversized: Vec<OversizedModule>,
    pub(crate) orphaned: Vec<String>,
    pub(crate) single_use: Vec<String>,
    pub(crate) cycles: Vec<Vec<String>>,
    pub(crate) duplicates: Vec<String>,
}

/// One step of a pandas pipeline in `xpd map`.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct PipelineStep {
    /// The function name, or the chain link as called, as in `.assign(gross)`.
    pub(crate) name: String,
    /// `function` for a module function, `link` for one `.assign(...)` call of a method chain.
    pub(crate) kind: &'static str,
    pub(crate) line: usize,
    /// The columns the step reads by name.
    pub(crate) reads: Vec<String>,
    /// The columns the step adds by name.
    pub(crate) columns: Vec<String>,
    /// The step also reads or adds columns whose names the file computes.
    pub(crate) computed: bool,
}

/// Columns that one step adds and a later step reads.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct PipelineLink {
    pub(crate) from: String,
    pub(crate) to: String,
    pub(crate) columns: Vec<String>,
}

/// A pandas pipeline of steps, read from the source without running it.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct PipelineMap {
    /// The function that runs the steps, or the name a module statement assigns its chain to.
    pub(crate) name: String,
    pub(crate) file: String,
    pub(crate) line: usize,
    /// The steps in the order they run.
    pub(crate) steps: Vec<PipelineStep>,
    pub(crate) links: Vec<PipelineLink>,
    /// The columns the steps read that no earlier step adds: the `columns=` list to read.
    pub(crate) source: Vec<String>,
    /// Whether `source` holds every column read. False when a step computes column names.
    pub(crate) source_complete: bool,
    /// Steps that share no column with another step, so they can run anywhere.
    pub(crate) free: Vec<String>,
}

impl PipelineMap {
    fn new(file: &str, pipeline: &steps::Pipeline) -> Self {
        Self {
            name: pipeline.name.clone(),
            file: file.to_owned(),
            line: pipeline.line,
            steps: pipeline
                .steps
                .iter()
                .map(|step| PipelineStep {
                    name: step.name.clone(),
                    kind: step.kind.as_str(),
                    line: step.line,
                    reads: step.reads.clone(),
                    columns: step.writes.clone(),
                    computed: step.computed,
                })
                .collect(),
            links: pipeline
                .links
                .iter()
                .map(|link| PipelineLink {
                    from: link.from.clone(),
                    to: link.to.clone(),
                    columns: link.columns.clone(),
                })
                .collect(),
            source: pipeline.source.clone(),
            source_complete: pipeline.source_is_complete(),
            free: pipeline
                .free_steps()
                .into_iter()
                .map(str::to_owned)
                .collect(),
        }
    }
}

/// Complete JSON report emitted by `xpd map --format json`.
#[derive(Debug, Serialize, JsonSchema)]
pub(crate) struct CodebaseMap {
    pub(crate) schema_version: u32,
    pub(crate) paths: Vec<String>,
    pub(crate) total_files: usize,
    pub(crate) total_lines: usize,
    pub(crate) total_statements: usize,
    pub(crate) files: Vec<PythonMapFile>,
    pub(crate) leads: MapLeads,
    /// pandas pipelines of steps, with the columns each step reads and adds.
    pub(crate) pipelines: Vec<PipelineMap>,
}

impl Session {
    /// Describes the structure of the Python files in the paths of `options`. The map reads no
    /// rules, so the config and the filters of the session do not change it.
    pub(crate) fn map(&self, options: &MapOptions) -> Result<CodebaseMap> {
        let root = self.root.as_path();
        let resolved_paths: Vec<PathBuf> = options
            .paths
            .iter()
            .map(|path| {
                let joined = root.join(path);
                fs::canonicalize(&joined).unwrap_or(joined)
            })
            .collect();
        let first_path = resolved_paths.first().map_or(root, PathBuf::as_path);
        let top = repo_tree::git_repository(first_path);
        let tree = Tree {
            top: top.as_deref(),
            shown_from: Some(root),
        };
        let listing = Listing::of(&resolved_paths, tree, top.as_deref(), "HEAD")?;

        let mut py_files = source::files_under(root, &options.paths, source::is_python)?;
        py_files.sort();
        py_files.dedup();

        let read: Vec<(untangle::WorkspaceFileFacts, Vec<PipelineMap>)> = py_files
            .par_iter()
            .filter_map(|path| {
                let disk = root.join(path);
                let text = fs::read_to_string(&disk).ok()?;
                let abs = fs::canonicalize(&disk).unwrap_or(disk);
                let shown = display_path(&abs, root, path, &options.paths);
                let tracked = tree
                    .top
                    .and_then(|git_root| abs.strip_prefix(git_root).ok())
                    .map(|rel| rel.to_string_lossy().replace('\\', "/"));
                let syntax_root = crate::syntax::parse(&text);
                let pipelines = steps::read_parsed(SyntaxView::parse(&text).root(&text))
                    .iter()
                    .map(|pipeline| PipelineMap::new(&shown, pipeline))
                    .collect();
                let facts = untangle::extract_workspace_file_with_root(
                    shown,
                    tracked,
                    abs,
                    SupportLang::Python,
                    &text,
                    Some(&syntax_root),
                    tree,
                    &listing,
                );
                Some((facts, pipelines))
            })
            .collect();
        let (facts, pipelines): (Vec<_>, Vec<Vec<PipelineMap>>) = read.into_iter().unzip();

        let snapshot = untangle::python_map_snapshot(facts, &listing);
        let total_files = snapshot.files.len();
        let total_lines: usize = snapshot.files.iter().map(|file| file.lines).sum();
        let total_statements: usize = snapshot.files.iter().map(|file| file.statements).sum();

        let mut oversized: Vec<OversizedModule> = snapshot
            .files
            .iter()
            .filter(|file| file.lines > options.oversized_lines)
            .map(|file| OversizedModule {
                path: file.path.clone(),
                lines: file.lines,
                statements: file.statements,
            })
            .collect();
        oversized.sort_by(|a, b| b.lines.cmp(&a.lines).then_with(|| a.path.cmp(&b.path)));

        Ok(CodebaseMap {
            schema_version: 1,
            paths: options
                .paths
                .iter()
                .map(|path| path.display().to_string())
                .collect(),
            total_files,
            total_lines,
            total_statements,
            files: snapshot.files,
            leads: MapLeads {
                oversized_threshold_lines: options.oversized_lines,
                oversized,
                orphaned: snapshot.orphaned,
                single_use: snapshot.single_use,
                cycles: snapshot.cycles,
                duplicates: snapshot.duplicates,
            },
            pipelines: pipelines.into_iter().flatten().collect(),
        })
    }
}

impl MapOptions {
    /// Scans Python files under `self.paths` and prints a deterministic structural map.
    pub(crate) fn run(self, format: Format) -> Result<ExitCode> {
        let report = Session::new(std::env::current_dir()?).map(&self)?;

        match format {
            Format::Json => println!("{}", serde_json::to_string(&report)?),
            Format::Text => print!("{}", format_text(&report)),
        }
        Ok(ExitCode::SUCCESS)
    }
}

fn display_path(abs: &Path, root: &Path, raw: &Path, roots: &[PathBuf]) -> String {
    if roots.len() == 1
        && let Some(first) = roots.first()
        && let Ok(first_abs) = fs::canonicalize(if first.is_absolute() {
            first.clone()
        } else {
            root.join(first)
        })
        && first_abs.is_dir()
        && let Ok(rel) = abs.strip_prefix(&first_abs)
    {
        return rel.to_string_lossy().replace('\\', "/");
    }
    if let Ok(rel) = abs.strip_prefix(root) {
        return rel.to_string_lossy().replace('\\', "/");
    }
    raw.to_string_lossy().replace('\\', "/")
}

fn format_importer_label(file_path: &str, importer_path: &str) -> String {
    let file_dir = Path::new(file_path).parent();
    let imp_dir = Path::new(importer_path).parent();
    if file_dir == imp_dir
        && let Some(stem) = Path::new(importer_path)
            .file_stem()
            .and_then(|s| s.to_str())
    {
        return stem.to_owned();
    }
    importer_path
        .strip_suffix(".py")
        .unwrap_or(importer_path)
        .to_owned()
}

fn format_text(report: &CodebaseMap) -> String {
    let mut out = String::new();
    let scope = report.paths.join(", ");
    let _ = writeln!(
        out,
        "Scope: {scope} ({} Python files, {} lines, {} statements)",
        report.total_files, report.total_lines, report.total_statements
    );
    format_leads(&mut out, &report.leads);
    format_file_tree(&mut out, &report.files);
    format_pipelines(&mut out, &report.pipelines);
    out
}

fn format_pipelines(out: &mut String, pipelines: &[PipelineMap]) {
    if pipelines.is_empty() {
        return;
    }
    out.push_str("\nPipelines (step: reads -> adds):\n");
    for pipeline in pipelines {
        let _ = writeln!(out, "{}:{} {}", pipeline.file, pipeline.line, pipeline.name);
        for step in &pipeline.steps {
            let _ = writeln!(
                out,
                "  {:>4} {}: {} -> {}{}",
                step.line,
                step.name,
                step.reads.join(", "),
                step.columns.join(", "),
                if step.computed {
                    " (+ computed names)"
                } else {
                    ""
                }
            );
        }
        let complete = if pipeline.source_complete {
            ""
        } else {
            " (incomplete)"
        };
        let _ = writeln!(out, "  source{complete}: {}", pipeline.source.join(", "));
    }
}

fn format_leads(out: &mut String, leads: &MapLeads) {
    let has_leads = !leads.oversized.is_empty()
        || !leads.orphaned.is_empty()
        || !leads.single_use.is_empty()
        || !leads.cycles.is_empty()
        || !leads.duplicates.is_empty();
    if !has_leads {
        return;
    }
    out.push_str("\nCleanup leads:\n");
    if !leads.oversized.is_empty() {
        let names: Vec<String> = leads
            .oversized
            .iter()
            .map(|item| format!("{} ({}L)", item.path, item.lines))
            .collect();
        let _ = writeln!(
            out,
            "  oversized (>{}L): {}",
            leads.oversized_threshold_lines,
            names.join(", ")
        );
    }
    if !leads.orphaned.is_empty() {
        let _ = writeln!(
            out,
            "  orphaned ({}): {}",
            leads.orphaned.len(),
            leads.orphaned.join(", ")
        );
    }
    if !leads.single_use.is_empty() {
        let _ = writeln!(
            out,
            "  single-use ({}): {}",
            leads.single_use.len(),
            leads.single_use.join(", ")
        );
    }
    if !leads.cycles.is_empty() {
        let groups: Vec<String> = leads
            .cycles
            .iter()
            .map(|group| format!("[{}]", group.join(" <-> ")))
            .collect();
        let _ = writeln!(
            out,
            "  cycles ({}): {}",
            leads.cycles.len(),
            groups.join("; ")
        );
    }
    if !leads.duplicates.is_empty() {
        let _ = writeln!(out, "  duplicates ({}):", leads.duplicates.len());
        for message in &leads.duplicates {
            let _ = writeln!(out, "    - {message}");
        }
    }
}

fn format_file_tree(out: &mut String, files: &[PythonMapFile]) {
    out.push_str("\nFile tree (run = __main__, ← = direct importers):\n");
    let mut by_dir: BTreeMap<String, Vec<&PythonMapFile>> = BTreeMap::new();
    for file in files {
        let dir = Path::new(&file.path)
            .parent()
            .and_then(|parent| parent.to_str())
            .filter(|parent| !parent.is_empty())
            .unwrap_or(".")
            .to_owned();
        by_dir.entry(dir).or_default().push(file);
    }

    for (dir, dir_files) in &by_dir {
        let _ = writeln!(out, "{dir}/ ({} files)", dir_files.len());
        let name_width = dir_files
            .iter()
            .map(|file| {
                Path::new(&file.path)
                    .file_name()
                    .and_then(|name| name.to_str())
                    .map_or(file.path.len(), str::len)
            })
            .max()
            .unwrap_or(12)
            .clamp(12, 36);
        for (idx, file) in dir_files.iter().enumerate() {
            let branch = if idx + 1 == dir_files.len() {
                "└──"
            } else {
                "├──"
            };
            let name = Path::new(&file.path)
                .file_name()
                .and_then(|part| part.to_str())
                .unwrap_or(&file.path);
            let mut tags = Vec::new();
            if let Some(doc) = &file.doc {
                tags.push(doc.clone());
            }
            if file.run {
                tags.push("run".to_owned());
            }
            if file.facade {
                tags.push("facade".to_owned());
            }
            if !file.importers.is_empty() {
                let labels: Vec<String> = file
                    .importers
                    .iter()
                    .map(|importer| format_importer_label(&file.path, importer))
                    .collect();
                tags.push(format!("← {}", labels.join(", ")));
            }
            let suffix = if tags.is_empty() {
                String::new()
            } else {
                format!(" | {}", tags.join(" | "))
            };
            let _ = writeln!(
                out,
                "  {branch} {name:<name_width$} {:>4}L ({:>3}s){suffix}",
                file.lines, file.statements
            );
        }
    }
}
