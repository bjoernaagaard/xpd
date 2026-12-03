//! Verifies syntax and idempotence of rule fixes against a corpus in memory.

use std::collections::BTreeMap;
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;

use anyhow::{Context, Result, ensure};
use serde::Serialize;

use crate::catalog::Filters;
use crate::fix_safety::Applicability;
use crate::output::Format;
use crate::scan::{Fixed, MAX_FIX_PASSES, ScanCache, accepts_rewrite};
use crate::source::File;
use crate::workspace::Workspace;

#[derive(Debug, clap::Args)]
pub(crate) struct Args {
    /// Files or directories to verify.
    #[arg(default_value = ".")]
    paths: Vec<PathBuf>,
    /// Include fixes marked unsafe.
    #[arg(long)]
    unsafe_fixes: bool,
    /// Select a rule or package. Repeat to select several.
    #[arg(long = "rule", value_name = "NAME")]
    rules: Vec<String>,
    /// The project file to read instead of the nearest sgconfig.yml.
    #[arg(short, long, value_name = "PATH")]
    config: Option<PathBuf>,
    /// Output format. Defaults to text on a terminal and JSON otherwise.
    #[arg(long, value_enum)]
    format: Option<Format>,
    /// Maximum number of worker threads.
    #[arg(short = 'j', long, value_name = "NUM")]
    pub(crate) jobs: Option<NonZeroUsize>,
}

#[derive(Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "kebab-case")]
enum Kind {
    PassLimit,
    Parse,
    Idempotence,
}

#[derive(Serialize)]
struct Failure {
    file: PathBuf,
    kind: Kind,
    detail: String,
}

#[derive(Default)]
struct FileResult {
    modified: bool,
    by_rule: BTreeMap<String, usize>,
    failures: Vec<Failure>,
}

fn verify_file(
    file: File<'_>,
    original: &str,
    cache: &ScanCache<'_>,
    allowed: Applicability,
    loaded: &mut dyn FnMut(&str) -> bool,
) -> Result<Option<FileResult>> {
    let mut result = FileResult::default();
    let Some((first, _)) = cache.fix(
        file,
        original.to_owned(),
        allowed,
        None,
        &mut *loaded,
        |id| {
            *result.by_rule.entry(id.to_string()).or_default() += 1;
        },
    ) else {
        return Ok(None);
    };
    let mut fail = |kind, detail| {
        result.failures.push(Failure {
            file: file.path.to_owned(),
            kind,
            detail,
        });
    };
    let (source, applied) = match first {
        Fixed::PassLimit { source, count } => {
            fail(
                Kind::PassLimit,
                format!("first pass reached the limit of {MAX_FIX_PASSES} fix iterations"),
            );
            (source, count)
        }
        Fixed::Converged { source, count } => (source, count),
    };
    result.modified = source != original;
    if result.modified && !accepts_rewrite(file.path, original, &source) {
        fail(
            Kind::Parse,
            "rewritten source failed syntax validation".to_owned(),
        );
    }
    let Some((second, _)) = cache.fix(file, source.clone(), allowed, None, loaded, |_| {}) else {
        return Ok(None);
    };
    let (Fixed::Converged {
        source: after,
        count,
    }
    | Fixed::PassLimit {
        source: after,
        count,
    }) = second;
    if count > 0 || after != source {
        fail(
            Kind::Idempotence,
            format!("second pass applied {count} fixes"),
        );
    }
    if applied > 0 {
        let disk = file
            .disk
            .context("missing file path for fix verification")?;
        ensure!(
            std::fs::read(disk)? == original.as_bytes(),
            "{} changed on disk during fix verification",
            disk.display()
        );
    }
    Ok(Some(result))
}

#[derive(Default, Serialize)]
struct Report {
    files_scanned: usize,
    files_modified: usize,
    total_fixes: usize,
    pass_limit_failures: usize,
    parse_failures: usize,
    idempotence_failures: usize,
    by_rule: BTreeMap<String, usize>,
    failures: Vec<Failure>,
    elapsed_ms: u128,
}

impl Report {
    fn add(&mut self, file: FileResult) {
        self.files_scanned += 1;
        self.files_modified += usize::from(file.modified);
        for (id, count) in file.by_rule {
            *self.by_rule.entry(id).or_default() += count;
            self.total_fixes += count;
        }
        for failure in file.failures {
            match failure.kind {
                Kind::PassLimit => self.pass_limit_failures += 1,
                Kind::Parse => self.parse_failures += 1,
                Kind::Idempotence => self.idempotence_failures += 1,
            }
            self.failures.push(failure);
        }
    }

    fn print_text(&self) {
        println!(
            "{} files scanned, {} modified in memory, {} fixes from {} rules in {} ms",
            self.files_scanned,
            self.files_modified,
            self.total_fixes,
            self.by_rule.len(),
            self.elapsed_ms
        );
        for (id, count) in &self.by_rule {
            println!("{id}: {count}");
        }
        println!(
            "Failures: {} pass limit, {} parse, {} idempotence",
            self.pass_limit_failures, self.parse_failures, self.idempotence_failures
        );
        for failure in &self.failures {
            println!("{}: {}", failure.file.display(), failure.detail);
        }
    }
}

impl Args {
    pub(crate) fn run(self, default_format: Format) -> Result<ExitCode> {
        let start = Instant::now();
        let allowed = if self.unsafe_fixes {
            Applicability::Unsafe
        } else {
            Applicability::Safe
        };
        let filters = Filters {
            rules: self.rules,
            severity: None,
        };
        let (_, _, results) = Workspace::map_check_sources(
            std::env::current_dir()?,
            self.config.as_deref(),
            &filters,
            &self.paths,
            |file, source, cache, _, loaded| {
                let source =
                    source.with_context(|| format!("cannot verify {}", file.path.display()))?;
                verify_file(file, source, cache, allowed, loaded)
            },
        )?;
        let mut report = Report::default();
        for file in results.into_iter().flatten() {
            report.add(file);
        }
        report
            .failures
            .sort_by(|a, b| (&a.file, &a.kind).cmp(&(&b.file, &b.kind)));
        report.elapsed_ms = start.elapsed().as_millis();
        match self.format.unwrap_or(default_format) {
            Format::Text => report.print_text(),
            Format::Json => println!("{}", serde_json::to_string(&report)?),
        }
        Ok(if report.failures.is_empty() {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        })
    }
}
