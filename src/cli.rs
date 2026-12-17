//! The command line: its arguments, and what each command prints and exits with.

use std::ffi::OsString;
use std::io::{self, IsTerminal, Write as _};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use crate::severity::Severity;
use anyhow::{Context, Result};
use clap::{CommandFactory, Parser, Subcommand, ValueEnum};
use clap_complete::Generator;
use serde_json::Value;

use crate::catalog::{self, Catalog, Filters};
use crate::category::Category;
use crate::check::FixMode;
use crate::fix_safety::Applicability;
use crate::index::{self, Kind};
use crate::lsp;
use crate::mcp::{McpOptions, McpTransport, run_mcp_server};
use crate::output::{self, Format};
use crate::report::ColorChoice;
use crate::settings::Settings;
use crate::style::Style;
use crate::venv;
use crate::workflow_role::WorkflowRole;
use crate::workspace::Workspace;

/// The script that `equiv` hands to the project's Python.
const EQUIV_PY: &str = include_str!("../py/equiv.py");

/// Exit code when xpd itself fails, as opposed to finding issues.
const CHECK_FAILED: u8 = 2;

/// Guidance shown when `xpd find` surfaces a package not installed in the active environment.
pub(crate) const MISSING_PACKAGE_POLICY: &str = "Distinguish installed packages from missing ones before choosing an implementation. If a missing recommended package fits the task, ask the user whether to install it (for example with `uv add <package>`) before falling back to hand-rolled manual code.";

/// Upper bound on default Rayon worker threads when neither `--jobs` nor `RAYON_NUM_THREADS` is set.
const DEFAULT_MAX_THREADS: usize = 8;

/// xpd: fast linter for Python library habits, for humans and coding agents.
#[derive(Debug, Parser)]
#[command(name = "xpd", version = env!("XPD_BUILD_VERSION"), about)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CheckFormat {
    Text,
    Json,
    Sarif,
    Github,
}

#[derive(Debug, clap::Args)]
struct CatalogOptions {
    /// List only the rules that ship with xpd, without the project's own rules.
    #[arg(long, conflicts_with = "config")]
    builtin: bool,
    /// The project file to read instead of the nearest sgconfig.yml.
    #[arg(short, long)]
    config: Option<PathBuf>,
    /// List only this package or rule, as `pandas`, `chained-assignment` or
    /// `pandas/chained-assignment`. Repeat it to name several.
    #[arg(long = "rule", value_name = "NAME")]
    rules: Vec<String>,
    /// List only the rules of this severity and above: error, warning, info or hint.
    #[arg(long, value_parser = Severity::parse)]
    severity: Option<Severity>,
    /// List only rules in this category, and show their categories.
    #[arg(long, value_enum)]
    category: Option<Category>,
    /// Show the categories of each rule.
    #[arg(long)]
    categories: bool,
    /// Output format. Default: text on a terminal, json otherwise.
    #[arg(long, value_enum)]
    format: Option<Format>,
}

#[derive(Debug, clap::Args)]
struct FindArgs {
    /// A task in your own words (e.g. "grouped regression"), or an exact dotted symbol/rule/recipe name.
    query: Option<String>,
    /// Force exact symbol, rule, or recipe lookup (prints full signature, members, and guarding rules).
    #[arg(
        long,
        requires = "query",
        conflicts_with_all = ["package", "kind", "category", "role", "limit", "check", "write_vectors"]
    )]
    exact: bool,
    /// Show the entry's categories during exact lookup.
    #[arg(long, conflicts_with_all = ["check", "write_vectors"])]
    categories: bool,
    /// Search only this library, by its Python import name, such as `sklearn`.
    #[arg(long)]
    package: Option<String>,
    /// Search only symbols, rules or recipes.
    #[arg(long, value_enum)]
    kind: Option<Kind>,
    /// Search only this category.
    #[arg(long, value_enum, conflicts_with_all = ["check", "write_vectors"])]
    category: Option<Category>,
    /// Filter or list symbols by canonical workflow role (such as `splitters` or `linear-models`).
    #[arg(long, value_enum, conflicts_with_all = ["check", "write_vectors"])]
    role: Option<WorkflowRole>,
    /// Search indexed definitions by code similarity to a Python snippet (requires sidecar code vectors).
    #[arg(
        long,
        conflicts_with_all = ["query", "exact", "similar_to", "duplicates", "kind", "category", "role", "check", "write_vectors"]
    )]
    code: Option<String>,
    /// Find indexed definitions nearest in implementation to this indexed symbol name.
    #[arg(
        long,
        conflicts_with_all = ["query", "exact", "code", "duplicates", "kind", "category", "role", "check", "write_vectors"]
    )]
    similar_to: Option<String>,
    /// Find nearest semantic near-duplicate symbol pairs across loaded sidecar code vectors (`all` or `cross-module`).
    #[arg(
        long,
        value_enum,
        num_args = 0..=1,
        default_missing_value = "all",
        conflicts_with_all = ["query", "exact", "code", "similar_to", "kind", "category", "role", "check", "write_vectors"]
    )]
    duplicates: Option<index::DuplicateScope>,
    /// Minimum score in (0.0, 1.0] for `--duplicates` (default: 0.85): the code-vector cosine, lifted when both bodies share rare NumPy/SciPy calls, equal return values or a rare recursion.
    #[arg(long, requires = "duplicates")]
    min_similarity: Option<f32>,
    /// Keep `--duplicates` pairs where either side is this dotted module or lies below it. Repeat to name several.
    #[arg(long = "module", value_name = "MODULE", requires = "duplicates")]
    modules: Vec<String>,
    /// Skip this many ranked `--duplicates` pairs, to read the page after one that reported `truncated`.
    #[arg(long, requires = "duplicates")]
    offset: Option<usize>,
    /// Maximum results per kind (defaults to 5 symbols, 3 rules and 3 recipes).
    #[arg(long)]
    limit: Option<usize>,
    /// Output format. Default: text on a terminal, json otherwise.
    #[arg(long, value_enum)]
    format: Option<Format>,
    /// Additional index JSON file or directory of index JSON files. Repeat to load several layers.
    #[arg(long)]
    index: Vec<PathBuf>,
    /// Run real discovery questions and fail if an expected entry misses the top five.
    #[arg(long, conflicts_with = "query")]
    check: Option<PathBuf>,
    /// Embed the index records that are new or whose text changed, and write all vectors to
    /// this file, which is indexes/vectors.bin in the repository. Pass `--index` to embed
    /// sidecar index layers instead of bundled records.
    #[arg(long, hide = true, conflicts_with_all = ["query", "check"])]
    write_vectors: Option<PathBuf>,
}

#[derive(Debug, clap::Args)]
struct CheckAuditArgs {
    /// Run a read-only static audit aggregating lint diagnostics and `--since` regressions.
    #[arg(long, conflicts_with_all = ["fix", "review", "unsafe_fixes", "plan", "apply_plan"])]
    audit: bool,
    /// Compare findings against this git commit and report new and resolved counts (activates audit mode).
    #[arg(
        long,
        value_name = "COMMIT",
        conflicts_with_all = ["fix", "review", "unsafe_fixes", "plan", "apply_plan"]
    )]
    since: Option<String>,
    /// Exit 1 when `--since` detects net new issues, or when check finds errors (activates audit mode).
    #[arg(long, conflicts_with_all = ["fix", "review", "unsafe_fixes", "plan", "apply_plan"])]
    fail_on_regression: bool,
    /// Exit 1 for any check error or warning (activates audit mode).
    #[arg(long, conflicts_with_all = ["fix", "review", "unsafe_fixes", "plan", "apply_plan"])]
    strict_clean: bool,
}

#[derive(Debug, clap::Args)]
struct CheckArgs {
    /// Files or directories (directories respect .gitignore).
    #[arg(default_value = ".")]
    paths: Vec<PathBuf>,
    /// Output format. Default: text on a terminal, json otherwise.
    #[arg(long, value_enum)]
    format: Option<CheckFormat>,
    /// Control ANSI colors and rich source snippets for text diagnostics.
    #[arg(long, value_enum, default_value_t = ColorChoice::Auto)]
    color: ColorChoice,
    #[command(flatten)]
    fixes: FixArgs,
    /// Emit parameterized fix plans (JSON) for domain-judgment rules without editing files.
    #[arg(
        long,
        conflicts_with_all = [
            "fix",
            "review",
            "unsafe_fixes",
            "apply_plan",
            "audit",
            "since",
            "fail_on_regression",
            "strict_clean",
        ]
    )]
    plan: bool,
    /// Apply answered fix plans from a JSON file (`-` reads stdin) atomically via rollback journal.
    #[arg(
        long,
        value_name = "PATH",
        conflicts_with_all = [
            "fix",
            "review",
            "unsafe_fixes",
            "plan",
            "audit",
            "since",
            "fail_on_regression",
            "strict_clean",
        ]
    )]
    apply_plan: Option<PathBuf>,
    #[command(flatten)]
    audit_args: CheckAuditArgs,
    /// Run only this package or rule, as `pandas`, `chained-assignment` or
    /// `pandas/chained-assignment`. Repeat it to name several.
    #[arg(
        long = "rule",
        value_name = "NAME",
        conflicts_with_all = [
            "audit",
            "since",
            "fail_on_regression",
            "strict_clean",
        ]
    )]
    rules: Vec<String>,
    /// Run only the rules of this severity and above: error, warning, info or hint.
    #[arg(
        long,
        value_parser = Severity::parse,
        conflicts_with_all = [
            "plan",
            "apply_plan",
            "audit",
            "since",
            "fail_on_regression",
            "strict_clean",
        ]
    )]
    severity: Option<Severity>,
    /// Exit 1 when an issue of this severity or above is left: error, warning, info or hint.
    #[arg(
        long,
        value_parser = Severity::parse,
        default_value = "error",
        conflicts_with_all = [
            "plan",
            "apply_plan",
            "audit",
            "since",
            "fail_on_regression",
            "strict_clean",
        ]
    )]
    fail_on: Severity,
    /// Count remaining issues by category on stderr. An issue can count in several categories.
    #[arg(
        long,
        conflicts_with_all = [
            "plan",
            "apply_plan",
            "audit",
            "since",
            "fail_on_regression",
            "strict_clean",
        ]
    )]
    category_summary: bool,
    /// The project file to read instead of the nearest sgconfig.yml.
    #[arg(
        short,
        long,
        conflicts_with_all = [
            "audit",
            "since",
            "fail_on_regression",
            "strict_clean",
        ]
    )]
    config: Option<PathBuf>,
    /// Maximum worker threads to use (overrides `RAYON_NUM_THREADS` and the default cap of 8).
    #[arg(short = 'j', long, visible_alias = "threads", value_name = "NUM")]
    jobs: Option<NonZeroUsize>,
}

#[derive(Debug, clap::Args)]
struct FixArgs {
    /// Apply safe fixes, and report what is left.
    #[arg(long)]
    fix: bool,
    /// Review each proposed fix before writing it.
    #[arg(long, short = 'i', requires = "fix")]
    review: bool,
    /// Also count unsafe fixes, which may change behavior: apply them with --fix, or mark
    /// them as fixable without it.
    #[arg(long)]
    unsafe_fixes: bool,
}

#[derive(Debug, clap::Args)]
struct FixCmdArgs {
    /// Files or directories (directories respect .gitignore).
    #[arg(default_value = ".")]
    paths: Vec<PathBuf>,
    /// Apply unsafe fixes alongside safe fixes.
    #[arg(long = "unsafe", alias = "unsafe-fixes")]
    unsafe_fixes: bool,
    /// Prompt interactively before writing each fix.
    #[arg(short = 'i', long)]
    review: bool,
    /// Fix only this package or rule. Repeat to name several.
    #[arg(long = "rule", value_name = "NAME")]
    rules: Vec<String>,
    /// The project file to read instead of the nearest sgconfig.yml.
    #[arg(short, long)]
    config: Option<PathBuf>,
    /// Control ANSI colors and rich source snippets for text diagnostics.
    #[arg(long, value_enum, default_value_t = ColorChoice::Auto)]
    color: ColorChoice,
    /// Output format. Default: text on a terminal, json otherwise.
    #[arg(long, value_enum)]
    format: Option<CheckFormat>,
    /// Maximum worker threads for file scanning.
    #[arg(short, long, value_name = "N")]
    jobs: Option<NonZeroUsize>,
}

#[derive(Debug, clap::Args)]
struct PlanCmdArgs {
    /// Files or directories (directories respect .gitignore).
    #[arg(default_value = ".")]
    paths: Vec<PathBuf>,
    /// Extract fix plans only for this package or rule. Repeat to name several.
    #[arg(long = "rule", value_name = "NAME")]
    rules: Vec<String>,
    /// The project file to read instead of the nearest sgconfig.yml.
    #[arg(short, long)]
    config: Option<PathBuf>,
    /// Output format. Default: json.
    #[arg(long, value_enum)]
    format: Option<Format>,
    /// Maximum worker threads for file scanning.
    #[arg(short, long, value_name = "N")]
    jobs: Option<NonZeroUsize>,
}

#[derive(Debug, clap::Args)]
struct ApplyPlanCmdArgs {
    /// Answered fix-plan JSON file (`-` reads stdin).
    #[arg(value_name = "FILE")]
    plan_file: PathBuf,
    /// Files or directories to scope plan application.
    #[arg(default_value = ".")]
    paths: Vec<PathBuf>,
    /// Limit plan application to this package or rule.
    #[arg(long = "rule", value_name = "NAME")]
    rules: Vec<String>,
    /// The project file to read instead of the nearest sgconfig.yml.
    #[arg(short, long)]
    config: Option<PathBuf>,
    /// Output format. Default: text on a terminal, json otherwise.
    #[arg(long, value_enum)]
    format: Option<Format>,
    /// Maximum worker threads for file scanning.
    #[arg(short, long, value_name = "N")]
    jobs: Option<NonZeroUsize>,
}

#[derive(Debug, clap::Args)]
struct AuditCmdArgs {
    /// Files or directories (directories respect .gitignore).
    #[arg(default_value = ".")]
    paths: Vec<PathBuf>,
    /// Compare against this git commit to detect regressions.
    #[arg(long, value_name = "COMMIT")]
    since: Option<String>,
    /// Exit 1 when `--since` detects net new issues or check finds errors.
    #[arg(long)]
    fail_on_regression: bool,
    /// Exit 1 for any check error, warning, or open fix.
    #[arg(long)]
    strict_clean: bool,
    /// Output format. Default: text on a terminal, json otherwise.
    #[arg(long, value_enum)]
    format: Option<Format>,
    /// Maximum worker threads for file scanning.
    #[arg(short, long, value_name = "N")]
    jobs: Option<NonZeroUsize>,
}

#[derive(Debug, clap::Args)]
struct MapCmdArgs {
    /// Files or directories to map (directories respect .gitignore).
    #[arg(default_value = ".")]
    paths: Vec<PathBuf>,
    /// Line count threshold for flagging oversized modules in summary leads.
    #[arg(long, default_value_t = 500)]
    oversized_lines: usize,
    /// Output format. Default: text on a terminal, json otherwise.
    #[arg(long, value_enum)]
    format: Option<Format>,
    /// Maximum worker threads for file scanning.
    #[arg(short, long, value_name = "N")]
    jobs: Option<NonZeroUsize>,
}

#[derive(Debug, clap::Args)]
struct IndexCmdArgs {
    /// Local Python package directory/file or installed `.venv` package name to index.
    #[arg(value_name = "TARGET")]
    target: String,
    /// Package name written into the sidecar index (defaults to target name).
    #[arg(long, value_name = "NAME")]
    package: Option<String>,
    /// Version string written into the sidecar index (defaults to pyproject.toml or dist-info).
    #[arg(long, value_name = "VERSION")]
    version: Option<String>,
    /// Output directory for `<package>.json` (default: `.xpd/indexes`).
    #[arg(short, long, value_name = "DIR")]
    out: Option<PathBuf>,
    /// Also write companion `EmbeddingGemma` vectors next to the generated JSON index.
    #[arg(long)]
    write_vectors: bool,
    /// Include single-underscore private definitions even when indexing an installed `.venv` package.
    #[arg(long, conflicts_with = "no_private")]
    include_private: bool,
    /// Exclude single-underscore private definitions even when indexing a local source directory.
    #[arg(long, conflicts_with = "include_private")]
    no_private: bool,
    /// Output format. Default: text on a terminal, json otherwise.
    #[arg(long, value_enum)]
    format: Option<Format>,
}

#[derive(Debug, clap::Args)]
struct McpArgs {
    /// Project root directory bounding all local file reads and writes.
    #[arg(long, env = "XPD_MCP_ROOT")]
    root: Option<PathBuf>,
    /// Wire transport (`stdio` or `http` Streamable HTTP).
    #[arg(long, value_enum, default_value_t = McpTransport::Stdio)]
    transport: McpTransport,
    /// Bind address for `--transport http` (non-loopback requires `XPD_MCP_AUTH_TOKEN`).
    #[arg(long, default_value = "127.0.0.1")]
    host: String,
    /// Listen port for `--transport http`.
    #[arg(long, default_value_t = 8000)]
    port: u16,
}

fn run_mcp_cmd(args: McpArgs) -> Result<()> {
    let (policy, options) =
        McpOptions::resolve(args.root.as_deref(), args.transport, args.host, args.port)?;
    run_mcp_server(policy, options)
}

#[derive(Debug, Subcommand)]
enum Cmd {
    /// Find libraries, rules, recipes, or inspect an exact symbol signature without importing Python.
    #[command(after_long_help = "Examples:
  uvx xpd@latest find \"grouped regression\"
  uvx xpd@latest find pandas.DataFrame.merge --format json
  uvx xpd@latest find sklego.model_selection.TimeGapSplit --exact")]
    Find(FindArgs),
    /// Lint Python files. Exit 0 when clean, 1 on any issue of the --fail-on severity, which is
    /// error by default, 2 if xpd can't run.
    ///
    /// A library's rules run only on files that import it, and the Python rules run on every file.
    /// A project with an sgconfig.yml adds its own ast-grep rules, and its xpd.yml can make a
    /// rule folder a pack. `# ast-grep-ignore: pandas/chained-assignment` silences one rule on
    /// the next line.
    /// `[*]` marks an issue `--fix` fixes.
    #[command(after_long_help = "Examples:
  uvx xpd@latest check src/
  uvx xpd@latest check analysis.py --format json
  uvx xpd@latest check . --fix
  uvx xpd@latest check . --fix --unsafe-fixes
  uvx xpd@latest check . --plan --format json
  uvx xpd@latest check . --apply-plan answers.json
  uvx xpd@latest check . --strict-clean --format json")]
    #[command(visible_alias = "scan")]
    Check(CheckArgs),
    /// Apply automatic fixes to Python files.
    Fix(FixCmdArgs),
    /// Extract typed-hole fix plans for domain-judgment findings without editing files.
    Plan(PlanCmdArgs),
    /// Atomically apply answered fix plans via rollback journal.
    ApplyPlan(ApplyPlanCmdArgs),
    /// Read-only static lint health and `--since` regression rollup.
    Audit(AuditCmdArgs),
    /// Print a deterministic structural map of Python modules, imports, entrypoints, and cleanup leads.
    Map(MapCmdArgs),
    /// Index a local Python package or installed `.venv` package into `.xpd/indexes/` for `xpd find`.
    Index(IndexCmdArgs),
    /// Check that two scripts produce an equal `result` (`DataFrame` or Series). Needs pandas.
    ///
    /// With `--since`, name one script, and xpd compares it with the version of the same file
    /// in that git commit, so a script that was edited in place needs no second file.
    #[command(
        after_help = "Examples:\n  uvx xpd@latest equiv old.py new.py\n  uvx xpd@latest equiv report.py --since HEAD"
    )]
    Equiv {
        /// The script before the change and the script after it. With `--since`, the one script
        /// after the change. Each must assign its output to `result`.
        #[arg(required = true, num_args = 1..=2, value_name = "SCRIPT")]
        scripts: Vec<PathBuf>,
        /// Take the script before the change from this git commit, such as HEAD or main.
        #[arg(long, value_name = "COMMIT")]
        since: Option<String>,
        /// Compare a pandas and native Polars table using this migration contract.
        #[arg(long)]
        contract: Option<PathBuf>,
    },
    #[command(hide = true, disable_help_flag = true)]
    Quest {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        _args: Vec<OsString>,
    },
    #[command(hide = true, disable_help_flag = true)]
    Present {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        _args: Vec<OsString>,
    },
    #[command(hide = true, disable_help_flag = true)]
    Charts {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        _args: Vec<OsString>,
    },
    #[command(hide = true, disable_help_flag = true)]
    Tables {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        _args: Vec<OsString>,
    },
    #[command(hide = true, disable_help_flag = true)]
    Views {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        _args: Vec<OsString>,
    },
    #[command(hide = true, disable_help_flag = true)]
    DataPrep {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        _args: Vec<OsString>,
    },
    #[command(hide = true, disable_help_flag = true)]
    TimeSeries {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        _args: Vec<OsString>,
    },
    #[command(hide = true, disable_help_flag = true)]
    FeatureEngineering {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        _args: Vec<OsString>,
    },
    #[command(hide = true, disable_help_flag = true)]
    Modeling {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        _args: Vec<OsString>,
    },
    #[command(hide = true, disable_help_flag = true)]
    MathOpt {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        _args: Vec<OsString>,
    },
    #[command(hide = true, disable_help_flag = true)]
    Dspy {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        _args: Vec<OsString>,
    },
    /// Start the native Rust MCP server (stdio by default, or Streamable HTTP with `--transport http`).
    Mcp(McpArgs),
    /// Start the language server, which an editor runs to show the issues as you type.
    ///
    /// It speaks the Language Server Protocol on stdin and stdout, and lints the text the editor
    /// holds, saved or not. Exit 0 after `shutdown` and `exit`, 1 when the client goes away
    /// without them.
    Lsp,
    /// Generate completion for the installed xpd command tree.
    Completions {
        /// The shell to print completion for.
        #[arg(value_enum)]
        shell: clap_complete::Shell,
    },
    /// Print every command with its arguments, defaults and help as JSON.
    Commands,
    /// List and filter bundled and project rules.
    Catalog(CatalogOptions),
}

/// Runs the command the arguments name.
/// Runs the xpd command line and returns its exit code.
pub fn run() -> ExitCode {
    let default_format = terminal_format();
    let cli = Cli::parse();
    if uses_thread_pool(&cli.cmd) {
        let requested_jobs = match &cli.cmd {
            Cmd::Check(args) => args.jobs,
            Cmd::Fix(args) => args.jobs,
            Cmd::Plan(args) => args.jobs,
            Cmd::ApplyPlan(args) => args.jobs,
            Cmd::Audit(args) => args.jobs,
            Cmd::Map(args) => args.jobs,
            _ => None,
        };
        if let Err(error) = configure_thread_pool(requested_jobs) {
            eprintln!("xpd: {error:#}");
            return ExitCode::from(CHECK_FAILED);
        }
    }
    match cli.cmd {
        Cmd::Check(args) => command_result(check(args, default_format)),
        Cmd::Fix(args) => command_result(run_fix_cmd(args, default_format)),
        Cmd::Plan(args) => command_result(run_plan_cmd(args)),
        Cmd::ApplyPlan(args) => command_result(run_apply_plan_cmd(args, default_format)),
        Cmd::Audit(args) => command_result(run_audit_cmd(args, default_format)),
        Cmd::Map(args) => command_result(run_map_cmd(args, default_format)),
        Cmd::Index(args) => command_result(run_index_cmd(args, default_format)),
        Cmd::Find(args) => unit_result(find(args, default_format)),
        Cmd::Present { .. } => moved_command(
            "present",
            "xpv",
            "uvx xpv@latest look <file>`, `uvx xpv@latest init` or `uvx xpv@latest book",
        ),
        Cmd::Charts { .. } => moved_command("charts", "xpv", XPV_LOOK_OR_INIT),
        Cmd::Tables { .. } => moved_command("tables", "xpv", XPV_LOOK_OR_INIT),
        Cmd::Views { .. } => moved_command("views", "xpv", XPV_LOOK_OR_INIT),
        Cmd::DataPrep { .. } => moved_workflow("data-prep"),
        Cmd::TimeSeries { .. } => moved_workflow("time-series"),
        Cmd::FeatureEngineering { .. } => moved_workflow("feature-engineering"),
        Cmd::Modeling { .. } => moved_workflow("modeling"),
        Cmd::MathOpt { .. } => moved_workflow("math-opt"),
        Cmd::Dspy { .. } => moved_workflow("dspy"),
        Cmd::Equiv {
            scripts,
            since,
            contract,
        } => command_result(equiv(&scripts, since.as_deref(), contract)),
        Cmd::Quest { .. } => moved_command(
            "quest",
            "xpo",
            "uvx xpo@latest quest \"<goal>\" --paths <path>",
        ),
        Cmd::Mcp(args) => unit_result(run_mcp_cmd(args)),
        Cmd::Lsp => lsp::run(),
        Cmd::Completions { shell } => run_completions(shell),
        Cmd::Commands => {
            output::print_out(&format!("{}\n", crate::commands::to_json(Cli::command())))
        }
        Cmd::Catalog(options) => command_result(catalog_cmd(options, default_format)),
    }
}

fn find(args: FindArgs, default_format: Format) -> Result<()> {
    let FindArgs {
        query,
        exact,
        categories,
        package,
        kind,
        category,
        role,
        code,
        similar_to,
        duplicates,
        min_similarity,
        modules,
        offset,
        limit,
        format,
        index,
        check,
        write_vectors,
    } = args;
    let format = format.unwrap_or(default_format);
    if let Some(path) = write_vectors {
        if index.is_empty() {
            return index::write_vectors(&path);
        }
        return index::write_sidecar_vectors(&index, &path);
    }
    if let Some(path) = check {
        return check_ranking(&index, &path);
    }
    let entries = index::load_with_discovered(&index)?;
    if let Some(snippet) = code {
        let found = index::find_by_code(&entries, &snippet, package.as_deref(), limit)?;
        return print_matches(found, Some(Kind::Symbol), format);
    }
    if let Some(symbol) = similar_to {
        let found = index::find_similar_symbol(&entries, &symbol, package.as_deref(), limit)?;
        return print_matches(found, Some(Kind::Symbol), format);
    }
    if let Some(scope) = duplicates {
        let query = index::DuplicateQuery {
            package: package.as_deref(),
            modules: &modules,
            min_similarity,
            limit,
            offset: offset.unwrap_or(0),
        };
        let page = index::find_duplicate_symbols(&entries, scope, &query)?;
        return print_similar_pairs(&page, query.offset, format);
    }
    let try_exact = exact
        || (package.is_none()
            && kind.is_none()
            && category.is_none()
            && role.is_none()
            && limit.is_none()
            && query
                .as_deref()
                .is_some_and(|q| !q.is_empty() && !q.chars().any(char::is_whitespace)));
    if try_exact && let Some(name) = query.as_deref() {
        if let Some(mut entry) = index::api(&entries, name)? {
            entry.keywords.clear();
            if categories {
                entry.categories =
                    entries.entry_categories(&catalog::current_categories()?, &entry);
            }
            return print_entries(&[entry], format, Detail::Full);
        }
        if exact {
            anyhow::bail!("no entry named {name}");
        }
    }
    let found = match (query, role) {
        (None, Some(wanted_role)) => {
            index::list_by_role(&entries, wanted_role, package.as_deref(), limit)
        }
        (Some(query), role) => {
            let policy = category
                .map(|_| catalog::current_categories())
                .transpose()?;
            index::find_with_filters(
                &entries,
                &query,
                package.as_deref(),
                kind,
                limit,
                policy.as_ref().zip(category),
                role,
            )
        }
        (None, None) => anyhow::bail!("provide a task query, --role, or --check"),
    };
    print_matches(found, kind, format)
}

fn terminal_format() -> Format {
    if io::stdout().is_terminal() {
        Format::Text
    } else {
        Format::Json
    }
}

fn run_completions(shell: clap_complete::Shell) -> ExitCode {
    let mut command = Cli::command().bin_name("xpd");
    command.build();
    match shell.try_generate(&command, &mut io::stdout().lock()) {
        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        result => unit_result(result.map_err(Into::into)),
    }
}

fn unit_result(result: Result<()>) -> ExitCode {
    command_result(result.map(|()| ExitCode::SUCCESS))
}

/// The exit code of a command that chooses its own, or 2 when it fails.
fn command_result(result: Result<ExitCode>) -> ExitCode {
    result.unwrap_or_else(|error| {
        eprintln!("xpd: {}", crate::output::redact(&format!("{error:#}")));
        ExitCode::from(CHECK_FAILED)
    })
}

fn annotate_installed_packages(found: &mut index::Matches) {
    let Some(venv) = venv::Venv::find() else {
        return;
    };
    let distributions = venv.distributions();
    let mut any_missing = false;
    for group in [&mut found.symbols, &mut found.rules, &mut found.recipes] {
        for entry in group {
            if matches!(entry.package.as_str(), "" | "xpd" | "python" | "local") {
                continue;
            }
            if let Some(version) = distributions.version(&entry.package) {
                entry.installed = Some(true);
                entry.installed_version = Some(version.to_string());
            } else {
                entry.installed = Some(false);
                any_missing = true;
            }
        }
    }
    if any_missing {
        found.package_policy = Some(MISSING_PACKAGE_POLICY);
    }
}

/// Prints what `find` found, each entry with the first paragraph of its summary and the names
/// of its parameters. `api` prints the members and the parameters as the source writes them.
fn print_matches(mut found: index::Matches, kind: Option<Kind>, format: Format) -> Result<()> {
    for group in [&mut found.symbols, &mut found.rules, &mut found.recipes] {
        for entry in group {
            entry.keywords.clear();
            entry.members.clear();
            entry.parameters_written.clear();
            entry.calls.clear();
            entry.return_expression = None;
            entry.recursions.clear();
            entry.summary = first_paragraph(&entry.summary);
        }
    }
    annotate_installed_packages(&mut found);
    match format {
        Format::Json => println!("{}", serde_json::to_string(&found)?),
        Format::Text => {
            for (heading, selected, group) in [
                ("Symbols", Kind::Symbol, &found.symbols),
                ("Rules", Kind::Rule, &found.rules),
                ("Recipes", Kind::Recipe, &found.recipes),
            ] {
                if kind.is_none_or(|k| k == selected) {
                    println!("{heading}");
                    print_entries(group, format, Detail::Summary)?;
                }
            }
            if let Some(policy) = found.package_policy {
                println!("Note: {policy}");
            }
        }
    }
    Ok(())
}

fn catalog_cmd(options: CatalogOptions, default: Format) -> Result<ExitCode> {
    let CatalogOptions {
        format,
        builtin,
        config,
        rules,
        severity,
        category,
        categories,
    } = options;
    let format = format.unwrap_or(default);
    let filters = Filters { rules, severity };
    let project = std::env::current_dir().unwrap_or_default();
    let catalog = if builtin {
        Catalog::embedded_filtered(None, Style::Default, &filters)?
    } else {
        let settings = Settings::find(&project)?;
        Catalog::load_filtered(
            Catalog::config(&project, config.as_deref())?.as_deref(),
            None,
            settings.style,
            catalog::LocalRuleLanguages::All,
            &filters,
        )?
    };
    let project = catalog
        .project
        .as_ref()
        .map(|project| project.config.as_path());
    let policy = (categories || category.is_some())
        .then(|| catalog::load_categories(project))
        .transpose()?;
    let entries = catalog.entries();
    let selected = entries.iter().filter_map(|entry| {
        let labels = policy.as_ref().map(|policy| entry.categories(policy));
        category
            .is_none_or(|wanted| {
                labels
                    .as_ref()
                    .is_some_and(|labels| labels.contains(&wanted))
            })
            .then_some((entry, labels))
    });
    match format {
        Format::Json => {
            let rules = selected
                .map(|(entry, labels)| {
                    let mut value = entry.to_json();
                    if let Some(labels) = labels {
                        value["categories"] = serde_json::json!(labels);
                    }
                    value
                })
                .collect();
            println!("{}", Value::Array(rules));
        }
        Format::Text => {
            for (entry, labels) in selected {
                let line = entry.line();
                if let Some(labels) = labels {
                    println!("{line} [{}]", category_list(&labels));
                } else {
                    println!("{line}");
                }
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

fn check_mode_format(format: Option<CheckFormat>, fallback: Format) -> Result<Format> {
    match format {
        Some(CheckFormat::Text) => Ok(Format::Text),
        Some(CheckFormat::Json) => Ok(Format::Json),
        Some(CheckFormat::Sarif | CheckFormat::Github) => {
            anyhow::bail!(
                "--format sarif and --format github are not supported with --plan, --apply-plan, or audit flags"
            );
        }
        None => Ok(fallback),
    }
}

fn run_fix_cmd(args: FixCmdArgs, default_format: Format) -> Result<ExitCode> {
    let format = args.format.unwrap_or(match default_format {
        Format::Text => CheckFormat::Text,
        Format::Json => CheckFormat::Json,
    });
    let allowed = if args.unsafe_fixes {
        Applicability::Unsafe
    } else {
        Applicability::Safe
    };
    let fixes = if args.review {
        FixMode::Review(allowed)
    } else {
        FixMode::Apply(Some(allowed))
    };
    let root = std::env::current_dir()?;
    let filters = Filters {
        rules: args.rules,
        severity: None,
    };
    let (_workspace, report) =
        run_lint_mode(root, args.config.as_deref(), &filters, &args.paths, fixes)?;
    print_check_report(&report, format, allowed, args.color);
    Ok(if report.has_issues_from(Severity::Error) {
        ExitCode::FAILURE
    } else if report.skipped > 0 {
        ExitCode::from(CHECK_FAILED)
    } else {
        ExitCode::SUCCESS
    })
}

fn run_plan_cmd(args: PlanCmdArgs) -> Result<ExitCode> {
    let root = std::env::current_dir()?;
    crate::fix_driver::run_plan(
        &root,
        args.config.as_deref(),
        &args.paths,
        args.rules,
        args.format.unwrap_or(Format::Json),
    )
}

fn run_apply_plan_cmd(args: ApplyPlanCmdArgs, default_format: Format) -> Result<ExitCode> {
    let root = std::env::current_dir()?;
    crate::fix_driver::run_apply_plan(
        &root,
        args.config.as_deref(),
        &args.paths,
        args.rules,
        &args.plan_file,
        args.format.unwrap_or(default_format),
    )
}

fn run_audit_cmd(args: AuditCmdArgs, default_format: Format) -> Result<ExitCode> {
    crate::audit::AuditOptions {
        paths: args.paths,
        since: args.since,
        fail_on_regression: args.fail_on_regression,
        strict_clean: args.strict_clean,
    }
    .run(args.format.unwrap_or(default_format))
}

fn run_map_cmd(args: MapCmdArgs, default_format: Format) -> Result<ExitCode> {
    crate::map::MapOptions {
        paths: args.paths,
        oversized_lines: args.oversized_lines,
    }
    .run(args.format.unwrap_or(default_format))
}

fn run_index_cmd(args: IndexCmdArgs, default_format: Format) -> Result<ExitCode> {
    let visibility = if args.include_private {
        crate::local_index::Visibility::IncludePrivate
    } else if args.no_private {
        crate::local_index::Visibility::PublicOnly
    } else {
        crate::local_index::Visibility::Auto
    };
    crate::local_index::IndexOptions {
        target: args.target,
        package: args.package,
        version: args.version,
        out: args.out,
        write_vectors: args.write_vectors,
        visibility,
    }
    .run(args.format.unwrap_or(default_format))
}

fn check(args: CheckArgs, default_format: Format) -> Result<ExitCode> {
    let CheckArgs {
        paths,
        format,
        color,
        fixes: FixArgs {
            fix,
            review,
            unsafe_fixes,
        },
        plan,
        apply_plan,
        audit_args:
            CheckAuditArgs {
                audit,
                since,
                fail_on_regression,
                strict_clean,
            },
        rules,
        severity,
        fail_on,
        config,
        category_summary,
        jobs: _,
    } = args;
    let audit_mode = audit || since.is_some() || fail_on_regression || strict_clean;
    if plan || apply_plan.is_some() || audit_mode {
        let fallback = if plan { Format::Json } else { default_format };
        let mode_format = check_mode_format(format, fallback)?;
        let root = std::env::current_dir()?;
        if plan {
            return crate::fix_driver::run_plan(
                &root,
                config.as_deref(),
                &paths,
                rules,
                mode_format,
            );
        }
        if let Some(plan_path) = apply_plan {
            return crate::fix_driver::run_apply_plan(
                &root,
                config.as_deref(),
                &paths,
                rules,
                &plan_path,
                mode_format,
            );
        }
        return crate::audit::AuditOptions {
            paths,
            since,
            fail_on_regression,
            strict_clean,
        }
        .run(mode_format);
    }
    let format = format.unwrap_or(match default_format {
        Format::Text => CheckFormat::Text,
        Format::Json => CheckFormat::Json,
    });
    let allowed = if unsafe_fixes {
        Applicability::Unsafe
    } else {
        Applicability::Safe
    };
    let fixes = if review {
        FixMode::Review(allowed)
    } else {
        FixMode::Apply(fix.then_some(allowed))
    };
    let root = std::env::current_dir()?;
    let filters = Filters { rules, severity };
    let (workspace, report) = run_lint_mode(root, config.as_deref(), &filters, &paths, fixes)?;
    print_check_report(&report, format, allowed, color);
    if category_summary {
        let policy = catalog::load_categories(
            workspace
                .catalog
                .project
                .as_ref()
                .map(|project| project.config.as_path()),
        )?;
        print_category_summary(&policy, &report);
    }
    if report.skipped > 0 {
        Ok(ExitCode::from(CHECK_FAILED))
    } else if report.has_issues_from(fail_on) {
        Ok(ExitCode::FAILURE)
    } else {
        Ok(ExitCode::SUCCESS)
    }
}

pub(crate) fn run_lint_mode(
    root: PathBuf,
    config: Option<&Path>,
    filters: &Filters,
    paths: &[PathBuf],
    fixes: FixMode,
) -> Result<(Workspace, crate::report::Report)> {
    match fixes {
        FixMode::Apply(fix) => {
            let (workspace, scanned) =
                Workspace::scan_check_with_fix(root, config, filters, paths, fix)?;
            let report = if let Some(allowed) = fix {
                workspace.fix_workspace(paths, scanned, allowed)?
            } else {
                let count = scanned.fixed;
                workspace.check_report(scanned, count)?
            };
            Ok((workspace, report))
        }
        FixMode::Review(allowed) => {
            let (workspace, scanned) =
                Workspace::scan_check_with_review(root, config, filters, paths, allowed)?;
            let count = scanned.fixed;
            let report = workspace.check_report(scanned, count)?;
            Ok((workspace, report))
        }
    }
}

fn print_check_report(
    report: &crate::report::Report,
    format: CheckFormat,
    allowed: Applicability,
    color: ColorChoice,
) {
    match format {
        CheckFormat::Json => println!("{}", report.to_json(allowed)),
        CheckFormat::Sarif => println!("{}", report.sarif()),
        CheckFormat::Github => {
            for line in report.github() {
                println!("{line}");
            }
        }
        CheckFormat::Text => {
            let styled = match color {
                ColorChoice::Always => true,
                ColorChoice::Never => false,
                ColorChoice::Auto => {
                    io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none()
                }
            };
            if styled {
                let choice = match color {
                    ColorChoice::Always => anstream::ColorChoice::Always,
                    ColorChoice::Auto => anstream::ColorChoice::Auto,
                    ColorChoice::Never => anstream::ColorChoice::Never,
                };
                let mut out = anstream::AutoStream::new(io::stdout().lock(), choice);
                let _ = std::io::Write::write_all(&mut out, report.render_rich(allowed).as_bytes());
                let mut err = anstream::AutoStream::new(io::stderr().lock(), choice);
                let _ = std::io::Write::write_all(
                    &mut err,
                    format!("{}\n", report.styled_summary(allowed)).as_bytes(),
                );
            } else {
                for i in &report.issues {
                    println!("{}", i.line(allowed));
                }
                eprintln!("xpd: {}", report.summary(allowed));
            }
        }
    }
}

fn print_category_summary(policy: &crate::category::Categories, report: &crate::report::Report) {
    let mut counts = std::collections::BTreeMap::new();
    for issue in &report.issues {
        for category in issue.category.resolve(policy, &issue.id) {
            *counts.entry(category).or_insert(0) += 1;
        }
    }
    eprintln!(
        "xpd: {} remaining issues by category (categories can overlap)",
        report.issues.len()
    );
    for (category, count) in counts {
        eprintln!("  {category}: {count}");
    }
}

const XPV_LOOK_OR_INIT: &str = "uvx xpv@latest look <file>` or `uvx xpv@latest init";

/// Prints an explicit migration hint for a command spun off to `xpv` or `xpo`, launching the
/// latest published companion through `uvx`.
fn moved_command(old: &str, tool: &str, replacement: &str) -> ExitCode {
    eprintln!("xpd: `xpd {old}` moved to `{tool}` in xpd v10. Run `{replacement}` instead.");
    ExitCode::from(CHECK_FAILED)
}

/// Points a removed domain workflow command at the matching durable `xpo` workflow.
fn moved_workflow(workflow: &str) -> ExitCode {
    moved_command(
        workflow,
        "xpo",
        &format!("uvx xpo@latest workflow start {workflow} <path>"),
    )
}

/// Compares the `result` of two scripts, or of one script and its version in the commit
/// `since`. That version is written beside the script for the run, so it finds the same
/// modules and the same data files.
fn equiv(scripts: &[PathBuf], since: Option<&str>, contract: Option<PathBuf>) -> Result<ExitCode> {
    let (mut paths, committed) = match (scripts, since) {
        ([old, new], None) => (vec![old.clone(), new.clone()], None),
        ([script], Some(commit)) => {
            let committed = committed(script, commit)?;
            (
                vec![committed.to_path_buf(), script.clone()],
                Some(committed),
            )
        }
        ([_], None) => anyhow::bail!(
            "name the script before the change and the script after it, or one script with --since <commit>"
        ),
        (_, Some(_)) => anyhow::bail!("--since takes one script, and git gives the other"),
        (_, None) => unreachable!("clap takes one or two scripts"),
    };
    paths.extend(contract);
    let code = run_py(EQUIV_PY, &paths);
    drop(committed);
    Ok(code)
}

/// Runs `equiv` anchored at `root` and parses its JSON output for MCP callers.
pub(crate) fn run_equiv_json(
    root: &Path,
    scripts: &[PathBuf],
    since: Option<&str>,
    contract: Option<&Path>,
) -> Result<Value> {
    let (mut paths, committed) = match (scripts, since) {
        ([old, new], None) => (vec![old.clone(), new.clone()], None),
        ([script], Some(commit)) => {
            let committed = committed(script, commit)?;
            (
                vec![committed.to_path_buf(), script.clone()],
                Some(committed),
            )
        }
        ([_], None) => {
            anyhow::bail!("name two scripts (before and after), or one script with `since` commit")
        }
        (_, Some(_)) => anyhow::bail!("`since` takes one script, and git gives the other"),
        _ => anyhow::bail!("provide one script with `since`, or two scripts to compare"),
    };
    if let Some(c) = contract {
        paths.push(c.to_path_buf());
    }
    let output = Command::new(venv::project_python_from(root))
        .current_dir(root)
        .arg("-c")
        .arg(EQUIV_PY)
        .args(&paths)
        .output()
        .context("could not start python")?;
    drop(committed);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let line = stdout
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("");
    if let Ok(parsed) = serde_json::from_str::<Value>(line) {
        return Ok(parsed);
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    anyhow::bail!(
        "xpd equiv exited with {:?}: {}",
        output.status.code(),
        stderr.trim()
    )
}

/// The version of a script in a git commit, in a file beside it that is removed when the
/// returned path is dropped.
fn committed(script: &Path, commit: &str) -> Result<tempfile::TempPath> {
    let name = script
        .file_name()
        .and_then(|name| name.to_str())
        .with_context(|| format!("{} names no file", script.display()))?;
    let folder = match script.parent() {
        Some(folder) if !folder.as_os_str().is_empty() => folder,
        _ => Path::new("."),
    };
    let shown = Command::new("git")
        .arg("-C")
        .arg(folder)
        .args(["show", &format!("{commit}:./{name}")])
        .output()
        .context("cannot start git")?;
    anyhow::ensure!(
        shown.status.success(),
        "git has no {} in {commit}: {}",
        script.display(),
        String::from_utf8_lossy(&shown.stderr).trim()
    );
    let mut file = tempfile::Builder::new()
        .prefix(".xpd-equiv-")
        .suffix(&format!("-{name}"))
        .tempfile_in(folder)
        .with_context(|| format!("cannot write a copy of {} in {}", name, folder.display()))?;
    file.write_all(&shown.stdout)
        .with_context(|| format!("cannot write {}", file.path().display()))?;
    Ok(file.into_temp_path())
}

/// Runs `script` with the project's Python and passes on its exit code.
pub(crate) fn run_py(script: &str, args: &[PathBuf]) -> ExitCode {
    output::child_exit_code(
        Command::new(venv::project_python())
            .arg("-c")
            .arg(script)
            .args(args)
            .status(),
        "could not start python",
    )
}

#[derive(Clone, Copy)]
enum Detail {
    Summary,
    Full,
}

/// The first paragraph of a summary, which is what `find` and a short `api` listing show.
pub(crate) fn first_paragraph(summary: &str) -> String {
    summary.split("\n\n").next().unwrap_or_default().to_owned()
}

fn category_list(categories: &std::collections::BTreeSet<Category>) -> String {
    categories
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

fn print_similar_pairs(page: &index::DuplicatePage, offset: usize, format: Format) -> Result<()> {
    let pairs = &page.pairs;
    match format {
        Format::Json => {
            println!("{}", serde_json::to_string_pretty(page)?);
        }
        Format::Text => {
            if pairs.is_empty() {
                println!("No semantic duplicate pairs matched.");
                return Ok(());
            }
            for pair in pairs {
                let format_side = |entry: &index::Entry| match entry.defined_in.as_deref() {
                    Some(loc) if !loc.is_empty() => format!("{} ({loc})", entry.name),
                    _ => entry.name.clone(),
                };
                let evidence = pair.code_similarity.map_or_else(String::new, |cosine| {
                    let mut parts = vec![format!("code {cosine:.4}")];
                    if !pair.shared_calls.is_empty() {
                        parts.push(format!("shared calls: {}", pair.shared_calls.join(", ")));
                    }
                    if pair.equal_return {
                        parts.push("equal return values".to_owned());
                    }
                    if !pair.shared_recursions.is_empty() {
                        parts.push(format!(
                            "shared recursions: {}",
                            pair.shared_recursions.join(", ")
                        ));
                    }
                    format!("  ({})", parts.join("; "))
                });
                println!(
                    "{:.4}  {}  <->  {}{evidence}",
                    pair.similarity,
                    format_side(&pair.left),
                    format_side(&pair.right)
                );
            }
            if let Some(next) = page.next_offset {
                println!(
                    "Showing pairs {}-{next} of {}. Rerun with --offset {next} for more.",
                    offset + 1,
                    page.total
                );
            }
        }
    }
    Ok(())
}

fn print_entries(entries: &[index::Entry], format: Format, detail: Detail) -> Result<()> {
    match format {
        Format::Json => println!("{}", serde_json::to_string(entries)?),
        Format::Text => {
            for entry in entries {
                let signature = if entry.kind != Kind::Symbol
                    || entry.callable == Some(index::CallableKind::Property)
                {
                    String::new()
                } else {
                    let params = match detail {
                        Detail::Summary if entry.parameters.join(", ").len() > 70 => format!(
                            "{}, ...",
                            entry
                                .parameters
                                .iter()
                                .take(4)
                                .cloned()
                                .collect::<Vec<_>>()
                                .join(", ")
                        ),
                        Detail::Full if !entry.parameters_written.is_empty() => {
                            entry.parameters_written.join(", ")
                        }
                        Detail::Summary | Detail::Full => entry.parameters.join(", "),
                    };
                    format!("({params})")
                };
                let install_tag = match (entry.installed, &entry.installed_version) {
                    (Some(true), Some(version)) => format!(" [installed {version}]"),
                    (Some(true), None) => " [installed]".to_owned(),
                    (Some(false), _) => " [not installed]".to_owned(),
                    (None, _) => String::new(),
                };
                println!(
                    "{}{signature} [{}]{install_tag}\n{}",
                    entry.name,
                    entry.callable.map_or(
                        if entry.kind == Kind::Recipe {
                            "recipe"
                        } else {
                            "rule"
                        },
                        index::CallableKind::as_str,
                    ),
                    entry.summary
                );
                if !entry.categories.is_empty() {
                    println!("Categories: {}", category_list(&entry.categories));
                }
                if let Some(role) = entry.workflow_role {
                    println!("Role: {role}");
                }
                if matches!(detail, Detail::Full)
                    && let Some(recipe) = &entry.recipe
                {
                    if recipe.is_playbook() {
                        println!("Source: {}\nLicense: {}", recipe.source, recipe.license);
                    } else {
                        println!(
                            "Source: {}\nSymbols: {}\nLicense: {}\nModified by xpd fixes: {}",
                            recipe.source,
                            recipe.symbols.join(", "),
                            recipe.license,
                            recipe.modified
                        );
                    }
                    if !recipe.attribution.is_empty() {
                        println!("{}", recipe.attribution);
                    }
                    if let Some(code) = &recipe.code {
                        println!("\n```python\n{code}```");
                    }
                    if recipe.is_playbook() {
                        println!("\nCommands, in order:");
                        for (nth, command) in recipe.commands.iter().enumerate() {
                            println!("{}. {command}", nth + 1);
                        }
                    }
                }
                for member in &entry.members {
                    if member.property {
                        println!("  {} {}", member.name, member.summary);
                    } else {
                        println!(
                            "  {}({}) {}",
                            member.name,
                            member.parameters.join(", "),
                            member.summary
                        );
                    }
                }
                if !entry.rules.is_empty() {
                    println!("Rules: {}", entry.rules.join(", "));
                }
            }
        }
    }
    Ok(())
}

/// Prints the issues that the code of each playbook has under the strict style, and gives the
/// number of playbooks with an issue. A playbook states the house style, so its own code must
/// have none.
fn report_playbooks(playbooks: &[index::Entry], per_playbook: Vec<Vec<String>>) -> usize {
    let mut unclean = 0;
    for (playbook, issues) in playbooks.iter().zip(per_playbook) {
        if !issues.is_empty() {
            unclean += 1;
            println!(
                "FAIL: the code of {} has issues under the strict style",
                playbook.name
            );
        }
        for issue in issues {
            println!("  {issue}");
        }
    }
    println!(
        "{} of {} playbooks have no issue under the strict style",
        playbooks.len() - unclean,
        playbooks.len()
    );
    unclean
}

struct ParsedQuestion<'a> {
    query: &'a str,
    expected: Vec<&'a str>,
    kind: Kind,
    needs_model: bool,
}

fn parse_ranking_questions<'a>(
    library: &index::Library,
    questions: &'a [serde_json::Value],
) -> Result<Vec<ParsedQuestion<'a>>> {
    let mut parsed = Vec::with_capacity(questions.len());
    for question in questions {
        let query = question["query"].as_str().context("question needs query")?;
        let expected: Vec<&str> = match &question["expected"] {
            Value::Array(names) => names.iter().filter_map(Value::as_str).collect(),
            name => name.as_str().into_iter().collect(),
        };
        let mut kinds = Vec::new();
        for name in &expected {
            let entry = index::api(library, name)?
                .with_context(|| format!("expected entry {name} is absent from the index"))?;
            kinds.push(entry.kind);
        }
        let kind = *kinds.first().context("question needs expected")?;
        anyhow::ensure!(
            kinds.iter().all(|k| *k == kind),
            "{query}: the expected entries must be of one kind"
        );
        parsed.push(ParsedQuestion {
            query,
            expected,
            kind,
            needs_model: question["needs_model"] == true,
        });
    }
    Ok(parsed)
}

fn check_playbooks_parallel() -> Result<(Vec<index::Entry>, Vec<Vec<String>>)> {
    use rayon::prelude::*;

    let playbooks = index::playbooks()?;
    let per_playbook: Vec<Vec<String>> = playbooks
        .par_iter()
        .map(|playbook| match &playbook.recipe {
            Some(recipe) => crate::recipe::playbook_issues(recipe),
            None => Ok(Vec::new()),
        })
        .collect::<Result<_>>()?;
    Ok((playbooks, per_playbook))
}

fn check_ranking_match(
    search: usize,
    name: &str,
    q: &ParsedQuestion<'_>,
    matches: index::Matches,
    asked: &mut [usize; 2],
    failed: &mut [usize; 2],
) {
    asked[search] += 1;
    let found = match q.kind {
        Kind::Symbol => matches.symbols,
        Kind::Rule => matches.rules,
        Kind::Recipe => matches.recipes,
    };
    if !found.iter().any(|e| q.expected.contains(&e.name.as_str())) {
        failed[search] += 1;
        println!(
            "FAIL with {name}: {} expected {}; found {}",
            q.query,
            q.expected.join(" or "),
            found
                .iter()
                .map(|e| e.name.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        );
    }
}

/// Asks each question of `path` and fails when its expected entry misses the top five. It also
/// fails when the code of a playbook has an issue under the strict style. A
/// question is asked with keyword search, which is what runs without the embedding model, and
/// again with the model when it is there. A question with `"needs_model": true` is asked only
/// with the model.
fn check_ranking(indexes: &[PathBuf], path: &std::path::Path) -> Result<()> {
    let questions: Vec<serde_json::Value> = serde_json::from_str(&std::fs::read_to_string(path)?)?;
    let library = index::load(indexes)?;
    let (open, questions): (Vec<_>, Vec<_>) = questions
        .into_iter()
        .partition(|question| question["open"] == true);
    let has_model = library.ensure_model();
    let parsed = parse_ranking_questions(&library, &questions)?;
    let keyword_indices: Vec<usize> = parsed
        .iter()
        .enumerate()
        .filter(|(_, q)| !q.needs_model)
        .map(|(idx, _)| idx)
        .collect();
    let keyword_requests: Vec<(&str, Kind)> = keyword_indices
        .iter()
        .map(|&idx| (parsed[idx].query, parsed[idx].kind))
        .collect();
    let (keyword_results, (model_results, playbooks_result)) = rayon::join(
        || {
            index::find_batch(
                &library,
                &keyword_requests,
                5,
                index::BatchSearchMode::KeywordsOnly,
            )
        },
        || {
            rayon::join(
                || {
                    has_model.then(|| {
                        let model_requests: Vec<(&str, Kind)> =
                            parsed.iter().map(|q| (q.query, q.kind)).collect();
                        index::find_batch(
                            &library,
                            &model_requests,
                            5,
                            index::BatchSearchMode::WithModel,
                        )
                    })
                },
                check_playbooks_parallel,
            )
        },
    );

    let mut asked = [0; 2];
    let mut failed = [0; 2];
    let mut keyword_iter = keyword_indices.into_iter().zip(keyword_results).peekable();
    let mut model_iter = model_results.map(Vec::into_iter);
    for (idx, q) in parsed.iter().enumerate() {
        if let Some((_, matches)) = keyword_iter.next_if(|(ki, _)| *ki == idx) {
            check_ranking_match(0, "keywords", q, matches, &mut asked, &mut failed);
        }
        if let Some(matches) = model_iter.as_mut().and_then(Iterator::next) {
            check_ranking_match(
                1,
                "keywords and the embedding model",
                q,
                matches,
                &mut asked,
                &mut failed,
            );
        }
    }
    for (search, name) in [(0, "keywords"), (1, "keywords and the embedding model")] {
        if search == 1 && !has_model {
            println!("The embedding model is absent, so search with it is not checked");
        } else {
            println!(
                "{} of {} questions passed with {name}",
                asked[search] - failed[search],
                asked[search]
            );
        }
    }
    let (playbooks, per_playbook) = playbooks_result?;
    let unclean = report_playbooks(&playbooks, per_playbook);
    println!("{} open questions are recorded and not checked", open.len());
    let missing = index::records_without_vector();
    if let Some(first) = missing.first() {
        println!(
            "{} records have no vector of their current text in indexes/vectors.bin, such as {first}. Write it again with uvx xpd@latest find --write-vectors indexes/vectors.bin",
            missing.len()
        );
    }
    let failed = failed[0] + failed[1];
    anyhow::ensure!(failed == 0, "{failed} discovery questions failed");
    anyhow::ensure!(unclean == 0, "{unclean} playbooks have issues");
    anyhow::ensure!(
        missing.is_empty(),
        "{} records have no vector",
        missing.len()
    );
    Ok(())
}

fn uses_thread_pool(cmd: &Cmd) -> bool {
    match cmd {
        Cmd::Check(_)
        | Cmd::Fix(_)
        | Cmd::Plan(_)
        | Cmd::ApplyPlan(_)
        | Cmd::Audit(_)
        | Cmd::Map(_)
        | Cmd::Catalog(_)
        | Cmd::Lsp => true,
        Cmd::Find(args) => args.duplicates.is_some(),
        Cmd::Index(_)
        | Cmd::Present { .. }
        | Cmd::Charts { .. }
        | Cmd::Tables { .. }
        | Cmd::Views { .. }
        | Cmd::DataPrep { .. }
        | Cmd::TimeSeries { .. }
        | Cmd::FeatureEngineering { .. }
        | Cmd::Modeling { .. }
        | Cmd::MathOpt { .. }
        | Cmd::Dspy { .. }
        | Cmd::Quest { .. }
        | Cmd::Equiv { .. }
        | Cmd::Mcp(_)
        | Cmd::Completions { .. }
        | Cmd::Commands => false,
    }
}

/// Configures the global Rayon thread pool once from `--jobs`, `RAYON_NUM_THREADS`, or a
/// default cap of [`DEFAULT_MAX_THREADS`] bounded by [`std::thread::available_parallelism`].
fn configure_thread_pool(requested: Option<NonZeroUsize>) -> Result<()> {
    let threads = requested.map_or_else(env_or_default_worker_threads, NonZeroUsize::get);
    rayon::ThreadPoolBuilder::new()
        .num_threads(threads)
        .build_global()
        .with_context(|| format!("failed to initialize Rayon pool with {threads} worker threads"))
}

fn env_or_default_worker_threads() -> usize {
    let fallback = default_worker_threads();
    let Ok(raw) = std::env::var("RAYON_NUM_THREADS") else {
        return fallback;
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return fallback;
    }
    match trimmed.parse::<usize>() {
        Ok(0) => fallback,
        Ok(count) => count,
        Err(_) => {
            eprintln!(
                "xpd: ignoring invalid RAYON_NUM_THREADS={raw:?}; using {fallback} worker threads"
            );
            fallback
        }
    }
}

fn default_worker_threads() -> usize {
    std::thread::available_parallelism()
        .map_or(1, NonZeroUsize::get)
        .clamp(1, DEFAULT_MAX_THREADS)
}
