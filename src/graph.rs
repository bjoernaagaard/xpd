//! The dataflow of Python files: which node or step reads which, and what does not connect.
//!
//! A file with a pipeline of steps is read as step code, each pipeline on its own. The other
//! files are read as Hamilton modules of one Driver, as `with_modules(a, b)` takes them.
//! Nothing is imported or run, so this needs no Python and no Hamilton.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::graph_diagnostic::Level;
use crate::nodes::{self, NodeDef};
use crate::steps::{self, Pipeline};

/// A name shorter than this is not compared with the node names, because short names such as
/// `x1` and `x2` are one edit apart by design.
const SHORTEST_NAME_TO_COMPARE: usize = 4;

/// One node with the file that defines it.
#[derive(Debug)]
struct Placed {
    file: PathBuf,
    def: NodeDef,
}

/// A finding with the file it is about.
#[derive(Debug)]
struct Problem {
    file: PathBuf,
    line: usize,
    level: Level,
    message: String,
}

/// A name that nodes read and no node defines, so the caller has to pass it.
#[derive(Debug)]
struct ExternalInput {
    name: String,
    /// Every reader has a default for it.
    optional: bool,
    readers: Vec<String>,
}

/// One pipeline of steps with the file that defines it.
#[derive(Debug)]
struct PlacedPipeline {
    file: PathBuf,
    pipeline: Pipeline,
}

/// The dataflow of a set of modules.
#[derive(Debug)]
pub(crate) struct Graph {
    pipelines: Vec<PlacedPipeline>,
    nodes: Vec<Placed>,
    inputs: Vec<ExternalInput>,
    /// Nodes that no other node reads, which are the ends of the dataflow.
    unread: Vec<String>,
    problems: Vec<Problem>,
    /// Number of files that could not be read.
    skipped: usize,
}

impl Graph {
    /// Reads `files` as the modules of one dataflow.
    /// A file that cannot be read is named on stderr and counted as skipped.
    pub(crate) fn read(root: &Path, files: &[PathBuf]) -> Self {
        let mut pipelines = Vec::new();
        let mut nodes = Vec::new();
        let mut problems = Vec::new();
        let mut skipped = 0;
        for file in files {
            let disk = root.join(file);
            let Some(src) = crate::source::read_source(crate::source::File {
                path: file,
                disk: Some(&disk),
            }) else {
                skipped += 1;
                continue;
            };
            let found = steps::read(&src);
            let is_step_code = found.iter().any(Pipeline::runs_functions);
            for mut pipeline in found {
                problems.extend(pipeline.findings.drain(..).map(|found| Problem {
                    file: file.clone(),
                    line: found.line,
                    level: found.level,
                    message: found.message,
                }));
                pipelines.push(PlacedPipeline {
                    file: file.clone(),
                    pipeline,
                });
            }
            // The steps of a pipeline are no Hamilton nodes, unless the file says it is both.
            if is_step_code && !imports_hamilton(&src) {
                continue;
            }
            let module = nodes::read(&src);
            nodes.extend(module.nodes.into_iter().map(|def| Placed {
                file: file.clone(),
                def,
            }));
            problems.extend(module.findings.into_iter().map(|found| Problem {
                file: file.clone(),
                line: found.line,
                level: found.level,
                message: found.message,
            }));
        }
        nodes.sort_by(|a, b| (&a.file, a.def.line).cmp(&(&b.file, b.def.line)));
        problems.extend(defined_twice(&nodes));
        let inputs = external_inputs(&nodes);
        problems.extend(near_misses(&nodes, &inputs));
        problems.sort_by(|a, b| (&a.file, a.line, a.level).cmp(&(&b.file, b.line, b.level)));
        let read: BTreeSet<&str> = nodes
            .iter()
            .flat_map(|n| n.def.inputs.iter().map(|input| input.name.as_str()))
            .collect();
        let unread: BTreeSet<String> = nodes
            .iter()
            .map(|n| n.def.name.as_str())
            .filter(|name| !read.contains(name))
            .map(str::to_owned)
            .collect();
        Self {
            pipelines,
            unread: unread.into_iter().collect(),
            nodes,
            inputs,
            problems,
            skipped,
        }
    }

    /// The number of pipelines of steps and the number of nodes that the files hold.
    pub(crate) fn counts(&self) -> (usize, usize) {
        (self.pipelines.len(), self.nodes.len())
    }

    /// Number of files that could not be read, which `read` named on stderr.
    pub(crate) fn skipped(&self) -> usize {
        self.skipped
    }

    /// The errors and warnings about one file, one line each, for the hook: those of its step
    /// code, and those of its Hamilton nodes when the file imports Hamilton.
    pub(crate) fn edit_lines(src_path: &Path, src: &str) -> Vec<String> {
        let mut found: Vec<_> = steps::read(src)
            .into_iter()
            .flat_map(|pipeline| pipeline.findings)
            .collect();
        if imports_hamilton(src) {
            found.extend(nodes::read(src).findings);
        }
        found.retain(|finding| finding.level != Level::Note);
        found.sort_by_key(|f| (f.line, f.level));
        found
            .iter()
            .map(|f| {
                format!(
                    "{}: {} [graph] {}",
                    place(src_path, f.line),
                    f.level.as_str(),
                    f.message
                )
            })
            .collect()
    }

    pub(crate) fn to_json(&self) -> Value {
        let nodes: Vec<Value> = self
            .nodes
            .iter()
            .map(|node| {
                let inputs: Vec<Value> = node
                    .def
                    .inputs
                    .iter()
                    .map(|input| json!({"name": input.name, "optional": input.optional}))
                    .collect();
                json!({
                    "name": node.def.name,
                    "file": node.file.display().to_string(),
                    "line": node.def.line,
                    "function": node.def.function,
                    "inputs": inputs,
                    "kind": node.def.origin.as_str(),
                    "config": node.def.config,
                })
            })
            .collect();
        let inputs: Vec<Value> = self
            .inputs
            .iter()
            .map(|input| json!({"name": input.name, "optional": input.optional, "readers": input.readers}))
            .collect();
        let problems: Vec<Value> = self
            .problems
            .iter()
            .map(|problem| {
                json!({
                    "file": problem.file.display().to_string(),
                    "line": problem.line,
                    "severity": problem.level.as_str(),
                    "message": problem.message,
                })
            })
            .collect();
        let pipelines: Vec<Value> = self
            .pipelines
            .iter()
            .map(|placed| {
                let pipeline = &placed.pipeline;
                let steps: Vec<Value> = pipeline
                    .steps
                    .iter()
                    .map(|step| {
                        json!({
                            "name": step.name,
                            "kind": step.kind.as_str(),
                            "line": step.line,
                            "reads": step.reads,
                            "columns": step.writes,
                            "computed": step.computed,
                        })
                    })
                    .collect();
                let links: Vec<Value> = pipeline
                    .links
                    .iter()
                    .map(|l| json!({"from": l.from, "to": l.to, "columns": l.columns}))
                    .collect();
                json!({
                    "name": pipeline.name,
                    "file": placed.file.display().to_string(),
                    "line": pipeline.line,
                    "steps": steps,
                    "links": links,
                    "source": pipeline.source,
                    "source_complete": pipeline.source_is_complete(),
                    "free": pipeline.free_steps(),
                })
            })
            .collect();
        json!({"pipelines": pipelines, "nodes": nodes, "inputs": inputs, "unread": self.unread, "problems": problems})
    }
}

/// Whether the source imports the `hamilton` module.
fn imports_hamilton(src: &str) -> bool {
    src.lines().map(str::trim_start).any(|line| {
        ["import hamilton", "from hamilton"].iter().any(|start| {
            line.strip_prefix(start)
                .is_some_and(|rest| rest.starts_with([' ', '.']) || rest.is_empty())
        })
    })
}

fn place(file: &Path, line: usize) -> String {
    format!("{}:{line}", file.display())
}

/// A node name that more than one function defines. Versions under `@config.when` share a
/// name on purpose, because the config picks one of them.
fn defined_twice(nodes: &[Placed]) -> Vec<Problem> {
    let mut by_name: BTreeMap<&str, Vec<&Placed>> = BTreeMap::new();
    for node in nodes {
        by_name.entry(&node.def.name).or_default().push(node);
    }
    let mut problems = Vec::new();
    for (name, defs) in by_name {
        let plain: Vec<&&Placed> = defs.iter().filter(|d| d.def.config.is_none()).collect();
        let versions = defs.len() - plain.len();
        let Some(first) = plain.first() else {
            continue;
        };
        if plain.len() > 1 {
            let places: Vec<String> = plain
                .iter()
                .map(|d| {
                    format!(
                        "{} at {}",
                        d.def.origin.made_by(&d.def.function),
                        place(&d.file, d.def.line)
                    )
                })
                .collect();
            problems.push(Problem {
                file: first.file.clone(),
                line: first.def.line,
                level: Level::Error,
                message: format!(
                    "The node {name} is defined {} times: by {}. Hamilton raises \"Cannot define function {name} more than once\" when the Driver is built.",
                    plain.len(),
                    places.join(", and by ")
                ),
            });
        } else if versions > 0 {
            problems.push(Problem {
                file: first.file.clone(),
                line: first.def.line,
                level: Level::Error,
                message: format!(
                    "The node {name} has this def and a @config.when version. When the config selects the version, Hamilton raises \"Cannot define function {name} more than once\". Put this def under @config.when_not, as {name}__default."
                ),
            });
        }
    }
    problems
}

/// The names that nodes read and no node defines.
fn external_inputs(nodes: &[Placed]) -> Vec<ExternalInput> {
    let defined: BTreeSet<&str> = nodes.iter().map(|n| n.def.name.as_str()).collect();
    let mut found: BTreeMap<&str, ExternalInput> = BTreeMap::new();
    for node in nodes {
        for input in &node.def.inputs {
            if defined.contains(input.name.as_str()) {
                continue;
            }
            let entry = found.entry(&input.name).or_insert_with(|| ExternalInput {
                name: input.name.clone(),
                optional: true,
                readers: Vec::new(),
            });
            entry.optional &= input.optional;
            if !entry.readers.contains(&node.def.name) {
                entry.readers.push(node.def.name.clone());
            }
        }
    }
    found.into_values().collect()
}

/// An input one edit away from a node name is likely a typing error. Hamilton reports it only
/// at execute, as a required input that nobody passed.
fn near_misses(nodes: &[Placed], inputs: &[ExternalInput]) -> Vec<Problem> {
    let names: BTreeSet<&str> = nodes.iter().map(|n| n.def.name.as_str()).collect();
    let mut problems = Vec::new();
    for input in inputs {
        if input.name.chars().count() < SHORTEST_NAME_TO_COMPARE {
            continue;
        }
        // A trailing underscore is a way to name an input after a node on purpose.
        let Some(near) = names.iter().find(|name| {
            one_edit_apart(&input.name, name) && input.name.trim_end_matches('_') != **name
        }) else {
            continue;
        };
        for reader in nodes
            .iter()
            .filter(|n| n.def.inputs.iter().any(|i| i.name == input.name))
        {
            problems.push(Problem {
                file: reader.file.clone(),
                line: reader.def.line,
                level: Level::Warning,
                message: format!(
                    "{} reads {}, which no function defines and which is one edit from the node {near}. If it is a typing error, Hamilton raises \"Required input {} not provided\" at execute.",
                    reader.def.name, input.name, input.name
                ),
            });
        }
    }
    problems
}

/// Whether one changed, added, removed or swapped character turns `a` into `b`.
fn one_edit_apart(a: &str, b: &str) -> bool {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let (short, long) = if a.len() <= b.len() {
        (&a, &b)
    } else {
        (&b, &a)
    };
    let prefix = short
        .iter()
        .zip(long.iter())
        .take_while(|(x, y)| x == y)
        .count();
    match long.len() - short.len() {
        0 => {
            let rest_equal = |from: usize| short[from..] == long[from..];
            prefix < short.len()
                && (rest_equal(prefix + 1)
                    || (prefix + 1 < short.len()
                        && short[prefix] == long[prefix + 1]
                        && short[prefix + 1] == long[prefix]
                        && rest_equal(prefix + 2)))
        }
        1 => short[prefix..] == long[prefix + 1..],
        _ => false,
    }
}
