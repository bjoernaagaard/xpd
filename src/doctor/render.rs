//! Human-readable text and JSON rendering for `xpd doctor` plans and workflow runs.

use std::fmt::Write as _;

use super::planner::{DoctorPlan, DriftSeverity};

/// Renders a [`DoctorPlan`] in concise human-readable text.
pub fn render_plan_text(plan: &DoctorPlan) -> String {
    let mut out = String::new();
    let overlays: Vec<&str> = plan.overlays.iter().map(|o| o.as_str()).collect();
    let _ = writeln!(out, "xpd doctor (overlays: [{}])", overlays.join(", "));

    if plan.changes.is_empty() && plan.conflicts.is_empty() {
        let _ = writeln!(out, "No drift detected.");
    } else {
        for change in &plan.changes {
            let tag = match change.severity {
                DriftSeverity::Blocking => "DRIFT",
                DriftSeverity::Advisory => "ADVICE",
                DriftSeverity::Waived => "WAIVED",
            };
            let _ = writeln!(
                out,
                "  [{tag}] {} ({}): {} -> {}",
                change.path, change.id, change.old, change.new
            );
        }
        for conflict in &plan.conflicts {
            let tag = match conflict.severity {
                DriftSeverity::Blocking => "CONFLICT",
                DriftSeverity::Advisory => "ADVICE",
                DriftSeverity::Waived => "WAIVED",
            };
            let _ = writeln!(
                out,
                "  [{tag}] {}: {}",
                conflict.file.display(),
                conflict.message
            );
        }
    }

    if !plan.managed_files.is_empty() {
        let _ = writeln!(out, "Managed files:");
        for file in &plan.managed_files {
            let _ = writeln!(out, "  {} ({})", file.path.display(), file.reason);
        }
    }

    if !plan.advice_notes.is_empty() {
        let _ = writeln!(out, "Advice notes (non-blocking guidance):");
        for note in &plan.advice_notes {
            let _ = writeln!(out, "  [NOTE] {note}");
        }
    }

    if !plan.probes.unverified.is_empty() {
        let _ = writeln!(out, "Unverified probes (not checked in this run):");
        for probe in &plan.probes.unverified {
            let _ = writeln!(out, "  [UNVERIFIED] {probe}");
        }
    }

    if !plan.bench_hints.is_empty() {
        let _ = writeln!(out, "Benchmark hints (for `xpd optimize`):");
        for hint in &plan.bench_hints {
            let _ = writeln!(out, "  {hint}");
        }
    }

    if !plan.diff.is_empty() {
        let _ = writeln!(out, "\n{}", plan.diff);
    }

    out
}
