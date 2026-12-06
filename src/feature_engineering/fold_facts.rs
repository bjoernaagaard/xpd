//! Runtime fold-ablation adapter runner and evidence parsing for `xpd feature-engineering`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::Path;

use anyhow::{Context as _, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::ledger::adapter_runner::invoke_adapter;

use super::{FeatureKind, Manifest};

const RUNNER: &str = include_str!("../../py/feature_facts.py");
const MINIMUM_CORRELATION_PAIRS: u32 = 3;
const MINIMUM_CORRELATION: f64 = 0.95;
const TOLERANCE: f64 = 1e-8;

#[derive(Debug, Deserialize, Serialize)]
struct Protocol {
    development_fingerprint: String,
    split_fingerprint: String,
    development_rows: u32,
    mode: String,
    baseline: Vec<String>,
    metric: String,
    direction: String,
    justification: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
struct Fold {
    id: Value,
    train_count: u32,
    validation_count: u32,
    boundary: Boundary,
    baseline_score: f64,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    baseline_stability: BTreeMap<String, Stability>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    target_profile: Option<TargetProfile>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    group_structure: BTreeMap<String, GroupStructure>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    variants: BTreeMap<String, VariantAblation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    weight_diagnostics: Option<WeightDiagnostics>,
    stability: BTreeMap<String, Stability>,
    unseen: BTreeMap<String, Unseen>,
    clusters: Clusters,
    ablation: BTreeMap<String, Ablation>,
}

#[derive(Debug, Deserialize, Serialize)]
struct TargetProfile {
    usable_count: u32,
    missing_share: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    max: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    median: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    iqr: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    skew: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    zero_share: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    outlier_share: Option<f64>,
    has_negative: bool,
    has_nonpositive: bool,
    positive_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    early_vs_late_median_shift: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    early_vs_late_iqr_ratio: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    val_vs_train_median_shift: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
struct GroupStructure {
    group_count: u32,
    min_group_size: u32,
    median_group_size: f64,
    small_groups: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    target_eta_squared: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    target_spread_ratio: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    feature_scale_ratio: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    within_group_corr_range: Option<f64>,
    unseen_groups: u32,
}

#[derive(Debug, Deserialize, Serialize)]
struct WeightDiagnostics {
    n: u32,
    nonfinite_count: u32,
    negative_count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    zero_share: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    max_to_median_ratio: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ess: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ess_share: Option<f64>,
    eval_weighted: bool,
}

#[derive(Debug, Deserialize, Serialize)]
struct VariantAblation {
    score: f64,
    reference_score: f64,
    improvement: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    category: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    weight_diagnostics: Option<WeightDiagnostics>,
}

#[derive(Debug, Deserialize, Serialize)]
struct Boundary {
    overlap: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    group_overlap: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    train_latest: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    validation_cutoff: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    train_label_latest: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
struct Stability {
    usable_count: u32,
    missing_share: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    levels: Option<u32>,
    median: Option<f64>,
    iqr: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    skew: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    zero_share: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    outlier_share: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pearson_r: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    spearman_rho: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    nonlinearity_gap: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
struct Unseen {
    numerator: u32,
    denominator: u32,
    missing: u32,
    rate: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
}

#[derive(Debug, Deserialize, Serialize)]
struct Clusters {
    edges: Vec<Edge>,
    components: Vec<Vec<String>>,
}

#[derive(Debug, Deserialize, Serialize)]
struct Edge {
    left: String,
    right: String,
    coefficient: f64,
    pairs: u32,
}

#[derive(Debug, Deserialize, Serialize)]
struct Ablation {
    score: f64,
    improvement: f64,
}

#[derive(Debug, Deserialize, Serialize)]
struct Facts {
    schema_version: u32,
    protocol: Protocol,
    folds: Vec<Fold>,
}

pub(super) fn measure(adapter: &str, root: &Path, manifest: &Manifest) -> Result<Value> {
    let python = root.join(adapter).is_file()
        && Path::new(adapter)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("py"));
    let payload = invoke_adapter(adapter, root, RUNNER)?;
    let facts: Facts = serde_json::from_value(payload).context("invalid feature adapter schema")?;
    let candidates = manifest
        .features
        .iter()
        .filter(|feature| feature.kind == FeatureKind::Feature)
        .map(|feature| feature.id.as_str())
        .collect::<BTreeSet<_>>();
    ensure!(
        facts.schema_version == 1,
        "unsupported feature adapter schema version"
    );
    facts.protocol.validate(&manifest.baseline)?;
    ensure!(
        facts.folds.len() >= 2,
        "adapter needs at least two distinct inner folds"
    );
    let expected_variants: BTreeSet<&str> =
        facts.folds[0].variants.keys().map(String::as_str).collect();
    let mut ids = BTreeSet::new();
    for fold in &facts.folds {
        ensure!(
            (nonblank(fold.id.as_str()) || fold.id.as_u64().is_some())
                && ids.insert(fold.id.to_string()),
            "fold IDs must be nonempty and distinct"
        );
        ensure!(
            fold.variants
                .keys()
                .map(String::as_str)
                .collect::<BTreeSet<_>>()
                == expected_variants,
            "fold {} does not cover the same pipeline variants as other folds",
            fold.id
        );
        fold.validate(&facts.protocol, &candidates)?;
    }
    let fold_count = f64::from(u32::try_from(facts.folds.len()).context("too many inner folds")?);
    let summary: BTreeMap<_, _> = candidates
        .into_iter()
        .map(|id| {
            let improvements = facts.folds.iter().map(|fold| fold.ablation[id].improvement);
            (id, summarize_improvements(improvements, fold_count, None))
        })
        .collect();
    let variant_summary: BTreeMap<_, _> = expected_variants
        .into_iter()
        .map(|id| {
            let improvements = facts.folds.iter().map(|fold| fold.variants[id].improvement);
            let category = facts.folds[0].variants[id].category.as_deref();
            (
                id,
                summarize_improvements(improvements, fold_count, category),
            )
        })
        .collect();
    let target_drift = summarize_target_drift(&facts.folds);
    let mut measured = serde_json::to_value(&facts)?;
    measured["adapter_mode"] = json!(if python { "python" } else { "command" });
    measured["ablation"] = json!(summary);
    if !variant_summary.is_empty() {
        measured["variants"] = json!(variant_summary);
    }
    if let Some(drift) = target_drift {
        measured["target_drift"] = drift;
    }
    Ok(measured)
}

fn summarize_improvements(
    improvements: impl Iterator<Item = f64> + Clone,
    count: f64,
    category: Option<&str>,
) -> Value {
    let mean = improvements.clone().map(|lift| lift / count).sum::<f64>();
    let minimum = improvements.clone().fold(f64::INFINITY, f64::min);
    let maximum = improvements.fold(f64::NEG_INFINITY, f64::max);
    let mut entry = json!({"mean": mean, "range": [minimum, maximum]});
    if let Some(category) = category {
        entry["category"] = json!(category);
    }
    entry
}

fn summarize_target_drift(folds: &[Fold]) -> Option<Value> {
    let profiles: Vec<&TargetProfile> = folds
        .iter()
        .filter_map(|fold| fold.target_profile.as_ref())
        .collect();
    if profiles.len() != folds.len() {
        return None;
    }
    let medians: Vec<f64> = profiles.iter().filter_map(|p| p.median).collect();
    let iqrs: Vec<f64> = profiles.iter().filter_map(|p| p.iqr).collect();
    if medians.len() != folds.len() || iqrs.len() != folds.len() {
        return None;
    }
    let median_min = medians.iter().copied().fold(f64::INFINITY, f64::min);
    let median_max = medians.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let iqr_min = iqrs.iter().copied().fold(f64::INFINITY, f64::min);
    let iqr_max = iqrs.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let iqr_ratio = (iqr_min > 0.0).then_some(iqr_max / iqr_min);
    let max_abs_intra_fold_shift = profiles
        .iter()
        .filter_map(|p| p.early_vs_late_median_shift.map(f64::abs))
        .reduce(f64::max);
    let max_intra_fold_iqr_ratio = profiles
        .iter()
        .filter_map(|p| p.early_vs_late_iqr_ratio)
        .reduce(f64::max);
    let max_abs_val_shift = profiles
        .iter()
        .filter_map(|p| p.val_vs_train_median_shift.map(f64::abs))
        .reduce(f64::max);
    Some(json!({
        "median_range": [median_min, median_max],
        "median_shift": median_max - median_min,
        "iqr_ratio": iqr_ratio,
        "max_abs_intra_fold_shift": max_abs_intra_fold_shift,
        "max_intra_fold_iqr_ratio": max_intra_fold_iqr_ratio,
        "max_abs_val_shift": max_abs_val_shift,
        "any_negative": profiles.iter().any(|p| p.has_negative),
        "any_nonpositive": profiles.iter().any(|p| p.has_nonpositive),
    }))
}

fn nonblank(value: Option<&str>) -> bool {
    value.is_some_and(|text| !text.trim().is_empty())
}

impl Protocol {
    fn validate(&self, baseline: &[String]) -> Result<()> {
        ensure!(
            !self.development_fingerprint.trim().is_empty()
                && !self.split_fingerprint.trim().is_empty()
                && !self.metric.trim().is_empty(),
            "feature adapter protocol needs fingerprints and a metric"
        );
        ensure!(
            self.baseline == baseline,
            "feature adapter baseline differs from the manifest"
        );
        ensure!(
            matches!(self.direction.as_str(), "loss" | "gain"),
            "metric direction must be loss or gain"
        );
        ensure!(
            matches!(self.mode.as_str(), "time" | "group" | "both" | "iid"),
            "unsupported inner split mode"
        );
        ensure!(
            self.mode != "iid" || nonblank(self.justification.as_deref()),
            "IID needs justification"
        );
        Ok(())
    }
}

fn utc_time(value: Option<&str>) -> Option<(&str, &str)> {
    let value = value?;
    let value = value
        .strip_suffix("+00:00")
        .or_else(|| value.strip_suffix('Z'))?;
    let (seconds, fraction) = value.split_once('.').unwrap_or((value, ""));
    let valid = seconds.len() == 19
        && seconds.bytes().enumerate().all(|(at, byte)| match at {
            4 | 7 => byte == b'-',
            10 => byte == b'T',
            13 | 16 => byte == b':',
            _ => byte.is_ascii_digit(),
        })
        && fraction.bytes().all(|byte| byte.is_ascii_digit());
    valid.then_some((seconds, fraction.trim_end_matches('0')))
}

impl Boundary {
    fn validate(&self, mode: &str) -> Result<()> {
        ensure!(
            self.overlap == 0,
            "inner fold train and validation rows overlap"
        );
        if matches!(mode, "time" | "both") {
            let latest = utc_time(self.train_latest.as_deref())
                .context("invalid training timestamp evidence")?;
            let cutoff = utc_time(self.validation_cutoff.as_deref())
                .context("invalid validation cutoff evidence")?;
            let label = utc_time(self.train_label_latest.as_deref())
                .context("invalid training label timestamp evidence")?;
            ensure!(
                latest < cutoff,
                "inner training prediction timestamps reach validation cutoff"
            );
            ensure!(
                label <= cutoff,
                "inner training label was unavailable at validation cutoff"
            );
        }
        if matches!(mode, "group" | "both") {
            ensure!(
                self.group_overlap == Some(0),
                "inner training and validation groups overlap or lack isolation evidence"
            );
        }
        Ok(())
    }
}

impl TargetProfile {
    fn validate(&self, train_count: u32) -> Result<()> {
        ensure!(
            self.usable_count <= train_count
                && close(
                    self.missing_share,
                    1.0 - ratio(self.usable_count, train_count)
                ),
            "invalid target profile counts or missing share"
        );
        if self.usable_count == 0 {
            ensure!(
                self.median.is_none()
                    && self.iqr.is_none()
                    && self.min.is_none()
                    && self.max.is_none()
                    && nonblank(self.reason.as_deref()),
                "undefined target profile needs a reason"
            );
            return Ok(());
        }
        let min = self.min.context("numeric target profile missing min")?;
        let max = self.max.context("numeric target profile missing max")?;
        let median = self
            .median
            .context("numeric target profile missing median")?;
        let iqr = self.iqr.context("numeric target profile missing iqr")?;
        let skew = self.skew.context("numeric target profile missing skew")?;
        let zero = self
            .zero_share
            .context("numeric target profile missing zero_share")?;
        let outlier = self
            .outlier_share
            .context("numeric target profile missing outlier_share")?;
        ensure!(
            min.is_finite()
                && max.is_finite()
                && min <= max
                && median.is_finite()
                && iqr.is_finite()
                && iqr >= 0.0
                && skew.is_finite()
                && (0.0..=1.0).contains(&zero)
                && (0.0..=1.0).contains(&outlier)
                && self.has_negative == (min < 0.0)
                && self.has_nonpositive == (min <= 0.0)
                && self.positive_only == (min > 0.0)
                && self.early_vs_late_median_shift.is_none_or(f64::is_finite)
                && self
                    .early_vs_late_iqr_ratio
                    .is_none_or(|ratio| ratio.is_finite() && ratio >= 0.0)
                && self.val_vs_train_median_shift.is_none_or(f64::is_finite),
            "invalid numeric target profile evidence"
        );
        Ok(())
    }
}

impl GroupStructure {
    fn validate(&self, train_count: u32, validation_count: u32) -> Result<()> {
        ensure!(
            self.group_count <= train_count
                && self.min_group_size <= train_count
                && self.small_groups <= self.group_count
                && self.median_group_size.is_finite()
                && self.median_group_size >= 0.0
                && self.unseen_groups <= validation_count
                && self
                    .target_eta_squared
                    .is_none_or(|eta| eta.is_finite() && (0.0..=1.0).contains(&eta))
                && self
                    .target_spread_ratio
                    .is_none_or(|ratio| ratio.is_finite() && ratio >= 1.0 - TOLERANCE)
                && self
                    .feature_scale_ratio
                    .is_none_or(|ratio| ratio.is_finite() && ratio >= 1.0 - TOLERANCE)
                && self.within_group_corr_range.is_none_or(
                    |range| range.is_finite() && (0.0..=2.0 + TOLERANCE).contains(&range)
                ),
            "invalid group structure evidence"
        );
        Ok(())
    }
}

impl WeightDiagnostics {
    fn validate(&self, train_count: u32) -> Result<()> {
        ensure!(
            self.n <= train_count
                && self.nonfinite_count <= self.n
                && self.negative_count <= self.n
                && self
                    .zero_share
                    .is_none_or(|share| share.is_finite() && (0.0..=1.0).contains(&share))
                && self
                    .max_to_median_ratio
                    .is_none_or(|ratio| ratio.is_finite() && ratio >= 1.0 - TOLERANCE)
                && self
                    .ess
                    .is_none_or(|ess| ess.is_finite()
                        && (0.0..=f64::from(self.n) + TOLERANCE).contains(&ess))
                && self.ess_share.is_none_or(
                    |share| share.is_finite() && (0.0..=1.0 + TOLERANCE).contains(&share)
                ),
            "invalid weight diagnostics evidence"
        );
        Ok(())
    }
}

impl Fold {
    fn validate_variants(&self, protocol: &Protocol) -> Result<()> {
        for (name, variant) in &self.variants {
            if let Some(weights) = &variant.weight_diagnostics {
                weights.validate(self.train_count)?;
            }
            let measured = if protocol.direction == "loss" {
                variant.reference_score - variant.score
            } else {
                variant.score - variant.reference_score
            };
            ensure!(
                variant.score.is_finite()
                    && variant.reference_score.is_finite()
                    && close(measured, variant.improvement)
                    && variant.category.as_deref().is_none_or(|cat| {
                        matches!(
                            cat,
                            "feature-transforms" | "target-transforms" | "grouping" | "weighting"
                        )
                    }),
                "invalid paired variant score or category for {name}"
            );
        }
        Ok(())
    }

    fn validate(&self, protocol: &Protocol, candidates: &BTreeSet<&str>) -> Result<()> {
        ensure!(
            self.train_count > 0
                && self.validation_count > 0
                && self.train_count.saturating_add(self.validation_count)
                    <= protocol.development_rows,
            "invalid inner fold row counts"
        );
        self.boundary.validate(&protocol.mode)?;
        ensure!(self.baseline_score.is_finite(), "nonfinite baseline score");
        for stats in self.baseline_stability.values() {
            stats.validate(self.train_count)?;
        }
        if let Some(target) = &self.target_profile {
            target.validate(self.train_count)?;
        }
        for group in self.group_structure.values() {
            group.validate(self.train_count, self.validation_count)?;
        }
        if let Some(weights) = &self.weight_diagnostics {
            weights.validate(self.train_count)?;
        }
        self.validate_variants(protocol)?;
        ensure!(
            self.stability
                .keys()
                .map(String::as_str)
                .collect::<BTreeSet<_>>()
                == *candidates
                && self
                    .ablation
                    .keys()
                    .map(String::as_str)
                    .collect::<BTreeSet<_>>()
                    == *candidates,
            "fold {} does not cover every implemented candidate with stability and ablation",
            self.id
        );
        let categories: BTreeSet<_> = self
            .stability
            .iter()
            .filter(|(_, row)| row.levels.is_some())
            .map(|(id, _)| id)
            .collect();
        ensure!(
            self.unseen.keys().collect::<BTreeSet<_>>() == categories,
            "categorical candidates need unseen-level evidence"
        );
        for (feature, stats) in &self.stability {
            stats.validate(self.train_count)?;
            let score = &self.ablation[feature];
            let measured = if protocol.direction == "loss" {
                self.baseline_score - score.score
            } else {
                score.score - self.baseline_score
            };
            ensure!(
                score.score.is_finite() && close(measured, score.improvement),
                "invalid paired ablation score for {feature}"
            );
        }
        for counts in self.unseen.values() {
            ensure!(
                counts.denominator.saturating_add(counts.missing) == self.validation_count
                    && counts.numerator <= counts.denominator,
                "invalid unseen-level counts"
            );
            if counts.denominator == 0 {
                ensure!(
                    counts.rate.is_none() && nonblank(counts.reason.as_deref()),
                    "unseen-level rate is undefined without observed levels"
                );
            } else {
                ensure!(
                    counts.rate.is_some_and(|rate| close(
                        rate,
                        ratio(counts.numerator, counts.denominator)
                    )),
                    "unseen-level rate does not match its counts"
                );
            }
        }
        self.clusters.validate(&self.stability)
    }
}

fn ratio(numerator: u32, denominator: u32) -> f64 {
    f64::from(numerator) / f64::from(denominator)
}

fn close(left: f64, right: f64) -> bool {
    (left - right).abs() <= TOLERANCE
}

impl Stability {
    fn validate(&self, train_count: u32) -> Result<()> {
        ensure!(
            self.usable_count <= train_count
                && close(
                    self.missing_share,
                    1.0 - ratio(self.usable_count, train_count)
                ),
            "invalid training stability counts or missing share"
        );
        if let Some(levels) = self.levels {
            ensure!(
                levels <= self.usable_count
                    && (levels > 0) == (self.usable_count > 0)
                    && self.median.is_none()
                    && self.iqr.is_none(),
                "invalid categorical stability evidence"
            );
        } else if self.usable_count == 0 {
            ensure!(
                self.median.is_none() && self.iqr.is_none() && nonblank(self.reason.as_deref()),
                "undefined numeric stability needs a reason"
            );
        } else {
            ensure!(
                self.median.is_some_and(f64::is_finite)
                    && self.iqr.is_some_and(|iqr| iqr.is_finite() && iqr >= 0.0)
                    && self.min.is_none_or(f64::is_finite)
                    && self.skew.is_none_or(f64::is_finite)
                    && self
                        .zero_share
                        .is_none_or(|share| (0.0..=1.0).contains(&share))
                    && self
                        .outlier_share
                        .is_none_or(|share| (0.0..=1.0).contains(&share))
                    && self.pearson_r.is_none_or(
                        |r| r.is_finite() && (-1.0 - TOLERANCE..=1.0 + TOLERANCE).contains(&r)
                    )
                    && self.spearman_rho.is_none_or(|rho| rho.is_finite()
                        && (-1.0 - TOLERANCE..=1.0 + TOLERANCE).contains(&rho))
                    && self.nonlinearity_gap.is_none_or(|gap| gap.is_finite()
                        && (-1.0 - TOLERANCE..=1.0 + TOLERANCE).contains(&gap)),
                "invalid numeric stability evidence"
            );
        }
        Ok(())
    }
}

impl Clusters {
    fn validate(&self, stability: &BTreeMap<String, Stability>) -> Result<()> {
        let mut seen = BTreeSet::new();
        let mut components: Vec<BTreeSet<&str>> = Vec::new();
        for edge in &self.edges {
            ensure!(
                edge.left < edge.right
                    && seen.insert((&edge.left, &edge.right))
                    && edge.pairs >= MINIMUM_CORRELATION_PAIRS
                    && edge.coefficient.abs() >= MINIMUM_CORRELATION
                    && edge.coefficient.abs() <= 1.0,
                "invalid collinearity edge"
            );
            for id in [&edge.left, &edge.right] {
                ensure!(
                    stability.get(id).is_some_and(
                        |stats| stats.levels.is_none() && edge.pairs <= stats.usable_count
                    ),
                    "invalid collinearity edge candidate or pair count"
                );
            }
            let mut joined = BTreeSet::from([edge.left.as_str(), edge.right.as_str()]);
            components.retain(|component| {
                let disjoint = component.is_disjoint(&joined);
                if !disjoint {
                    joined.extend(component);
                }
                disjoint
            });
            components.push(joined);
        }
        components.sort();
        ensure!(
            components
                == self
                    .components
                    .iter()
                    .map(|component| component.iter().map(String::as_str).collect())
                    .collect::<Vec<BTreeSet<_>>>()
                && self
                    .components
                    .iter()
                    .all(|component| component.windows(2).all(|pair| pair[0] < pair[1])),
            "collinearity components do not match their edges"
        );
        Ok(())
    }
}

pub(super) fn facts_text(facts: &Value) -> String {
    let Some(folds) = facts["folds"].as_array() else {
        return "Runtime evidence unavailable.\n".to_owned();
    };
    let protocol = &facts["protocol"];
    let mut text = format!(
        "Development folds ({}, {}, {}):\n",
        facts["adapter_mode"].as_str().unwrap_or_default(),
        protocol["mode"].as_str().unwrap_or_default(),
        protocol["metric"].as_str().unwrap_or_default(),
    );
    if !facts["target_drift"].is_null() {
        let _ = writeln!(text, "  Target drift: {}", facts["target_drift"]);
    }
    if let Some(variants) = facts["variants"].as_object() {
        for (name, summary) in variants {
            let _ = writeln!(text, "  Variant {name}: {summary}");
        }
    }
    for fold in folds {
        let _ = writeln!(
            text,
            "  Fold {}: {} train, {} validation, baseline {}",
            fold["id"], fold["train_count"], fold["validation_count"], fold["baseline_score"]
        );
        if let Some(target) = fold.get("target_profile") {
            let _ = writeln!(text, "    Target: {target}");
        }
        if let Some(weights) = fold.get("weight_diagnostics") {
            let _ = writeln!(text, "    Weights: {weights}");
        }
        if let Some(base) = fold.get("baseline_stability").and_then(Value::as_object) {
            for (column, stats) in base {
                let _ = writeln!(text, "    Baseline {column}: {stats}");
            }
        }
        if let Some(groups) = fold.get("group_structure").and_then(Value::as_object) {
            for (column, stats) in groups {
                let _ = writeln!(text, "    Group {column}: {stats}");
            }
        }
        if let Some(variants) = fold.get("variants").and_then(Value::as_object) {
            for (name, score) in variants {
                let _ = writeln!(
                    text,
                    "    Variant {name}: score {}, ref {}, lift {}",
                    score["score"], score["reference_score"], score["improvement"]
                );
            }
        }
        for (id, score) in fold["ablation"].as_object().into_iter().flatten() {
            let _ = writeln!(
                text,
                "    {id}: score {}, lift {}, stability {}",
                score["score"], score["improvement"], fold["stability"][id]
            );
            if let Some(unseen) = fold["unseen"].get(id) {
                let _ = writeln!(
                    text,
                    "      unseen {}/{} ({} missing)",
                    unseen["numerator"], unseen["denominator"], unseen["missing"]
                );
            }
        }
        let _ = writeln!(text, "    Collinearity: {}", fold["clusters"]);
    }
    text
}
