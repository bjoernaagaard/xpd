//! Deterministic structural codebase map for `xpd map`.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use crate::output::Format;
use crate::service::Session;
use anyhow::Result;
use schemars::JsonSchema;
use serde::Serialize;
use xpd_project::map::{MapLeads, PipelineMap, build_codebase_map};

#[derive(Debug)]
pub(crate) struct MapOptions {
    pub(crate) paths: Vec<PathBuf>,
    pub(crate) oversized_lines: usize,
}

/// Structural metadata for one mapped Python module.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub(crate) struct PythonMapFile {
    pub(crate) path: String,
    pub(crate) zone: &'static str,
    pub(crate) lines: usize,
    pub(crate) statements: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) doc: Option<String>,
    pub(crate) run: bool,
    pub(crate) facade: bool,
    pub(crate) imports: Vec<String>,
    pub(crate) importers: Vec<String>,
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

impl From<xpd_graph::MapFile> for PythonMapFile {
    fn from(file: xpd_graph::MapFile) -> Self {
        Self {
            path: file.path,
            zone: file.zone,
            lines: file.lines,
            statements: file.statements,
            doc: file.doc,
            run: file.run,
            facade: file.facade,
            imports: file.imports,
            importers: file.importers,
        }
    }
}

impl Session {
    /// Describes the structure of the Python files in the paths of `options`. The map reads no
    /// rules, so the config and the filters of the session do not change it.
    pub(crate) fn map(&self, options: &MapOptions) -> Result<CodebaseMap> {
        let map = build_codebase_map(&self.root, &options.paths, options.oversized_lines)?;
        Ok(CodebaseMap {
            schema_version: map.schema_version,
            paths: map.paths,
            total_files: map.total_files,
            total_lines: map.total_lines,
            total_statements: map.total_statements,
            files: map.files.into_iter().map(Into::into).collect(),
            leads: map.leads,
            pipelines: map.pipelines,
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
