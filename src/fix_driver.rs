//! Pure-`xpd` typed-hole fix plan extraction and application helpers for `xpd check`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result};

use crate::output::Format;
use crate::service::Session;

/// Emits parameterized fix plans for domain-judgment rules without editing files.
pub(crate) fn run_plan(session: &Session, paths: &[PathBuf], format: Format) -> Result<ExitCode> {
    let bundle = session.plan(paths)?;
    match format {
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

/// Applies answered fix plans from a JSON file (`-` reads stdin) atomically via rollback journal.
pub(crate) fn run_apply_plan(
    session: &Session,
    paths: &[PathBuf],
    plan_path: &Path,
    format: Format,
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
    let bundle: crate::fix_plan::plan::AnswerBundle =
        serde_json::from_str(&raw).context("invalid plan answers JSON")?;
    let report = session.apply_plan(paths, &bundle)?;
    match format {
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
