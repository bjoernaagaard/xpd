//! Verifies syntax and idempotence of rule fixes against a corpus in memory.

use std::collections::BTreeMap;
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::process::ExitCode;
use std::str::FromStr;
use std::time::Instant;

use anyhow::{Context, Result, ensure};
use serde::Serialize;

use crate::fix_safety::Applicability;
use crate::output::Format;
use crate::scan::{Fixed, MAX_FIX_PASSES, ScanCache, accepts_rewrite};
use crate::service::Session;
use crate::source::File;
use crate::workspace::Workspace;

/// One 1-based slice of a sharded `verify-fixes` run (`INDEX/TOTAL`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShardSpec {
    /// 1-based shard index in `1..=total`.
    pub index: usize,
    /// Total number of shards.
    pub total: usize,
}

impl ShardSpec {
    /// Returns whether this is shard 1, which runs non-sharded catalog and summary checks.
    #[must_use]
    pub const fn is_primary(self) -> bool {
        self.index == 1
    }

    /// Returns whether the 0-based item index belongs to this shard.
    #[must_use]
    pub const fn includes_index(self, item_index: usize) -> bool {
        item_index % self.total == self.index - 1
    }

    /// Returns whether `path` belongs to this shard using a deterministic FNV-1a hash.
    #[must_use]
    pub fn includes_path(self, path: &std::path::Path) -> bool {
        let total = u64::try_from(self.total).unwrap_or(u64::MAX);
        let target = u64::try_from(self.index - 1).unwrap_or(0);
        fnv1a_64(path.to_string_lossy().as_bytes()) % total == target
    }
}

impl FromStr for ShardSpec {
    type Err = String;

    fn from_str(s: &str) -> std::result::Result<Self, Self::Err> {
        let (index_str, total_str) = s
            .split_once('/')
            .ok_or_else(|| format!("invalid shard '{s}': expected INDEX/TOTAL"))?;
        let index: usize = index_str
            .parse()
            .map_err(|_| format!("invalid shard index in '{s}': expected positive integer"))?;
        let total: usize = total_str
            .parse()
            .map_err(|_| format!("invalid shard total in '{s}': expected positive integer"))?;
        if total == 0 {
            return Err(format!("invalid shard '{s}': total must be at least 1"));
        }
        if index == 0 || index > total {
            return Err(format!(
                "invalid shard '{s}': index must be between 1 and {total}"
            ));
        }
        Ok(Self { index, total })
    }
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

#[derive(Debug, clap::Args)]
pub struct Args {
    /// Files or directories to verify.
    #[arg(default_value = ".")]
    paths: Vec<PathBuf>,
    /// Include fixes marked unsafe.
    #[arg(long)]
    unsafe_fixes: bool,
    /// Also verify single-file parameterized fix plans in memory using their top candidates.
    #[arg(long)]
    verify_plans: bool,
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
    pub jobs: Option<NonZeroUsize>,
    /// Deterministic shard slice to run (1-based `INDEX/TOTAL`).
    #[arg(long, value_name = "INDEX/TOTAL")]
    pub shard: Option<ShardSpec>,
}

#[derive(Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "kebab-case")]
enum Kind {
    PassLimit,
    Parse,
    Idempotence,
    PlanApply,
    PlanNotCleared,
    UnfixedRule,
    DeadZone,
    DualMode,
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
    plans_verified: usize,
    brief_plans: usize,
    failures: Vec<Failure>,
}

fn verify_file(
    file: File<'_>,
    original: &str,
    cache: &ScanCache<'_>,
    settings: &crate::settings::Settings,
    allowed: Applicability,
    loaded: &mut (dyn FnMut(&str) -> bool + Send),
) -> Result<Option<FileResult>> {
    let mut result = FileResult::default();
    let Some(first) = cache.fix_without_report(
        file,
        original.to_owned(),
        allowed,
        settings,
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
    let Some(second) =
        cache.fix_without_report(file, source.clone(), allowed, settings, loaded, |_| {})
    else {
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

fn verify_rename_module_plan(
    root: &std::path::Path,
    file: File<'_>,
    item: &crate::fix_plan::plan::PlanItem,
    candidate: &serde_json::Map<String, serde_json::Value>,
    result: &mut FileResult,
) {
    let Some(new_path) = candidate
        .get("new_path")
        .and_then(serde_json::Value::as_str)
    else {
        return;
    };
    let from = file
        .disk
        .map_or_else(|| root.join(file.path), std::path::Path::to_path_buf);
    let to = root.join(new_path);
    match crate::fix_plan::move_module::plan_move_module(root, &from, &to) {
        Ok(_) => result.plans_verified += 1,
        Err(error) => result.failures.push(Failure {
            file: file.path.to_owned(),
            kind: Kind::PlanApply,
            detail: format!("plan {} ({}) failed: {error:#}", item.plan_id, item.rule),
        }),
    }
}

fn check_file_exclusivity(
    file: File<'_>,
    linted: &crate::scan::Linted,
    allowed: Applicability,
    result: &mut FileResult,
) {
    if allowed != Applicability::Unsafe {
        return;
    }
    for found in &linted.found {
        let issue = found.issue();
        if issue.fix.is_none() && issue.fix_plan.is_none() {
            result.failures.push(Failure {
                file: file.path.to_owned(),
                kind: Kind::DeadZone,
                detail: format!(
                    "{} at line {} has neither a fix nor a fixPlan",
                    found.id(),
                    issue.position.map_or(0, |p| p.line)
                ),
            });
        } else if issue.fix.is_some() && issue.fix_plan.is_some() {
            result.failures.push(Failure {
                file: file.path.to_owned(),
                kind: Kind::DualMode,
                detail: format!(
                    "{} at line {} emitted both a fix and a fixPlan",
                    found.id(),
                    issue.position.map_or(0, |p| p.line)
                ),
            });
        }
    }
}

struct PlanVerifyCtx<'a> {
    file: File<'a>,
    original: &'a str,
    original_parses: bool,
    original_repeats: usize,
    is_python: bool,
    settings: &'a crate::settings::Settings,
}

struct SingleRuleEntry<'a> {
    after_mode: crate::scan::ReportMode,
    cache: ScanCache<'a>,
}

struct SinglePlanOutcome {
    plans_verified: usize,
    failure: Option<Failure>,
}

fn verify_single_plan(
    ctx: &PlanVerifyCtx<'_>,
    rule_entry: &SingleRuleEntry<'_>,
    spec: &crate::fix_spec::FixPlanSpec,
    item: &crate::fix_plan::plan::PlanItem,
    candidate: &serde_json::Map<String, serde_json::Value>,
    before_count: usize,
) -> SinglePlanOutcome {
    let params: BTreeMap<String, serde_json::Value> = candidate
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let answer = crate::fix_plan::plan::PlanAnswer {
        plan_id: item.plan_id.clone(),
        file_sha256: Some(item.file_sha256.clone()),
        params,
    };
    match crate::fix_plan::plan_apply::apply_plan_tracking_target(
        spec,
        ctx.file,
        ctx.original,
        &item.range,
        &answer,
    ) {
        Ok((after, target)) => {
            let after_tree = crate::syntax::parse(&after);
            let valid_syntax = if ctx.is_python {
                ctx.original_parses
                    && crate::syntax::parses_python_cells(&after)
                    && crate::syntax::repeated_imports(&after_tree) <= ctx.original_repeats
            } else {
                accepts_rewrite(ctx.file.path, ctx.original, &after)
            };
            if !valid_syntax {
                return SinglePlanOutcome {
                    plans_verified: 0,
                    failure: Some(Failure {
                        file: ctx.file.path.to_owned(),
                        kind: Kind::PlanApply,
                        detail: format!(
                            "plan {} ({}) produced invalid syntax",
                            item.plan_id, item.rule
                        ),
                    }),
                };
            }
            let after_linted = rule_entry.cache.report_parsed(
                ctx.file,
                &after,
                &after_tree,
                ctx.settings,
                rule_entry.after_mode,
            );
            let after_count = after_linted
                .found
                .iter()
                .filter(|f| f.id().to_string() == item.rule)
                .count();
            let occurrence_cleared = !after_linted
                .found
                .iter()
                .any(|f| f.id().to_string() == item.rule && f.range == target);
            let cleared = match spec {
                crate::fix_spec::FixPlanSpec::InsertStatementBefore { template, .. }
                    if !template.contains("{receiver}") =>
                {
                    occurrence_cleared
                        && !after_linted.found.iter().any(|f| {
                            f.id().to_string() == item.rule
                                && matches!(
                                    f.fix_plan,
                                    Some(
                                        crate::fix_spec::FixPlanSpec::InsertStatementBefore { .. }
                                    )
                                )
                        })
                }
                _ => occurrence_cleared && after_count < before_count,
            };
            if cleared {
                SinglePlanOutcome {
                    plans_verified: 1,
                    failure: None,
                }
            } else {
                SinglePlanOutcome {
                    plans_verified: 0,
                    failure: Some(Failure {
                        file: ctx.file.path.to_owned(),
                        kind: Kind::PlanNotCleared,
                        detail: format!(
                            "plan {} ({}) applied cleanly but occurrence at line {} (bytes {:?}) did not clear (after={after_count}, was {before_count})",
                            item.plan_id, item.rule, item.line, target
                        ),
                    }),
                }
            }
        }
        Err(error) => SinglePlanOutcome {
            plans_verified: 0,
            failure: Some(Failure {
                file: ctx.file.path.to_owned(),
                kind: Kind::PlanApply,
                detail: format!("plan {} ({}) failed: {error:#}", item.plan_id, item.rule),
            }),
        },
    }
}

struct SinglePlanWork<'a> {
    rule_entry: &'a SingleRuleEntry<'a>,
    spec: &'a crate::fix_spec::FixPlanSpec,
    item: &'a crate::fix_plan::plan::PlanItem,
    candidate: &'a serde_json::Map<String, serde_json::Value>,
    before_count: usize,
}

fn build_single_rule_catalogs(
    cache: &ScanCache<'_>,
    plans: &[crate::fix_plan::plan::PlanItem],
    specs: &BTreeMap<(String, usize, usize), crate::fix_spec::FixPlanSpec>,
) -> BTreeMap<String, (crate::scan::ReportMode, crate::catalog::Catalog)> {
    let mut rule_catalogs: BTreeMap<String, (crate::scan::ReportMode, crate::catalog::Catalog)> =
        BTreeMap::new();
    for item in plans {
        if rule_catalogs.contains_key(&item.rule) {
            continue;
        }
        let Some(spec) = specs.get(&(item.rule.clone(), item.range.start, item.range.end)) else {
            continue;
        };
        if matches!(
            spec,
            crate::fix_spec::FixPlanSpec::RefactorBrief { .. }
                | crate::fix_spec::FixPlanSpec::RenameModule
        ) {
            continue;
        }
        let is_rust_analyzer = cache.catalog().packs.iter().any(|pack| {
            pack.rules
                .iter()
                .any(|rule| rule.rust_analyzer && rule.id.to_string() == item.rule)
        });
        let after_mode = if is_rust_analyzer {
            crate::scan::ReportMode::Full
        } else {
            crate::scan::ReportMode::FindingsOnly
        };
        let after_catalog = cache.catalog().with_rules_filter(vec![item.rule.clone()]);
        rule_catalogs.insert(item.rule.clone(), (after_mode, after_catalog));
    }
    rule_catalogs
}

fn collect_single_plan_work<'a>(
    root: &std::path::Path,
    file: File<'_>,
    plans: &'a [crate::fix_plan::plan::PlanItem],
    specs: &'a BTreeMap<(String, usize, usize), crate::fix_spec::FixPlanSpec>,
    before_counts: &BTreeMap<String, usize>,
    rule_caches: &'a BTreeMap<&str, SingleRuleEntry<'a>>,
    result: &mut FileResult,
) -> Vec<SinglePlanWork<'a>> {
    let mut single_work: Vec<SinglePlanWork<'a>> = Vec::new();
    for item in plans {
        let Some(spec) = specs.get(&(item.rule.clone(), item.range.start, item.range.end)) else {
            continue;
        };
        if matches!(spec, crate::fix_spec::FixPlanSpec::RefactorBrief { .. }) {
            result.brief_plans += 1;
            continue;
        }
        let candidates: Vec<&serde_json::Map<String, serde_json::Value>> = item
            .candidates
            .iter()
            .filter_map(serde_json::Value::as_object)
            .collect();
        if candidates.is_empty() {
            if matches!(
                spec,
                crate::fix_spec::FixPlanSpec::ReplaceNode {
                    choices,
                    default_value,
                    ..
                } if !choices.is_empty() || default_value.is_some()
            ) {
                result.failures.push(Failure {
                    file: file.path.to_owned(),
                    kind: Kind::PlanApply,
                    detail: format!(
                        "plan {} ({}) declared choices/defaultValue but emitted no candidate",
                        item.plan_id, item.rule
                    ),
                });
            }
            continue;
        }
        let before_count = before_counts.get(&item.rule).copied().unwrap_or(0);
        for candidate in candidates {
            if matches!(spec, crate::fix_spec::FixPlanSpec::RenameModule) {
                verify_rename_module_plan(root, file, item, candidate, result);
                continue;
            }
            let Some(rule_entry) = rule_caches.get(item.rule.as_str()) else {
                continue;
            };
            single_work.push(SinglePlanWork {
                rule_entry,
                spec,
                item,
                candidate,
                before_count,
            });
        }
    }
    single_work
}

fn verify_file_plans(
    root: &std::path::Path,
    file: File<'_>,
    original: &str,
    cache: &ScanCache<'_>,
    settings: &crate::settings::Settings,
    allowed: Applicability,
    result: &mut FileResult,
) {
    use rayon::prelude::*;

    let tree = crate::syntax::parse(original);
    let linted = cache.report_parsed(
        file,
        original,
        &tree,
        settings,
        crate::scan::ReportMode::Full,
    );
    check_file_exclusivity(file, &linted, allowed, result);
    let plans =
        crate::fix_plan::plan::extract_file_plans_from_linted(root, file, original, &tree, &linted);
    if plans.is_empty() {
        return;
    }
    let mut before_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut specs: BTreeMap<(String, usize, usize), crate::fix_spec::FixPlanSpec> = BTreeMap::new();
    for f in linted.found {
        let rule_name = f.id().to_string();
        *before_counts.entry(rule_name.clone()).or_default() += 1;
        if let Some(spec) = f.fix_plan {
            specs.insert((rule_name, f.range.start, f.range.end), spec);
        }
    }
    let rule_catalogs = build_single_rule_catalogs(cache, &plans, &specs);
    let rule_caches: BTreeMap<&str, SingleRuleEntry<'_>> = rule_catalogs
        .iter()
        .map(|(rule, (after_mode, catalog))| {
            (
                rule.as_str(),
                SingleRuleEntry {
                    after_mode: *after_mode,
                    cache: ScanCache::new(catalog),
                },
            )
        })
        .collect();
    let is_python = crate::source::language_of(file.path) == ast_grep_language::SupportLang::Python;
    let (original_parses, original_repeats) = if is_python {
        (
            crate::syntax::parses_python_cells(original),
            crate::syntax::repeated_imports(&tree),
        )
    } else {
        (true, 0)
    };
    let plan_ctx = PlanVerifyCtx {
        file,
        original,
        original_parses,
        original_repeats,
        is_python,
        settings,
    };
    let single_work = collect_single_plan_work(
        root,
        file,
        &plans,
        &specs,
        &before_counts,
        &rule_caches,
        result,
    );
    let outcomes: Vec<SinglePlanOutcome> = single_work
        .par_iter()
        .map(|work| {
            verify_single_plan(
                &plan_ctx,
                work.rule_entry,
                work.spec,
                work.item,
                work.candidate,
                work.before_count,
            )
        })
        .collect();
    for outcome in outcomes {
        result.plans_verified += outcome.plans_verified;
        if let Some(failure) = outcome.failure {
            result.failures.push(failure);
        }
    }
}

#[derive(Default, Serialize)]
struct Report {
    files_scanned: usize,
    files_modified: usize,
    total_fixes: usize,
    plans_verified: usize,
    workspace_plans_verified: usize,
    brief_plans: usize,
    pass_limit_failures: usize,
    parse_failures: usize,
    idempotence_failures: usize,
    plan_failures: usize,
    plan_not_cleared_failures: usize,
    unfixed_rule_failures: usize,
    dead_zone_failures: usize,
    dual_mode_failures: usize,
    by_rule: BTreeMap<String, usize>,
    failures: Vec<Failure>,
    elapsed_ms: u128,
}

impl Report {
    fn push_failure(&mut self, failure: Failure) {
        match failure.kind {
            Kind::PassLimit => self.pass_limit_failures += 1,
            Kind::Parse => self.parse_failures += 1,
            Kind::Idempotence => self.idempotence_failures += 1,
            Kind::PlanApply => self.plan_failures += 1,
            Kind::PlanNotCleared => self.plan_not_cleared_failures += 1,
            Kind::UnfixedRule => self.unfixed_rule_failures += 1,
            Kind::DeadZone => self.dead_zone_failures += 1,
            Kind::DualMode => self.dual_mode_failures += 1,
        }
        self.failures.push(failure);
    }

    fn add(&mut self, file: FileResult) {
        self.files_scanned += 1;
        self.files_modified += usize::from(file.modified);
        self.plans_verified += file.plans_verified;
        self.brief_plans += file.brief_plans;
        for (id, count) in file.by_rule {
            *self.by_rule.entry(id).or_default() += count;
            self.total_fixes += count;
        }
        for failure in file.failures {
            self.push_failure(failure);
        }
    }

    fn print_text(&self) {
        println!(
            "{} files scanned, {} modified in memory, {} fixes from {} rules, {} plans verified ({} brief) in {} ms",
            self.files_scanned,
            self.files_modified,
            self.total_fixes,
            self.by_rule.len(),
            self.plans_verified,
            self.brief_plans,
            self.elapsed_ms
        );
        for (id, count) in &self.by_rule {
            println!("{id}: {count}");
        }
        println!(
            "Failures: {} pass limit, {} parse, {} idempotence, {} plan, {} plan not cleared, {} unfixed rule, {} dead zone, {} dual mode",
            self.pass_limit_failures,
            self.parse_failures,
            self.idempotence_failures,
            self.plan_failures,
            self.plan_not_cleared_failures,
            self.unfixed_rule_failures,
            self.dead_zone_failures,
            self.dual_mode_failures
        );
        for failure in &self.failures {
            println!("{}: {}", failure.file.display(), failure.detail);
        }
    }
}

fn workflow_pack_for_path(path: &std::path::Path) -> Option<&'static str> {
    for component in path.components() {
        let Some(name) = component.as_os_str().to_str() else {
            continue;
        };
        if name == "feature-engineering" {
            return Some("feature-engineering");
        }
        if name == "time-series" {
            return Some("time-series");
        }
    }
    None
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PlanCheckMode {
    Skip,
    Verify,
}

struct WorkflowVerifyCtx<'a> {
    root: &'a std::path::Path,
    catalog: &'a crate::catalog::Catalog,
    settings: &'a crate::settings::Settings,
    allowed: Applicability,
    plans: PlanCheckMode,
}

fn verify_workflow_pack(
    ctx: &WorkflowVerifyCtx<'_>,
    file: File<'_>,
    original: &str,
    loaded: &mut (dyn FnMut(&str) -> bool + Send),
    result: &mut FileResult,
) -> Result<()> {
    let Some(pack_name) = workflow_pack_for_path(file.path) else {
        return Ok(());
    };
    let mut wf_catalog = ctx.catalog.with_rules_filter(vec![pack_name.to_owned()]);
    if !wf_catalog.packs.iter().any(|p| p.module == pack_name) {
        let mut selected = std::collections::HashSet::new();
        selected.insert(pack_name);
        let needed = std::collections::HashSet::new();
        wf_catalog.load_check_packs(&[], &needed, Some(&selected), None, None)?;
    }
    let wf_cache = ScanCache::new(&wf_catalog);
    if let Some(wf_res) = verify_file(file, original, &wf_cache, ctx.settings, ctx.allowed, loaded)?
    {
        result.modified |= wf_res.modified;
        for (rule, count) in wf_res.by_rule {
            *result.by_rule.entry(rule).or_default() += count;
        }
        result.failures.extend(wf_res.failures);
    }
    if ctx.plans == PlanCheckMode::Verify {
        verify_file_plans(
            ctx.root,
            file,
            original,
            &wf_cache,
            ctx.settings,
            ctx.allowed,
            result,
        );
    }
    Ok(())
}

fn merge_workspace_verify(
    report: &mut Report,
    ws_report: crate::fix_plan::workspace::WorkspaceVerifyReport,
) {
    for (rule, count) in ws_report.by_rule {
        *report.by_rule.entry(rule).or_default() += count;
        report.total_fixes += count;
    }
    for (file, detail) in ws_report.parse_failures {
        report.parse_failures += 1;
        report.failures.push(Failure {
            file,
            kind: Kind::Parse,
            detail,
        });
    }
    for (file, detail) in ws_report.idempotence_failures {
        report.idempotence_failures += 1;
        report.failures.push(Failure {
            file,
            kind: Kind::Idempotence,
            detail,
        });
    }
}

fn verify_workspace_targets(
    workspace: &Workspace,
    root: &std::path::Path,
    paths: &[PathBuf],
    plans: PlanCheckMode,
    shard: Option<ShardSpec>,
    report: &mut Report,
) -> Result<()> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    for path in paths {
        let abs = root.join(path);
        if abs.is_dir() {
            dirs.push(abs.clone());
            let untangle_sub = abs.join("untangle");
            if untangle_sub.is_dir() {
                dirs.push(untangle_sub);
            }
        }
    }
    let run_primary = shard.is_none_or(ShardSpec::is_primary);
    for dir in dirs {
        let Ok(canon_dir) = std::fs::canonicalize(&dir) else {
            continue;
        };
        let selected: Vec<PathBuf> = walk_python_relative(&canon_dir)?;
        if selected.is_empty() {
            continue;
        }
        if run_primary {
            let ws_report =
                crate::fix_plan::workspace::verify_in_memory(workspace, &canon_dir, &selected)?;
            merge_workspace_verify(report, ws_report);
        }
        if plans == PlanCheckMode::Verify {
            verify_workspace_plans_in_memory(workspace, &canon_dir, &selected, shard, report)?;
        }
    }
    Ok(())
}

#[derive(Default)]
struct WorkspacePlanOutcome {
    workspace_plans_verified: usize,
    plans_verified: usize,
    failures: Vec<Failure>,
}

fn verify_workspace_plans_in_memory(
    workspace: &Workspace,
    canon_dir: &std::path::Path,
    selected: &[PathBuf],
    shard: Option<ShardSpec>,
    report: &mut Report,
) -> Result<()> {
    use rayon::prelude::*;

    let originals: BTreeMap<PathBuf, String> = selected
        .iter()
        .filter_map(|rel| {
            let text = std::fs::read_to_string(canon_dir.join(rel)).ok()?;
            Some((rel.clone(), text))
        })
        .collect();
    let files: Vec<PathBuf> = originals.keys().cloned().collect();
    let sources: Vec<Option<String>> = originals.values().cloned().map(Some).collect();
    let mut plans = crate::fix_plan::plan::collect_workspace_plans_in_memory(
        workspace, canon_dir, &files, &sources,
    )?;
    plans.sort_by(|a, b| {
        (&a.file, a.range.start, a.range.end, &a.rule, &a.plan_id).cmp(&(
            &b.file,
            b.range.start,
            b.range.end,
            &b.rule,
            &b.plan_id,
        ))
    });
    let run_primary = shard.is_none_or(ShardSpec::is_primary);
    let mut work: Vec<(
        &crate::fix_plan::plan::PlanItem,
        &serde_json::Map<String, serde_json::Value>,
    )> = Vec::new();
    for item in &plans {
        if item.kind == "refactor-brief" {
            if run_primary {
                report.brief_plans += 1;
            }
            continue;
        }
        for candidate in item
            .candidates
            .iter()
            .filter_map(serde_json::Value::as_object)
        {
            work.push((item, candidate));
        }
    }
    let sharded_work: Vec<_> = work
        .into_iter()
        .enumerate()
        .filter(|&(idx, _)| shard.is_none_or(|spec| spec.includes_index(idx)))
        .map(|(_, entry)| entry)
        .collect();
    if sharded_work.is_empty() {
        return Ok(());
    }
    let session = crate::workspace_rules::InMemoryWorkspaceSession::new(canon_dir)?;
    let outcomes: Vec<WorkspacePlanOutcome> = sharded_work
        .par_iter()
        .map(|&(item, candidate)| {
            replay_workspace_plan_candidate(workspace, &session, &originals, item, candidate)
        })
        .collect::<Result<_>>()?;
    for outcome in outcomes {
        report.workspace_plans_verified += outcome.workspace_plans_verified;
        report.plans_verified += outcome.plans_verified;
        for failure in outcome.failures {
            report.push_failure(failure);
        }
    }
    Ok(())
}

fn workspace_rewrite(
    item: &crate::fix_plan::plan::PlanItem,
    answer: &crate::fix_plan::plan::PlanAnswer,
    before: &str,
) -> Result<Option<String>> {
    use crate::fix_plan::plan_apply::{apply_deletion_answer, apply_reexport_import_plan};
    let edits = match item.kind {
        "delete-orphaned-module" | "delete-unreferenced-def" => {
            let mut deletes = std::collections::BTreeSet::new();
            let mut updates = BTreeMap::new();
            apply_deletion_answer(
                item,
                answer,
                item.file.clone(),
                before,
                &mut deletes,
                &mut updates,
            )?;
            if deletes.contains(&item.file) {
                return Ok(None);
            }
            updates
                .remove(&item.file)
                .context("missing definition edits")?
        }
        "replace-node" if item.rule == "untangle/private-import-reexport" => {
            let tree = crate::syntax::parse(before);
            let node = crate::fix_plan::plan::node_at_range(&tree, &item.range)
                .context("missing target import")?;
            apply_reexport_import_plan(item, &node, answer)?
        }
        _ => anyhow::bail!("unhandled workspace candidate {}", item.kind),
    };
    Ok(Some(crate::codemod::files::apply_byte_edits(before, edits)))
}

fn replay_workspace_plan_candidate(
    workspace: &Workspace,
    session: &crate::workspace_rules::InMemoryWorkspaceSession,
    originals: &BTreeMap<PathBuf, String>,
    item: &crate::fix_plan::plan::PlanItem,
    candidate: &serde_json::Map<String, serde_json::Value>,
) -> Result<WorkspacePlanOutcome> {
    let mut outcome = WorkspacePlanOutcome::default();
    let params: BTreeMap<String, serde_json::Value> = candidate
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let answer = crate::fix_plan::plan::PlanAnswer {
        plan_id: item.plan_id.clone(),
        file_sha256: Some(item.file_sha256.clone()),
        params,
    };
    let Some(before) = originals.get(&item.file) else {
        anyhow::bail!("missing workspace source {}", item.file.display());
    };
    let after = match workspace_rewrite(item, &answer, before) {
        Ok(Some(after)) if accepts_rewrite(&item.file, before, &after) => after,
        Ok(Some(_)) => {
            outcome.failures.push(Failure {
                file: item.file.clone(),
                kind: Kind::Parse,
                detail: format!(
                    "workspace plan {} ({}) produced invalid syntax",
                    item.plan_id, item.rule
                ),
            });
            return Ok(outcome);
        }
        Ok(None) => {
            ensure!(
                item.kind == "delete-orphaned-module",
                "unexpected module deletion"
            );
            outcome.workspace_plans_verified += 1;
            outcome.plans_verified += 1;
            return Ok(outcome);
        }
        Err(error) => {
            outcome.failures.push(Failure {
                file: item.file.clone(),
                kind: Kind::PlanApply,
                detail: format!("workspace plan {} ({}): {error:#}", item.plan_id, item.rule),
            });
            return Ok(outcome);
        }
    };
    let cleared = if item.kind == "delete-unreferenced-def" {
        crate::untangle::verify_definition_removal(before, &after, item.line)
    } else {
        let mut replay = originals.clone();
        replay.insert(item.file.clone(), after);
        verify_import_clearance(workspace, session, &replay, item, &mut outcome)?
    };
    if !cleared {
        outcome.failures.push(Failure {
            file: item.file.clone(),
            kind: Kind::PlanNotCleared,
            detail: format!(
                "workspace plan {} ({}) did not clear occurrence at line {}",
                item.plan_id, item.rule, item.line
            ),
        });
        return Ok(outcome);
    }
    outcome.workspace_plans_verified += 1;
    outcome.plans_verified += 1;
    Ok(outcome)
}

fn verify_import_clearance(
    workspace: &Workspace,
    session: &crate::workspace_rules::InMemoryWorkspaceSession,
    replay: &BTreeMap<PathBuf, String>,
    item: &crate::fix_plan::plan::PlanItem,
    outcome: &mut WorkspacePlanOutcome,
) -> Result<bool> {
    let files: Vec<_> = replay.keys().cloned().collect();
    let sources: Vec<_> = replay.values().cloned().map(Some).collect();
    let pass = session.run(
        &workspace.catalog,
        &files,
        &sources,
        crate::untangle::WorkspaceScope::FullProject,
        &workspace.settings.untangle,
    )?;
    let cleared = !pass.issues.iter().any(|issue| {
        issue.id.to_string() == item.rule
            && issue.file == item.file
            && issue.position.is_some_and(|p| p.line == item.line)
    });
    let plans =
        crate::fix_plan::plan::build_workspace_plan_items(workspace, pass.issues, &files, &sources);
    if plans
        .iter()
        .any(|p| p.rule == item.rule && p.file == item.file && p.line == item.line)
    {
        outcome.failures.push(Failure {
            file: item.file.clone(),
            kind: Kind::Idempotence,
            detail: format!(
                "workspace plan {} ({}) re-emitted on second pass",
                item.plan_id, item.rule
            ),
        });
    }
    Ok(cleared)
}

fn verify_package_check_plans(workspace: &Workspace, report: &mut Report) {
    let baseline = "[project]\nname = \"sample\"\nversion = \"0.1.0\"\ndependencies = []\n";
    for pack in &workspace.catalog.packs {
        for check in workspace.catalog.active_package_checks(pack) {
            let group = check.target_dep_group();
            let mut params = BTreeMap::new();
            params.insert("package".to_owned(), serde_json::json!(check.package));
            params.insert("group".to_owned(), serde_json::json!(group));
            let answer = crate::fix_plan::plan::PlanAnswer {
                plan_id: format!("pyproject.toml:0:0:{}/{}", pack.module, check.id),
                file_sha256: None,
                params,
            };
            let first = match crate::fix_plan::plan_apply::apply_add_project_dependency(
                baseline, &answer,
            ) {
                Ok(out) => out,
                Err(error) => {
                    report.plan_failures += 1;
                    report.failures.push(Failure {
                        file: PathBuf::from("pyproject.toml"),
                        kind: Kind::PlanApply,
                        detail: format!(
                            "package-check plan {}/{} failed: {error:#}",
                            pack.module, check.id
                        ),
                    });
                    continue;
                }
            };
            match crate::fix_plan::plan_apply::apply_add_project_dependency(&first, &answer) {
                Ok(second) if second == first => report.plans_verified += 1,
                Ok(_) => {
                    report.plan_failures += 1;
                    report.failures.push(Failure {
                        file: PathBuf::from("pyproject.toml"),
                        kind: Kind::PlanApply,
                        detail: format!(
                            "package-check plan {}/{} was not idempotent",
                            pack.module, check.id
                        ),
                    });
                }
                Err(error) => {
                    report.plan_failures += 1;
                    report.failures.push(Failure {
                        file: PathBuf::from("pyproject.toml"),
                        kind: Kind::PlanApply,
                        detail: format!(
                            "package-check plan {}/{} second pass failed: {error:#}",
                            pack.module, check.id
                        ),
                    });
                }
            }
        }
    }
}

fn has_stale_no_fix_prose(markdown: &str) -> bool {
    let lower = markdown.to_ascii_lowercase();
    lower.contains("no automatic fix")
        || lower.contains("not automatically fixable")
        || lower.contains("cannot be fixed automatically")
}

fn verify_catalog_fix_coverage(workspace: &Workspace, report: &mut Report) {
    let mut checked_docs = std::collections::BTreeSet::new();
    for pack in &workspace.catalog.packs {
        for (idx, rule) in pack.rules.iter().enumerate() {
            let has_mode = !rule.config.fixer.is_empty()
                || rule.structural_fix.is_some()
                || rule.rewrite.is_some()
                || rule.workspace_fix
                || rule.rust_analyzer
                || rule.fix_plan.is_some();
            if !has_mode {
                report.unfixed_rule_failures += 1;
                report.failures.push(Failure {
                    file: PathBuf::from(format!("rules/{}", pack.module)),
                    kind: Kind::UnfixedRule,
                    detail: format!(
                        "rule {} (doc {idx}) has neither a fix nor a fixPlan",
                        rule.id
                    ),
                });
            } else if checked_docs.insert(rule.id.to_string())
                && let Some(markdown) = pack.doc(rule.id.name())
                && has_stale_no_fix_prose(markdown)
            {
                report.unfixed_rule_failures += 1;
                report.failures.push(Failure {
                    file: PathBuf::from(format!("rules/{}/{}.md", pack.module, rule.id.name())),
                    kind: Kind::UnfixedRule,
                    detail: format!(
                        "rule {} doc still claims no automatic fix despite declared fix or fixPlan",
                        rule.id
                    ),
                });
            }
            if let Some(crate::fix_spec::FixPlanSpec::ReplaceNode {
                choices,
                default_value: Some(dv),
                target,
                ..
            }) = &rule.fix_plan
            {
                if dv == "pass" {
                    report.plan_failures += 1;
                    report.failures.push(Failure {
                        file: PathBuf::from(format!("rules/{}", pack.module)),
                        kind: Kind::PlanApply,
                        detail: format!(
                            "rule {} (doc {idx}) replaceNode forbids defaultValue \"pass\"",
                            rule.id
                        ),
                    });
                } else if choices.is_empty()
                    && matches!(
                        target,
                        crate::fix_spec::ReplaceTarget::Call
                            | crate::fix_spec::ReplaceTarget::Statement
                            | crate::fix_spec::ReplaceTarget::Node
                    )
                {
                    report.plan_failures += 1;
                    report.failures.push(Failure {
                        file: PathBuf::from(format!("rules/{}", pack.module)),
                        kind: Kind::PlanApply,
                        detail: format!(
                            "rule {} (doc {idx}) choice-less replaceNode target {target:?} must use example, not defaultValue",
                            rule.id
                        ),
                    });
                }
            }
        }
    }
}

fn verify_harden_non_python(
    workspace: &Workspace,
    root: &std::path::Path,
    paths: &[PathBuf],
    allowed: Applicability,
    report: &mut Report,
) -> Result<()> {
    let cache = ScanCache::new(&workspace.catalog);
    for path in paths {
        let harden_dir = root.join(path).join("harden");
        let Ok(entries) = std::fs::read_dir(&harden_dir) else {
            continue;
        };
        for entry in entries.filter_map(Result::ok) {
            let file_path = entry.path();
            if !file_path.is_file() {
                continue;
            }
            let Some(ext) = file_path.extension().and_then(|e| e.to_str()) else {
                continue;
            };
            if !matches!(ext, "js" | "ts" | "tsx" | "go" | "rs") {
                continue;
            }
            let rel = file_path.strip_prefix(root).unwrap_or(&file_path);
            let source = std::fs::read_to_string(&file_path)?;
            let mut loaded = |_: &str| true;
            let default_settings = crate::settings::Settings::default();
            if let Some(res) = verify_file(
                File {
                    path: rel,
                    disk: Some(&file_path),
                },
                &source,
                &cache,
                &default_settings,
                allowed,
                &mut loaded,
            )? {
                report.add(res);
            }
        }
    }
    Ok(())
}

fn walk_python_relative(root: &std::path::Path) -> Result<Vec<PathBuf>> {
    let mut out: Vec<PathBuf> = crate::codemod::files::collect_python_files(root)?
        .into_iter()
        .filter_map(|p| p.strip_prefix(root).ok().map(PathBuf::from))
        .collect();
    out.sort();
    Ok(out)
}

impl Args {
    /// Builds the full-sample verification arguments used by `xtask gate`.
    #[must_use]
    pub fn for_samples_gate() -> Self {
        Self {
            paths: vec![PathBuf::from("samples")],
            unsafe_fixes: true,
            verify_plans: true,
            rules: Vec::new(),
            config: None,
            format: None,
            jobs: None,
            shard: None,
        }
    }

    /// Runs in-memory fix verification using terminal-aware default output formatting.
    pub fn run_cli(self) -> Result<ExitCode> {
        use std::io::IsTerminal as _;
        let default_format = if std::io::stdout().is_terminal() {
            Format::Text
        } else {
            Format::Json
        };
        self.run(default_format)
    }

    pub(crate) fn run(self, default_format: Format) -> Result<ExitCode> {
        let start = Instant::now();
        let allowed = if self.unsafe_fixes {
            Applicability::Unsafe
        } else {
            Applicability::Safe
        };
        let session = Session::with_rules(std::env::current_dir()?, self.config, self.rules);
        let verify_plans = self.verify_plans;
        let plans = if verify_plans {
            PlanCheckMode::Verify
        } else {
            PlanCheckMode::Skip
        };
        let run_workflow_checks = session.filters.rules.is_empty();
        let shard = self.shard;
        let run_primary = shard.is_none_or(ShardSpec::is_primary);
        let (workspace, _, results) = Workspace::map_check_sources(
            &session,
            &self.paths,
            |file, source, cache, settings, loaded| {
                if shard.is_some_and(|spec| !spec.includes_path(file.path)) {
                    return Ok(None);
                }
                let source =
                    source.with_context(|| format!("cannot verify {}", file.path.display()))?;
                let mut res = verify_file(file, source, cache, settings, allowed, loaded)?;
                if let Some(file_res) = res.as_mut() {
                    if verify_plans {
                        verify_file_plans(
                            &session.root,
                            file,
                            source,
                            cache,
                            settings,
                            allowed,
                            file_res,
                        );
                    }
                    if run_workflow_checks {
                        let wf_ctx = WorkflowVerifyCtx {
                            root: &session.root,
                            catalog: cache.catalog(),
                            settings,
                            allowed,
                            plans,
                        };
                        verify_workflow_pack(&wf_ctx, file, source, loaded, file_res)?;
                    }
                }
                Ok(res)
            },
        )?;
        let mut report = Report::default();
        for file in results.into_iter().flatten() {
            report.add(file);
        }
        if verify_plans && run_primary {
            verify_package_check_plans(&workspace, &mut report);
            if self.unsafe_fixes && run_workflow_checks {
                verify_catalog_fix_coverage(&workspace, &mut report);
            }
        }
        if self.unsafe_fixes && run_workflow_checks {
            verify_workspace_targets(
                &workspace,
                &session.root,
                &self.paths,
                plans,
                shard,
                &mut report,
            )?;
            if run_primary {
                verify_harden_non_python(
                    &workspace,
                    &session.root,
                    &self.paths,
                    allowed,
                    &mut report,
                )?;
            }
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

#[cfg(test)]
#[path = "../tests/unit/verify_plans.rs"]
mod tests;
