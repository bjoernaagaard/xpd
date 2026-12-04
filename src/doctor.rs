//! `xpd doctor`: strict-core and composable-overlay project verifier backed by Duroxide durable workflows.
//!
//! Read-only modes (`xpd doctor`, `xpd doctor --check`, `xpd doctor --dump-spec`, and `xpd audit`
//! integration) never boot Tokio or create `<git-common-dir>/xpd-ledger.sqlite`. Mutating and
//! lifecycle commands (`--apply`, `start`, `resume`, `waive`) execute the deterministic
//! `xpd.doctor.workflow` Duroxide orchestration with snapshot, lock refresh, convergence
//! verification, and automatic rollback on failure.

pub mod config;
pub mod migrate;
pub mod overlays;
pub mod planner;
pub(crate) mod probe;
pub mod render;
pub mod spec;
pub mod verify;
pub mod workflow;

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::Path;
use std::process::ExitCode;
use std::str::FromStr;

use anyhow::{Result, anyhow};
use clap::{Args, Subcommand};
use serde::Serialize;

use crate::output::{Format, redact};

use config::{Overlay, Waiver};
use planner::{DoctorPlan, DriftSeverity, PlanRequest, compute_plan};
use render::render_plan_text;
use verify::{ProbeMode, run_live_probes};
use workflow::{DoctorRunState, DoctorStage, read_doctor_debt};

const DRIFT_EXIT: u8 = 1;
const INVALID_EXIT: u8 = 2;

/// CLI arguments for `xpd doctor`.
#[derive(Debug, Args)]
#[command(after_long_help = "Examples:
  xpd doctor
  xpd doctor --check
  xpd doctor --apply --overlay uv-build,pure-lib
  xpd doctor --dump-spec --overlay uv-build,scientific
  xpd doctor start --overlay uv-build,bench
  xpd doctor waive ruff:S608 --reason \"table names come from constants\"
  xpd doctor status
  xpd doctor resume")]
pub(crate) struct DoctorArgs {
    /// Output format. Default: text on a terminal, json otherwise.
    #[arg(long, value_enum)]
    format: Option<Format>,
    /// Exit 1 on strict-core or overlay drift, including live ruff/ty/uv/pytest probes.
    #[arg(long, conflicts_with_all = ["apply", "dump_spec"])]
    check: bool,
    /// Apply changes through the durable `xpd.doctor.workflow` orchestration with rollback.
    #[arg(long, conflicts_with_all = ["check", "dump_spec"])]
    apply: bool,
    /// Print the composed `EffectiveSpec` JSON for the requested overlays without inspecting a project.
    #[arg(long)]
    dump_spec: bool,
    /// Add or override composable overlays (comma-separated or repeated).
    #[arg(long = "overlay", value_delimiter = ',')]
    overlays: Vec<String>,
    /// Durable workflow lifecycle subcommand.
    #[command(subcommand)]
    command: Option<DoctorSubcommand>,
}

/// Interactive durable workflow subcommands for `xpd doctor`.
#[derive(Debug, Subcommand)]
pub(crate) enum DoctorSubcommand {
    /// Start an interactive durable doctor workflow in `<git-common-dir>/xpd-ledger.sqlite`.
    Start {
        /// Composable overlays to include in this workflow run.
        #[arg(long = "overlay", value_delimiter = ',')]
        overlays: Vec<String>,
        /// Output format.
        #[arg(long, value_enum)]
        format: Option<Format>,
    },
    /// Show the latest durable doctor workflow state without creating the SQLite store.
    Status {
        /// Output format.
        #[arg(long, value_enum)]
        format: Option<Format>,
    },
    /// Resume the latest incomplete durable doctor workflow.
    Resume {
        /// Output format.
        #[arg(long, value_enum)]
        format: Option<Format>,
    },
    /// Record a strict-core waiver with mandatory rationale into `[tool.xpd.doctor]` and SQLite debt.
    Waive {
        /// Namespaced rule or setting identifier, such as `ruff:S608`.
        id: String,
        /// Mandatory non-empty explanation for waiving this strict invariant.
        #[arg(long)]
        reason: String,
        /// Optional file globs scoping this waiver.
        #[arg(long = "file")]
        files: Vec<String>,
        /// Composable overlays to include when updating `[tool.xpd.doctor]`.
        #[arg(long = "overlay", value_delimiter = ',')]
        overlays: Vec<String>,
        /// Output format.
        #[arg(long, value_enum)]
        format: Option<Format>,
    },
}

/// Read-only doctor rollup embedded into `xpd audit`.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct DoctorAuditSummary {
    pub(crate) schema: u32,
    pub(crate) revision: u32,
    pub(crate) overlays: Vec<String>,
    pub(crate) blocking_changes: usize,
    pub(crate) blocking_conflicts: usize,
    pub(crate) accepted_waivers: usize,
    pub(crate) new_accepted_waivers: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) workflow_status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) error: Option<String>,
}

impl DoctorAuditSummary {
    /// Whether any strict-core drift, conflict, or invalid config blocks `--strict-clean`.
    pub(crate) fn has_blocking(&self) -> bool {
        self.blocking_changes > 0 || self.blocking_conflicts > 0 || self.error.is_some()
    }
}

/// Computes a read-only doctor summary for `xpd audit` without creating SQLite or booting Tokio on fresh repos.
pub(crate) fn audit_summary(root: &Path) -> Option<DoctorAuditSummary> {
    if !root.join("pyproject.toml").is_file() {
        return None;
    }
    let debt = read_doctor_debt(root).ok().flatten();
    match compute_plan(root, &PlanRequest::default()) {
        Ok(plan) => {
            let blocking_changes = plan
                .changes
                .iter()
                .filter(|c| c.severity == DriftSeverity::Blocking)
                .count();
            let blocking_conflicts = plan
                .conflicts
                .iter()
                .filter(|c| c.severity == DriftSeverity::Blocking)
                .count();
            let accepted_waivers = debt.as_ref().map_or(plan.waivers.len(), |d| {
                d.accepted_waivers.max(plan.waivers.len())
            });
            let new_accepted_waivers = debt.as_ref().map_or(0, |d| d.new_accepted_waivers);
            Some(DoctorAuditSummary {
                schema: plan.schema,
                revision: plan.revision,
                overlays: plan
                    .overlays
                    .iter()
                    .map(|o| o.as_str().to_owned())
                    .collect(),
                blocking_changes,
                blocking_conflicts,
                accepted_waivers,
                new_accepted_waivers,
                workflow_status: debt.map(|d| d.status),
                error: None,
            })
        }
        Err(err) => Some(DoctorAuditSummary {
            schema: config::SCHEMA,
            revision: config::REVISION,
            overlays: Vec::new(),
            blocking_changes: 0,
            blocking_conflicts: 1,
            accepted_waivers: debt.as_ref().map_or(0, |d| d.accepted_waivers),
            new_accepted_waivers: debt.as_ref().map_or(0, |d| d.new_accepted_waivers),
            workflow_status: debt.map(|d| d.status),
            error: Some(redact(&format!("{err:#}"))),
        }),
    }
}

/// Returns benchmark hints from the repository's `bench` overlay for `xpd optimize`.
pub(crate) fn bench_hints(root: &Path) -> Vec<String> {
    if !root.join("pyproject.toml").is_file() {
        return Vec::new();
    }
    compute_plan(root, &PlanRequest::default())
        .map(|plan| plan.bench_hints)
        .unwrap_or_default()
}

impl DoctorArgs {
    /// Executes `xpd doctor` and prints redacted text or JSON output.
    pub(crate) fn run(self, default_format: Format) -> Result<ExitCode> {
        let mut out = String::new();
        let result = dispatch(self, default_format, &mut out)
            .map_err(|error| anyhow!(redact(&format!("{error:#}"))));
        print!("{}", redact(&out));
        result
    }
}

fn dispatch(args: DoctorArgs, default_format: Format, out: &mut String) -> Result<ExitCode> {
    let format = args.format.unwrap_or(default_format);
    if args.dump_spec {
        let overlays: BTreeSet<Overlay> = parse_overlays(&args.overlays)?.into_iter().collect();
        let spec = overlays::compose(&overlays)?;
        writeln!(out, "{}", serde_json::to_string_pretty(&spec)?)?;
        return Ok(ExitCode::SUCCESS);
    }

    let root = std::env::current_dir()?;
    if let Some(sub) = args.command {
        return run_subcommand(&root, sub, format, out);
    }

    let extra_overlays = parse_overlays(&args.overlays)?;
    if args.apply {
        let state = workflow::run_apply(&root, extra_overlays)?;
        render_run_state(&state, format, out)?;
        return Ok(match state.stage {
            DoctorStage::Completed => ExitCode::SUCCESS,
            DoctorStage::RolledBack | DoctorStage::Failed => ExitCode::from(DRIFT_EXIT),
            _ => ExitCode::from(INVALID_EXIT),
        });
    }

    let mut plan = match compute_plan(
        &root,
        &PlanRequest {
            extra_overlays,
            add_waiver: None,
        },
    ) {
        Ok(plan) => plan,
        Err(err) => {
            if args.check {
                writeln!(out, "doctor error: {err:#}")?;
                return Ok(ExitCode::from(INVALID_EXIT));
            }
            return Err(err);
        }
    };

    let probe_mode = if args.check {
        ProbeMode::Online
    } else {
        ProbeMode::Offline
    };
    let probes = run_live_probes(&root, probe_mode)?;
    plan.conflicts.extend(probes.findings);

    render_plan(&plan, format, out)?;
    if args.check {
        Ok(if plan.has_blocking_drift() {
            ExitCode::from(DRIFT_EXIT)
        } else {
            ExitCode::SUCCESS
        })
    } else {
        Ok(ExitCode::SUCCESS)
    }
}

fn run_subcommand(
    root: &Path,
    command: DoctorSubcommand,
    default_format: Format,
    out: &mut String,
) -> Result<ExitCode> {
    match command {
        DoctorSubcommand::Start { overlays, format } => {
            let parsed = parse_overlays(&overlays)?;
            let state = workflow::run_start(root, parsed)?;
            render_run_state(&state, format.unwrap_or(default_format), out)?;
            Ok(ExitCode::SUCCESS)
        }
        DoctorSubcommand::Status { format } => {
            let fmt = format.unwrap_or(default_format);
            match workflow::run_status(root)? {
                Some(state) => render_run_state(&state, fmt, out)?,
                None => match fmt {
                    Format::Json => writeln!(out, "null")?,
                    Format::Text => writeln!(out, "No durable doctor workflow recorded.")?,
                },
            }
            Ok(ExitCode::SUCCESS)
        }
        DoctorSubcommand::Resume { format } => {
            let state = workflow::run_resume(root)?;
            render_run_state(&state, format.unwrap_or(default_format), out)?;
            Ok(match state.stage {
                DoctorStage::Completed | DoctorStage::Planned => ExitCode::SUCCESS,
                _ => ExitCode::from(DRIFT_EXIT),
            })
        }
        DoctorSubcommand::Waive {
            id,
            reason,
            files,
            overlays,
            format,
        } => {
            let waiver = Waiver { id, reason, files };
            waiver.validate()?;
            let parsed = parse_overlays(&overlays)?;
            let state = workflow::run_waive(root, waiver, parsed)?;
            render_run_state(&state, format.unwrap_or(default_format), out)?;
            Ok(ExitCode::SUCCESS)
        }
    }
}

fn parse_overlays(raw: &[String]) -> Result<Vec<Overlay>> {
    let mut parsed = Vec::new();
    for item in raw {
        let trimmed = item.trim();
        if !trimmed.is_empty() {
            parsed.push(Overlay::from_str(trimmed)?);
        }
    }
    Ok(parsed)
}

fn render_plan(plan: &DoctorPlan, format: Format, out: &mut String) -> Result<()> {
    match format {
        Format::Json => writeln!(out, "{}", serde_json::to_string_pretty(plan)?)?,
        Format::Text => out.push_str(&render_plan_text(plan)),
    }
    Ok(())
}

fn render_run_state(state: &DoctorRunState, format: Format, out: &mut String) -> Result<()> {
    match format {
        Format::Json => writeln!(out, "{}", serde_json::to_string_pretty(state)?)?,
        Format::Text => {
            let overlays: Vec<&str> = state.overlays.iter().map(|o| o.as_str()).collect();
            let _ = writeln!(
                out,
                "doctor workflow {} (gen {}, stage {:?}, overlays: [{}], waivers: {})",
                state.instance_id,
                state.generation,
                state.stage,
                overlays.join(", "),
                state.waivers.len()
            );
            if let Some(error) = &state.error {
                let _ = writeln!(out, "error: {error}");
            }
        }
    }
    Ok(())
}
