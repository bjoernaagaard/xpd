//! Deterministic finding clustering, context-budgeted review packets, and coverage summaries.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use anyhow::{Result, ensure};
use clap::ValueEnum;
use serde::Serialize;

use super::{ChecklistEntry, FindingPlace, LedgerEntry, LedgerKind, WorkflowId};
use crate::optimize::pytest_capture::{PytestCapture, PytestNodeCost};

/// Lines of context shown before and after a line-anchored finding inside a review packet.
const EXCERPT_RADIUS: usize = 8;
/// Default number of leading lines shown for a file-level finding or checklist-only module.
const FILE_HEADER_LINES: usize = 40;

/// How ledger findings are clustered before planning or packet slicing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, ValueEnum, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum GroupBy {
    /// Keep the default flat per-kind listing.
    #[default]
    None,
    /// Group findings and checklist items by owning module path.
    Module,
    /// Group related findings by shared kind and anchor files.
    Cause,
}

/// Compact serializable view of one finding inside a cluster or review packet.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct ClusterFinding {
    pub(crate) id: String,
    pub(crate) kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) source_rule: Option<String>,
    pub(crate) places: Vec<FindingPlace>,
    pub(crate) evidence: String,
}

/// Measured pytest cost attached to one module cluster when `--pytest-capture` is supplied.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct PytestModulePacket {
    pub(crate) module: String,
    pub(crate) resolved: bool,
    pub(crate) seconds: f64,
    pub(crate) cases: usize,
    pub(crate) share: Option<f64>,
    pub(crate) suite_elapsed_seconds: Option<f64>,
    pub(crate) suite_elapsed_source: Option<String>,
    pub(crate) nodes: Vec<PytestNodeCost>,
}

/// One deterministic work cluster built from ledger findings and module checklist items.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct FindingCluster {
    pub(crate) cluster_id: String,
    pub(crate) label: String,
    pub(crate) files: Vec<String>,
    pub(crate) kinds: Vec<String>,
    pub(crate) finding_ids: Vec<String>,
    pub(crate) weight: usize,
    pub(crate) findings: Vec<ClusterFinding>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) checklist: Vec<ChecklistEntry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) pytest: Option<PytestModulePacket>,
}

/// Bounded source excerpt included in a review packet.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct ContextExcerpt {
    pub(crate) path: String,
    pub(crate) start_line: usize,
    pub(crate) end_line: usize,
    pub(crate) lines: String,
}

/// One context-budgeted slice of work emitted by `--packet <N>`.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct ReviewPacket {
    pub(crate) packet: usize,
    pub(crate) total_packets: usize,
    pub(crate) budget_lines: usize,
    pub(crate) used_lines: usize,
    pub(crate) truncated: bool,
    pub(crate) cluster: FindingCluster,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) excerpts: Vec<ContextExcerpt>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) next_command: Option<String>,
}

/// Deterministic module and checklist review coverage counters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub(crate) struct ReviewCoverage {
    pub(crate) reviewed_modules: usize,
    pub(crate) total_modules: usize,
    pub(crate) unreviewed_modules: usize,
    pub(crate) answered_questions: usize,
    pub(crate) total_questions: usize,
}

impl ReviewCoverage {
    /// Computes module and checklist coverage from surveyed checklist entries and settled ids.
    pub(crate) fn from_checklist(
        checklist: &[ChecklistEntry],
        answered_ids: &BTreeSet<String>,
    ) -> Option<Self> {
        if checklist.is_empty() {
            return None;
        }
        let mut by_module: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
        let mut answered_questions = 0;
        for item in checklist {
            let settled = item.answer.is_some() || answered_ids.contains(&item.id);
            if settled {
                answered_questions += 1;
            }
            let entry = by_module.entry(item.file.as_str()).or_insert((0, 0));
            entry.0 += 1;
            if settled {
                entry.1 += 1;
            }
        }
        let total_modules = by_module.len();
        let reviewed_modules = by_module
            .values()
            .filter(|(total, done)| *total > 0 && done == total)
            .count();
        Some(Self {
            reviewed_modules,
            total_modules,
            unreviewed_modules: total_modules.saturating_sub(reviewed_modules),
            answered_questions,
            total_questions: checklist.len(),
        })
    }

    /// Computes module and checklist coverage from `(item_id, file)` pairs and settled ids.
    pub(crate) fn from_item_files(
        items: &[(String, String)],
        answered_ids: &BTreeSet<String>,
    ) -> Option<Self> {
        if items.is_empty() {
            return None;
        }
        let mut by_module: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
        let mut answered_questions = 0;
        for (id, file) in items {
            let settled = answered_ids.contains(id);
            if settled {
                answered_questions += 1;
            }
            let entry = by_module.entry(file.as_str()).or_insert((0, 0));
            entry.0 += 1;
            if settled {
                entry.1 += 1;
            }
        }
        let total_modules = by_module.len();
        let reviewed_modules = by_module
            .values()
            .filter(|(total, done)| *total > 0 && done == total)
            .count();
        Some(Self {
            reviewed_modules,
            total_modules,
            unreviewed_modules: total_modules.saturating_sub(reviewed_modules),
            answered_questions,
            total_questions: items.len(),
        })
    }

    /// Formats a one-line human-readable coverage summary.
    pub(crate) fn summary_line(self) -> String {
        format!(
            "Review coverage: {}/{} modules settled ({} remaining), {}/{} checklist items answered",
            self.reviewed_modules,
            self.total_modules,
            self.unreviewed_modules,
            self.answered_questions,
            self.total_questions,
        )
    }
}

/// Groups findings and checklist items deterministically by `mode`.
pub(crate) fn build_clusters<K: LedgerKind>(
    findings: &[LedgerEntry<K>],
    checklist: &[ChecklistEntry],
    mode: GroupBy,
) -> Vec<FindingCluster> {
    let effective = match mode {
        GroupBy::None => GroupBy::Module,
        other => other,
    };
    let mut grouped: BTreeMap<String, ClusterBuilder> = BTreeMap::new();
    let mut covered_files: BTreeSet<String> = BTreeSet::new();

    for entry in findings {
        let (cluster_id, label) = cluster_key(entry, effective);
        let builder = grouped
            .entry(cluster_id.clone())
            .or_insert_with(|| ClusterBuilder::new(cluster_id, label));
        builder.push_finding(entry);
        for place in &entry.finding.places {
            covered_files.insert(place.path.clone());
        }
    }

    let mut checklist_by_file: BTreeMap<&str, Vec<ChecklistEntry>> = BTreeMap::new();
    for item in checklist {
        checklist_by_file
            .entry(item.file.as_str())
            .or_default()
            .push(item.clone());
    }

    for builder in grouped.values_mut() {
        for file in &builder.files {
            if let Some(items) = checklist_by_file.get(file.as_str()) {
                for item in items {
                    if !builder.checklist_ids.contains(&item.id) {
                        builder.checklist_ids.insert(item.id.clone());
                        builder.checklist.push(item.clone());
                    }
                }
            }
        }
    }

    for (file, items) in checklist_by_file {
        if covered_files.contains(file) {
            continue;
        }
        let cluster_id = format!("review:{file}");
        let builder = grouped
            .entry(cluster_id.clone())
            .or_insert_with(|| ClusterBuilder::new(cluster_id, format!("{file} (review)")));
        builder.files.insert(file.to_owned());
        for item in items {
            if builder.checklist_ids.insert(item.id.clone()) {
                builder.checklist.push(item);
            }
        }
    }

    let mut clusters: Vec<FindingCluster> =
        grouped.into_values().map(ClusterBuilder::finish).collect();
    clusters.sort_by(|left, right| {
        right
            .weight
            .cmp(&left.weight)
            .then_with(|| right.finding_ids.len().cmp(&left.finding_ids.len()))
            .then_with(|| left.cluster_id.cmp(&right.cluster_id))
    });
    clusters
}

/// Unions measured pytest modules into module-grouped clusters, ordering timed modules first
/// by unrounded time descending then canonical module name ascending, followed by static-only
/// modules in their existing order.
pub(crate) fn merge_pytest_modules(clusters: &mut Vec<FindingCluster>, capture: &PytestCapture) {
    let mut nodes_by_module: BTreeMap<(&str, bool), Vec<PytestNodeCost>> = BTreeMap::new();
    for node in &capture.nodes {
        nodes_by_module
            .entry((node.module.as_str(), node.resolved))
            .or_default()
            .push(node.clone());
    }
    let mut remaining: BTreeMap<(String, bool), PytestModulePacket> = BTreeMap::new();
    for module in &capture.modules {
        let nodes = nodes_by_module
            .remove(&(module.module.as_str(), module.resolved))
            .unwrap_or_default();
        remaining.insert(
            (module.module.clone(), module.resolved),
            PytestModulePacket {
                module: module.module.clone(),
                resolved: module.resolved,
                seconds: module.seconds,
                cases: module.cases,
                share: module.share,
                suite_elapsed_seconds: capture.suite_elapsed_seconds,
                suite_elapsed_source: capture.suite_elapsed_source.clone(),
                nodes,
            },
        );
    }

    let mut static_only = Vec::new();
    let mut timed = Vec::new();
    for mut cluster in clusters.drain(..) {
        let key_path = cluster
            .files
            .first()
            .map_or(cluster.label.as_str(), String::as_str)
            .trim_start_matches("./");
        if let Some(packet) = remaining.remove(&(key_path.to_owned(), true)) {
            cluster.pytest = Some(packet);
            timed.push(cluster);
        } else {
            static_only.push(cluster);
        }
    }

    for ((module, resolved), packet) in remaining {
        timed.push(FindingCluster {
            cluster_id: format!("module:{module}"),
            label: module.clone(),
            files: if resolved { vec![module] } else { Vec::new() },
            kinds: Vec::new(),
            finding_ids: Vec::new(),
            weight: 0,
            findings: Vec::new(),
            checklist: Vec::new(),
            pytest: Some(packet),
        });
    }

    timed.sort_by(|left, right| {
        let ls = left.pytest.as_ref().map_or(0.0, |p| p.seconds);
        let rs = right.pytest.as_ref().map_or(0.0, |p| p.seconds);
        rs.total_cmp(&ls).then_with(|| left.label.cmp(&right.label))
    });
    clusters.extend(timed);
    clusters.extend(static_only);
}

/// Builds one 1-indexed context-budgeted [`ReviewPacket`] from `clusters`.
pub(crate) fn build_packet(
    workflow: WorkflowId,
    group_by: GroupBy,
    clusters: &[FindingCluster],
    packet_index: usize,
    budget_lines: usize,
    base_dir: &Path,
) -> Result<ReviewPacket> {
    ensure!(packet_index >= 1, "--packet is 1-indexed (start at 1)");
    ensure!(
        !clusters.is_empty(),
        "no findings or checklist clusters are available for --packet"
    );
    ensure!(
        packet_index <= clusters.len(),
        "--packet {packet_index} is out of range (1..={})",
        clusters.len()
    );
    let cluster = clusters[packet_index - 1].clone();
    let ranges = excerpt_ranges(&cluster);
    let (excerpts, used_lines, truncated) = read_budgeted_excerpts(&ranges, budget_lines, base_dir);
    let next_command = (packet_index < clusters.len()).then(|| {
        let mode = match group_by {
            GroupBy::Cause => " --group-by cause",
            GroupBy::None | GroupBy::Module => "",
        };
        format!(
            "xpd {}{mode} --packet {} --budget-lines {budget_lines}",
            workflow.cli_path(),
            packet_index + 1
        )
    });
    Ok(ReviewPacket {
        packet: packet_index,
        total_packets: clusters.len(),
        budget_lines,
        used_lines,
        truncated,
        cluster,
        excerpts,
        next_command,
    })
}

/// Formats grouped clusters as compact plain text.
pub(crate) fn render_clusters_text(clusters: &[FindingCluster]) -> String {
    let mut text = String::new();
    let _ = writeln!(text, "\nClusters: {}", clusters.len());
    for (index, cluster) in clusters.iter().enumerate() {
        let kinds = if cluster.kinds.is_empty() {
            "review".to_owned()
        } else {
            cluster.kinds.join(", ")
        };
        let _ = writeln!(
            text,
            "\n  [{}] {} ({} findings, {} checklist, kinds: {kinds})",
            index + 1,
            cluster.label,
            cluster.findings.len(),
            cluster.checklist.len(),
        );
        for finding in &cluster.findings {
            let places: Vec<String> = finding
                .places
                .iter()
                .take(3)
                .map(FindingPlace::text)
                .collect();
            let _ = writeln!(
                text,
                "    {}  [{}]  {}  {}",
                finding.id,
                finding.kind,
                places.join(", "),
                finding.evidence
            );
        }
        if !cluster.checklist.is_empty() {
            let _ = writeln!(text, "    Checklist:");
            for item in &cluster.checklist {
                let _ = writeln!(text, "      {}  {}", item.id, item.text);
            }
        }
    }
    text
}

/// Formats one [`ReviewPacket`] as plain text.
pub(crate) fn render_packet_text(header: &str, packet: &ReviewPacket) -> String {
    let mut text = header.to_owned();
    let _ = writeln!(
        text,
        "\nPacket {}/{}: {} ({} findings, {} checklist, {}/{} lines{})",
        packet.packet,
        packet.total_packets,
        packet.cluster.label,
        packet.cluster.findings.len(),
        packet.cluster.checklist.len(),
        packet.used_lines,
        packet.budget_lines,
        if packet.truncated { ", truncated" } else { "" },
    );
    if let Some(pytest) = &packet.cluster.pytest {
        let share = pytest
            .share
            .map_or_else(|| "n/a".to_owned(), |s| format!("{:.1}%", s * 100.0));
        let elapsed = match (
            pytest.suite_elapsed_seconds,
            pytest.suite_elapsed_source.as_deref(),
        ) {
            (Some(secs), Some(source)) => format!("{secs:.2}s ({source})"),
            (Some(secs), None) => format!("{secs:.2}s"),
            (None, _) => "absent".to_owned(),
        };
        let _ = writeln!(
            text,
            "\nPytest cost: {} {:.2}s ({} cases, share {share}, suite elapsed {elapsed})",
            pytest.module, pytest.seconds, pytest.cases
        );
        for node in pytest.nodes.iter().take(10) {
            let phase_text = match &node.phases {
                Some(phases) => format!(
                    " [setup: {}, call: {}, teardown: {}]",
                    format_opt_secs(phases.setup_seconds),
                    format_opt_secs(phases.call_seconds),
                    format_opt_secs(phases.teardown_seconds),
                ),
                None => " [phases: absent]".to_owned(),
            };
            let _ = writeln!(text, "  {:.2}s  {}{phase_text}", node.seconds, node.node_id);
        }
    }
    if !packet.cluster.findings.is_empty() {
        let _ = writeln!(text, "\nFindings:");
        for finding in &packet.cluster.findings {
            let places: Vec<String> = finding.places.iter().map(FindingPlace::text).collect();
            let _ = writeln!(
                text,
                "  {}  [{}]  {}  {}",
                finding.id,
                finding.kind,
                places.join(", "),
                finding.evidence
            );
        }
    }
    if !packet.cluster.checklist.is_empty() {
        let _ = writeln!(text, "\nChecklist:");
        for item in &packet.cluster.checklist {
            let _ = writeln!(text, "  {}  {}", item.id, item.text);
        }
    }
    if !packet.excerpts.is_empty() {
        let _ = writeln!(text, "\nContext:");
        for excerpt in &packet.excerpts {
            let _ = writeln!(
                text,
                "\n--- {}:{}-{} ---\n{}",
                excerpt.path, excerpt.start_line, excerpt.end_line, excerpt.lines
            );
        }
    }
    if let Some(next) = &packet.next_command {
        let _ = writeln!(text, "\nNext packet: {next}");
    }
    text
}

fn format_opt_secs(value: Option<f64>) -> String {
    value.map_or_else(|| "absent".to_owned(), |secs| format!("{secs:.2}s"))
}

struct ClusterBuilder {
    cluster_id: String,
    label: String,
    files: BTreeSet<String>,
    kinds: BTreeSet<String>,
    finding_ids: Vec<String>,
    weight: usize,
    findings: Vec<ClusterFinding>,
    checklist_ids: BTreeSet<String>,
    checklist: Vec<ChecklistEntry>,
}

impl ClusterBuilder {
    fn new(cluster_id: String, label: String) -> Self {
        Self {
            cluster_id,
            label,
            files: BTreeSet::new(),
            kinds: BTreeSet::new(),
            finding_ids: Vec::new(),
            weight: 0,
            findings: Vec::new(),
            checklist_ids: BTreeSet::new(),
            checklist: Vec::new(),
        }
    }

    fn push_finding<K: LedgerKind>(&mut self, entry: &LedgerEntry<K>) {
        let kind_name = entry.finding.kind.name();
        for place in &entry.finding.places {
            self.files.insert(place.path.clone());
        }
        self.kinds.insert(kind_name.clone());
        self.finding_ids.push(entry.id.clone());
        self.weight += entry.finding.weight.max(1);
        self.findings.push(ClusterFinding {
            id: entry.id.clone(),
            kind: kind_name,
            source_rule: entry.source_rule.clone(),
            places: entry.finding.places.clone(),
            evidence: entry.finding.evidence.clone(),
        });
    }

    fn finish(self) -> FindingCluster {
        FindingCluster {
            cluster_id: self.cluster_id,
            label: self.label,
            files: self.files.into_iter().collect(),
            kinds: self.kinds.into_iter().collect(),
            finding_ids: self.finding_ids,
            weight: self.weight,
            findings: self.findings,
            checklist: self.checklist,
            pytest: None,
        }
    }
}

fn cluster_key<K: LedgerKind>(entry: &LedgerEntry<K>, mode: GroupBy) -> (String, String) {
    let primary = entry
        .finding
        .places
        .first()
        .map_or("(workspace)", |place| place.path.as_str());
    match mode {
        GroupBy::None | GroupBy::Module => (format!("module:{primary}"), primary.to_owned()),
        GroupBy::Cause => {
            let kind = entry.finding.kind.name();
            let unique_files: BTreeSet<&str> = entry
                .finding
                .places
                .iter()
                .map(|place| place.path.as_str())
                .collect();
            if unique_files.len() > 1 {
                let joined: Vec<&str> = unique_files.into_iter().collect();
                let key = joined.join(",");
                (format!("cause:{kind}:{key}"), format!("{kind} ({key})"))
            } else {
                (
                    format!("cause:{kind}:{primary}"),
                    format!("{kind} in {primary}"),
                )
            }
        }
    }
}

fn excerpt_ranges(cluster: &FindingCluster) -> BTreeMap<String, Vec<(usize, usize)>> {
    let mut raw: BTreeMap<String, Vec<(usize, usize)>> = BTreeMap::new();
    for finding in &cluster.findings {
        for place in &finding.places {
            let (start, end) = match (place.line, place.end_line) {
                (Some(line), Some(end_line)) => (
                    line.saturating_sub(EXCERPT_RADIUS).max(1),
                    end_line + EXCERPT_RADIUS,
                ),
                (Some(line), None) => (
                    line.saturating_sub(EXCERPT_RADIUS).max(1),
                    line + EXCERPT_RADIUS,
                ),
                (None, _) => (1, FILE_HEADER_LINES),
            };
            raw.entry(place.path.clone())
                .or_default()
                .push((start, end));
        }
    }
    for file in &cluster.files {
        raw.entry(file.clone())
            .or_insert_with(|| vec![(1, FILE_HEADER_LINES)]);
    }
    for ranges in raw.values_mut() {
        ranges.sort_unstable();
        let mut merged: Vec<(usize, usize)> = Vec::new();
        for (start, end) in ranges.drain(..) {
            if let Some(last) = merged.last_mut()
                && start <= last.1 + 1
            {
                last.1 = last.1.max(end);
            } else {
                merged.push((start, end));
            }
        }
        *ranges = merged;
    }
    raw
}

fn read_budgeted_excerpts(
    ranges: &BTreeMap<String, Vec<(usize, usize)>>,
    budget_lines: usize,
    base_dir: &Path,
) -> (Vec<ContextExcerpt>, usize, bool) {
    let mut excerpts = Vec::new();
    let mut used = 0;
    let mut truncated = false;
    for (path, windows) in ranges {
        let candidate = Path::new(path);
        let text =
            fs::read_to_string(candidate).or_else(|_| fs::read_to_string(base_dir.join(candidate)));
        let Ok(text) = text else {
            continue;
        };
        let all_lines: Vec<&str> = text.lines().collect();
        if all_lines.is_empty() {
            continue;
        }
        for &(start, end) in windows {
            if used >= budget_lines {
                truncated = true;
                break;
            }
            let clamped_start = start.min(all_lines.len()).max(1);
            let clamped_end = end.min(all_lines.len());
            if clamped_start > clamped_end {
                continue;
            }
            let remaining = budget_lines - used;
            let available = clamped_end - clamped_start + 1;
            let take = available.min(remaining);
            if take < available {
                truncated = true;
            }
            let actual_end = clamped_start + take - 1;
            let mut body = String::new();
            for line_no in clamped_start..=actual_end {
                let _ = writeln!(body, "{line_no:>4} | {}", all_lines[line_no - 1]);
            }
            used += take;
            excerpts.push(ContextExcerpt {
                path: path.clone(),
                start_line: clamped_start,
                end_line: actual_end,
                lines: body.trim_end_matches('\n').to_owned(),
            });
        }
    }
    (excerpts, used, truncated)
}
