//! Deterministic structural maps and pandas pipelines for a Python workspace.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::Result;
use rayon::prelude::*;
use schemars::JsonSchema;
use serde::Serialize;
use xpd_graph::{MapFile, Zone, classify_file_zone};
use xpd_python::SyntaxView;
use xpd_rules::{lookalikes, steps};

use crate::discovery::{Listing, files_under, is_notebook, is_python_or_notebook};
use crate::git_tree::{Tree, git_repository};
use crate::graph::{ExtractedFileFacts, build_python_map_snapshot, python_file_facts};
use crate::notebook::NotebookFile;

/// Oversized Python module reported in `MapLeads`.
#[derive(Debug, Serialize, JsonSchema)]
pub struct OversizedModule {
    pub path: String,
    pub lines: usize,
    pub statements: usize,
}

/// High-leverage structural cleanup leads summarized at the top of `xpd map`.
#[derive(Debug, Serialize, JsonSchema)]
pub struct MapLeads {
    pub oversized_threshold_lines: usize,
    pub oversized: Vec<OversizedModule>,
    pub orphaned: Vec<String>,
    pub single_use: Vec<String>,
    pub cycles: Vec<Vec<String>>,
    pub duplicates: Vec<String>,
}

/// One step of a pandas pipeline in `xpd map`.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PipelineStep {
    /// The function name, or the chain link as called, as in `.assign(gross)`.
    pub name: String,
    /// `function` for a module function, `link` for one `.assign(...)` call of a method chain.
    pub kind: &'static str,
    pub line: usize,
    /// The columns the step reads by name.
    pub reads: Vec<String>,
    /// The columns the step adds by name.
    pub columns: Vec<String>,
    /// The step also reads or adds columns whose names the file computes.
    pub computed: bool,
}

/// Columns that one step adds and a later step reads.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PipelineLink {
    pub from: String,
    pub to: String,
    pub columns: Vec<String>,
}

/// A pandas pipeline of steps, read from the source without running it.
#[derive(Debug, Serialize, JsonSchema)]
pub struct PipelineMap {
    /// The function that runs the steps, or the name a module statement assigns its chain to.
    pub name: String,
    pub file: String,
    pub line: usize,
    /// The steps in the order they run.
    pub steps: Vec<PipelineStep>,
    pub links: Vec<PipelineLink>,
    /// The columns the steps read that no earlier step adds: the `columns=` list to read.
    pub source: Vec<String>,
    /// Whether `source` holds every column read. False when a step computes column names.
    pub source_complete: bool,
    /// Steps that share no column with another step, so they can run anywhere.
    pub free: Vec<String>,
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
#[derive(Debug, Serialize)]
pub struct CodebaseMap {
    pub schema_version: u32,
    pub paths: Vec<String>,
    pub total_files: usize,
    pub total_lines: usize,
    pub total_statements: usize,
    pub files: Vec<MapFile>,
    pub leads: MapLeads,
    /// pandas pipelines of steps, with the columns each step reads and adds.
    pub pipelines: Vec<PipelineMap>,
}

struct MappedFile {
    facts: ExtractedFileFacts,
    shown: String,
    definitions: Vec<lookalikes::Definition>,
    pipelines: Vec<PipelineMap>,
}

/// Includes code cells of notebooks. Markdown and outputs contribute no lines or definitions.
pub fn build_codebase_map(
    root: &Path,
    paths: &[PathBuf],
    oversized_lines: usize,
) -> Result<CodebaseMap> {
    let root = fs::canonicalize(root)?;
    let root = root.as_path();
    let resolved_paths: Vec<_> = paths.iter().map(|path| root.join(path)).collect();
    let first = resolved_paths.first().map_or(root, PathBuf::as_path);
    let scope = if resolved_paths.len() == 1 && first.is_dir() {
        fs::canonicalize(first).ok()
    } else {
        None
    };
    let top = git_repository(first);
    let tree = Tree {
        top: top.as_deref(),
        shown_from: Some(root),
    };
    let listing = Listing::of(&resolved_paths, tree, top.as_deref());
    let mut files = files_under(root, paths, is_python_or_notebook)?;
    files.sort();
    let exists = |path: &Path| listing.exists(path);
    let mapped: Vec<_> = files
        .par_iter()
        .filter_map(|path| {
            let disk = root.join(path);
            let text = fs::read_to_string(&disk).ok()?;
            let absolute = fs::canonicalize(&disk).unwrap_or(disk);
            let shown = display_path(&absolute, root, path, scope.as_deref());
            let tracked = tree.tracked(&absolute);
            let facts = python_file_facts(&shown, tracked.as_deref(), &absolute, &text)?;
            let book;
            let (source, view) = if is_notebook(path) {
                book = NotebookFile::from_json(&text).ok()?;
                (book.source_code(), book.syntax_view())
            } else {
                (text.as_str(), SyntaxView::parse(&text))
            };
            let module = view.root(source);
            let definitions = if classify_file_zone(Path::new(&shown)) == Zone::Production {
                lookalikes::definitions(module)
            } else {
                Vec::new()
            };
            let pipelines = steps::read_parsed(module)
                .iter()
                .map(|p| PipelineMap::new(&shown, p))
                .collect();
            Some(MappedFile {
                facts,
                shown,
                definitions,
                pipelines,
            })
        })
        .collect();
    let inputs: Vec<_> = mapped
        .iter()
        .filter(|file| !file.definitions.is_empty())
        .map(|file| (file.shown.as_str(), file.definitions.as_slice()))
        .collect();
    let duplicates = lookalikes::workspace_duplicate_findings(&inputs, &[])
        .into_iter()
        .map(|item| item.message)
        .collect();
    let (facts, pipelines): (Vec<_>, Vec<_>) = mapped
        .into_iter()
        .map(|file| (file.facts, file.pipelines))
        .unzip();
    let snapshot = build_python_map_snapshot(&facts, &exists, &listing);
    let total_files = snapshot.files.len();
    let total_lines: usize = snapshot.files.iter().map(|file| file.lines).sum();
    let total_statements: usize = snapshot.files.iter().map(|file| file.statements).sum();

    let mut oversized: Vec<OversizedModule> = snapshot
        .files
        .iter()
        .filter(|file| file.lines > oversized_lines)
        .map(|file| OversizedModule {
            path: file.path.clone(),
            lines: file.lines,
            statements: file.statements,
        })
        .collect();
    oversized.sort_by(|a, b| b.lines.cmp(&a.lines).then_with(|| a.path.cmp(&b.path)));

    Ok(CodebaseMap {
        schema_version: 1,
        paths: paths
            .iter()
            .map(|path| path.display().to_string())
            .collect(),
        total_files,
        total_lines,
        total_statements,
        files: snapshot.files,
        leads: MapLeads {
            oversized_threshold_lines: oversized_lines,
            oversized,
            orphaned: snapshot.orphaned,
            single_use: snapshot.single_use,
            cycles: snapshot.cycles,
            duplicates,
        },
        pipelines: pipelines.into_iter().flatten().collect(),
    })
}

fn display_path(abs: &Path, root: &Path, raw: &Path, scope: Option<&Path>) -> String {
    if let Some(dir) = scope
        && let Ok(rel) = abs.strip_prefix(dir)
    {
        return rel.to_string_lossy().replace('\\', "/");
    }
    if let Ok(rel) = abs.strip_prefix(root) {
        return rel.to_string_lossy().replace('\\', "/");
    }
    raw.to_string_lossy().replace('\\', "/")
}
