use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::process::{Command, ExitCode};
use std::{env, fs};

use anyhow::{Context, Result, bail};
use clap::{Subcommand, ValueEnum};
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::index::{Entry, Index, Kind};
use crate::output::Format;

const RUNNER: &str = include_str!("../py/animate.py");
const WORKER: &str = include_str!("../py/animation_worker.py");
const SEQUENCE: &str = include_str!("../skills/xpd-animate/examples/sequence.py");
const MANIMGX_INDEX: &str = include_str!("../indexes/specialized/manimgx.json");

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(crate) enum Recipe {
    Sequence,
    Chart,
    Math,
    Geometry,
    Sorting,
    #[value(name = "three_d")]
    ThreeD,
}

#[derive(Clone, Copy, Debug, ValueEnum)]
pub(crate) enum Profile {
    Draft,
    Preview,
    Final,
    Still,
}

#[derive(Debug, Subcommand)]
pub(crate) enum Animation {
    #[command(flatten)]
    Workflow(crate::animate_workflow::Workflow),
    /// Show the offline animation workflow or print an editable `ManimGX` example.
    Guide {
        #[arg(value_enum)]
        recipe: Option<Recipe>,
    },
    /// List `ManimGX` module families or compare every sibling primitive in one family side by side.
    Catalog {
        /// Family module or suffix, such as `motion`, `easing`, `timeline`, `shapes`, `plotting`, or `three_d`.
        family: Option<String>,
        /// Print machine-readable JSON instead of text.
        #[arg(long)]
        json: bool,
    },
    /// Check the managed `ManimGX` Python runtime.
    Doctor {
        #[arg(long)]
        json: bool,
    },
    /// Install and verify the pinned `ManimGX` runtime in a managed uv virtual environment.
    Setup,
    /// Inspect a `ManimGX` scene without video: timeline, annotated storyboard, and 2D layout checks.
    Inspect {
        file: PathBuf,
        scene: String,
        /// Seconds from the start or `end`; repeat or separate with commas.
        #[arg(short, long = "time")]
        time: Vec<String>,
        /// Include an additional project-relative file, such as a helper, image or data file.
        #[arg(long)]
        asset: Vec<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Render a named `ManimGX` scene. Use "-" to read a JSON source bundle from stdin.
    Render {
        file: PathBuf,
        scene: String,
        /// Draft at 480p15, preview at 1080p60, final at 4K60, or a 720p still.
        #[arg(long, value_enum, default_value = "preview")]
        profile: Profile,
        /// Include an additional project-relative file, such as a helper, image or data file.
        #[arg(long)]
        asset: Vec<PathBuf>,
        /// Render again without reusing a cached artifact.
        #[arg(long)]
        no_cache: bool,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Serialize)]
struct FamilySummary {
    module: String,
    short_name: String,
    symbols: usize,
}

#[derive(Debug, Serialize)]
struct CatalogOverview {
    version: String,
    total_symbols: usize,
    families: Vec<FamilySummary>,
}

#[derive(Debug, Serialize)]
struct CatalogSymbol {
    name: String,
    defined_in: String,
    callable: String,
    parameters: Vec<String>,
    summary: String,
}

#[derive(Debug, Serialize)]
struct CatalogFamilyResult {
    version: String,
    query: String,
    modules: Vec<String>,
    symbols: Vec<CatalogSymbol>,
}

fn materialize_script(name: &str, contents: &str) -> Result<PathBuf> {
    let digest = Sha256::digest(contents.as_bytes());
    let mut hash = String::with_capacity(16);
    for byte in &digest[..8] {
        let _ = write!(hash, "{byte:02x}");
    }
    let dir = crate::embed::cache_folder()
        .unwrap_or_else(|_| env::temp_dir().join("xpd"))
        .join("animate-scripts");
    fs::create_dir_all(&dir).with_context(|| format!("cannot create {}", dir.display()))?;
    let path = dir.join(format!("{name}-{hash}.py"));
    if path.is_file() {
        return Ok(path);
    }
    let temp = dir.join(format!("{name}-{hash}.{}.tmp", std::process::id()));
    fs::write(&temp, contents).with_context(|| format!("cannot write {}", temp.display()))?;
    if let Err(error) = fs::rename(&temp, &path) {
        let _ = fs::remove_file(&temp);
        if !path.is_file() {
            return Err(error)
                .with_context(|| format!("cannot move {} to {}", temp.display(), path.display()));
        }
    }
    Ok(path)
}

pub(crate) fn runner() -> Result<Command> {
    let sibling = if cfg!(windows) {
        "python.exe"
    } else {
        "python"
    };
    let fallback = if cfg!(windows) { "python" } else { "python3" };
    let python = env::current_exe()
        .and_then(fs::canonicalize)
        .ok()
        .map(|exe| exe.with_file_name(sibling))
        .filter(|python| python.is_file())
        .unwrap_or_else(|| PathBuf::from(fallback));
    let runner_path = materialize_script("animate", RUNNER)?;
    let worker_path = materialize_script("animation_worker", WORKER)?;
    let mut child = Command::new(python);
    child.arg("-I").arg(runner_path).arg(worker_path);
    Ok(child)
}

impl Animation {
    pub(crate) fn run(self) -> Result<ExitCode> {
        let child = match self {
            Self::Workflow(workflow) => return workflow.run(),
            Self::Catalog { family, json } => {
                return run_catalog(
                    family.as_deref(),
                    if json { Format::Json } else { Format::Text },
                );
            }
            Self::Guide { recipe } => {
                let text = match recipe {
                    None => include_str!("../skills/xpd-animate/SKILL.md"),
                    Some(Recipe::Sequence) => SEQUENCE,
                    Some(Recipe::Chart) => include_str!("../skills/xpd-animate/examples/chart.py"),
                    Some(Recipe::Math) => include_str!("../skills/xpd-animate/examples/math.py"),
                    Some(Recipe::Geometry) => {
                        include_str!("../skills/xpd-animate/examples/geometry.py")
                    }
                    Some(Recipe::Sorting) => {
                        include_str!("../skills/xpd-animate/examples/sorting.py")
                    }
                    Some(Recipe::ThreeD) => {
                        include_str!("../skills/xpd-animate/examples/three_d.py")
                    }
                };
                return Ok(crate::output::print_out(text));
            }
            Self::Doctor { json } => {
                let mut child = runner()?;
                child.arg("doctor");
                if json {
                    child.arg("--json");
                }
                child
            }
            Self::Setup => {
                let mut child = runner()?;
                child.arg("setup");
                child
            }
            Self::Inspect {
                file,
                scene,
                time,
                asset,
                json,
            } => {
                let mut child = runner()?;
                child.arg("inspect");
                if json {
                    child.arg("--json");
                }
                for spec in time {
                    child.arg("--time").arg(spec);
                }
                for path in asset {
                    child.arg("--asset").arg(path);
                }
                child.arg("--").arg(file).arg(scene);
                child
            }
            Self::Render {
                file,
                scene,
                profile,
                asset,
                no_cache,
                json,
            } => {
                let mut child = runner()?;
                let profile = match profile {
                    Profile::Draft => "draft",
                    Profile::Preview => "preview",
                    Profile::Final => "final",
                    Profile::Still => "still",
                };
                child.args(["render", "--profile", profile]);
                if json {
                    child.arg("--json");
                }
                if no_cache {
                    child.arg("--no-cache");
                }
                for path in asset {
                    child.arg("--asset").arg(path);
                }
                child.arg("--").arg(file).arg(scene);
                child
            }
        };
        run(child)
    }
}

fn entry_module(entry: &Entry) -> &str {
    entry.defined_in.as_deref().unwrap_or(&entry.package)
}

fn short_family_name(module: &str) -> &str {
    module.rsplit('.').next().unwrap_or(module)
}

fn first_line(text: &str) -> String {
    text.split("\n\n")
        .next()
        .unwrap_or("")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn matches_family(module: &str, query: &str) -> bool {
    let module_lower = module.to_ascii_lowercase();
    let query_lower = query.trim().to_ascii_lowercase();
    if module_lower == query_lower {
        return true;
    }
    if module_lower.ends_with(&format!(".{query_lower}")) {
        return true;
    }
    module_lower
        .split('.')
        .any(|segment| segment == query_lower)
}

fn print_catalog_overview(
    version: String,
    total_symbols: usize,
    grouped: &BTreeMap<&str, Vec<&Entry>>,
    format: Format,
) -> Result<ExitCode> {
    let families: Vec<FamilySummary> = grouped
        .iter()
        .map(|(&module, entries)| FamilySummary {
            module: module.to_owned(),
            short_name: short_family_name(module).to_owned(),
            symbols: entries.len(),
        })
        .collect();
    let overview = CatalogOverview {
        version,
        total_symbols,
        families,
    };
    match format {
        Format::Json => println!("{}", serde_json::to_string(&overview)?),
        Format::Text => {
            println!(
                "ManimGX {} Module Index ({} symbols across {} modules):",
                overview.version,
                overview.total_symbols,
                overview.families.len()
            );
            for row in &overview.families {
                println!(
                    "  {:<42} {:>3} symbols  (query: {})",
                    row.module, row.symbols, row.short_name
                );
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn run_catalog(family: Option<&str>, format: Format) -> Result<ExitCode> {
    let index: Index =
        serde_json::from_str(MANIMGX_INDEX).context("cannot parse bundled ManimGX index")?;
    let mut grouped: BTreeMap<&str, Vec<&Entry>> = BTreeMap::new();
    for entry in index
        .entries
        .iter()
        .filter(|entry| entry.kind == Kind::Symbol)
    {
        grouped.entry(entry_module(entry)).or_default().push(entry);
    }

    let Some(query) = family else {
        return print_catalog_overview(index.version, index.entries.len(), &grouped, format);
    };

    let matched_modules: Vec<&str> = grouped
        .keys()
        .copied()
        .filter(|module| matches_family(module, query))
        .collect();
    if matched_modules.is_empty() {
        let suggestions: Vec<&str> = grouped
            .keys()
            .filter(|module| module.starts_with("manimgx.animation."))
            .map(|module| short_family_name(module))
            .collect();
        bail!(
            "no ManimGX module family matches `{query}`. Try one of: {}, or run `xpd animate catalog` to list all modules.",
            suggestions.join(", ")
        );
    }

    let mut symbols = Vec::new();
    for &module in &matched_modules {
        if let Some(entries) = grouped.get(module) {
            for entry in entries {
                symbols.push(CatalogSymbol {
                    name: entry.name.clone(),
                    defined_in: module.to_owned(),
                    callable: entry
                        .callable
                        .map_or_else(|| "symbol".to_owned(), |kind| kind.as_str().to_owned()),
                    parameters: entry.parameters_written.clone(),
                    summary: first_line(&entry.summary),
                });
            }
        }
    }
    let result = CatalogFamilyResult {
        version: index.version,
        query: query.to_owned(),
        modules: matched_modules.into_iter().map(str::to_owned).collect(),
        symbols,
    };
    match format {
        Format::Json => println!("{}", serde_json::to_string(&result)?),
        Format::Text => {
            println!(
                "ManimGX {} family `{}` ({} symbols across {}):",
                result.version,
                result.query,
                result.symbols.len(),
                result.modules.join(", ")
            );
            for sym in &result.symbols {
                let summary = if sym.summary.is_empty() {
                    "-"
                } else {
                    sym.summary.as_str()
                };
                println!("  {} ({}) [{}]", sym.name, sym.callable, sym.defined_in);
                println!("    {summary}");
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

#[cfg(unix)]
fn run(mut child: Command) -> Result<ExitCode> {
    use std::os::unix::process::CommandExt;

    Err(child.exec()).context("xpd animate needs Python 3.10 or newer on PATH")
}

#[cfg(not(unix))]
fn run(mut child: Command) -> Result<ExitCode> {
    Ok(crate::output::child_exit_code(
        child.status(),
        "xpd animate needs Python 3.10 or newer on PATH",
    ))
}
