//! The embedded multi-book visualization inventory (`rules/xpd/chart-review.yml`) covering
//! Edward Tufte (2001), William S. Cleveland (1994), and Claus O. Wilke (2019), shared by
//! `xpd chart-review` and `xpd rules --format json`.

use std::collections::BTreeMap;
use std::fmt;

use anyhow::{Context as _, Result};
use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::Kind;

/// The questions, books, and runtime facts embedded in xpd.
const INVENTORY: &str = include_str!("../../rules/xpd/chart-review.yml");

/// Summary citation string covering all three foundational chart-review books.
pub(crate) const BOOK: &str = "Edward Tufte (VDQI, 2nd ed.), William S. Cleveland (The Elements of Graphing Data, rev. ed.), and Claus O. Wilke (Fundamentals of Data Visualization)";

/// The kind tag of a question that applies to every chart.
pub(crate) const ANY_CHART: &str = "any";

/// The kind tag of a presentation table figure.
pub(crate) const TABLE_KIND: &str = "table";

/// One of the three reference books backing `xpd chart-review`.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize, Serialize, ValueEnum,
)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum BookId {
    Tufte,
    Cleveland,
    Wilke,
}

impl BookId {
    /// Short display label used in checklist lines and CLI output.
    pub(crate) const fn short(self) -> &'static str {
        match self {
            Self::Tufte => "Tufte 2001",
            Self::Cleveland => "Cleveland 1994",
            Self::Wilke => "Wilke 2019",
        }
    }
}

impl fmt::Display for BookId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.short())
    }
}

/// Wilke's three-tier figure defect classification (Fundamentals of Data Visualization, Ch. 1).
#[derive(
    Debug,
    Clone,
    Copy,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Deserialize,
    Serialize,
    ValueEnum,
)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Tier {
    /// Mathematical or scale distortion that misstates the data.
    Wrong,
    /// Perceptual or clarity failure that impedes accurate decoding.
    #[default]
    Bad,
    /// Aesthetic or chrome flaw that leaves the data readable.
    Ugly,
}

impl Tier {
    /// Kebab-case wire string emitted in JSON and text output.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Wrong => "wrong",
            Self::Bad => "bad",
            Self::Ugly => "ugly",
        }
    }
}

/// Bibliographic metadata for one reference book.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub(crate) struct BookMeta {
    pub(crate) short: String,
    pub(crate) title: String,
}

/// One book citation for a chart-review principle.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub(crate) struct SourceRef {
    pub(crate) book: BookId,
    pub(crate) page: u32,
    pub(crate) chapter: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) line: Option<u32>,
}

/// Whether runtime measurements ran alongside static checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RuntimeCoverage {
    StaticOnly,
    WithRuntime,
}

/// Whether a principle is checked mechanically, partly mechanically, or purely by judgment.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum CheckMode {
    Mechanical,
    Hybrid,
    #[default]
    Judgment,
}

/// One measured fact of a rendered figure or table.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub(crate) struct Fact {
    pub(crate) id: String,
    pub(crate) text: String,
}

/// One review question with multi-book citations, severity tier, and Wilke task tag.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub(crate) struct Question {
    pub(crate) id: String,
    pub(crate) tier: Tier,
    pub(crate) task: String,
    pub(crate) sources: Vec<SourceRef>,
    pub(crate) principle: String,
    pub(crate) text: String,
    pub(crate) look: String,
    pub(crate) kinds: Vec<String>,
    pub(crate) facts: Vec<String>,
    pub(crate) plotly: String,
    pub(crate) rules: Vec<String>,
    #[serde(default)]
    pub(crate) covers: Vec<u32>,
    #[serde(default)]
    pub(crate) mode: CheckMode,
}

impl Question {
    /// Primary book citation for compact CLI and gallery summaries.
    pub(crate) fn primary_source(&self) -> &SourceRef {
        self.sources
            .first()
            .expect("every chart-review question declares at least one source")
    }

    /// Page number of the primary source.
    pub(crate) fn page(&self) -> u32 {
        self.primary_source().page
    }

    /// Whether `book` is cited by any source on this principle.
    pub(crate) fn has_book(&self, book: BookId) -> bool {
        self.sources.iter().any(|src| src.book == book)
    }

    /// Whether this question applies to a figure of `figure_kind`.
    pub(crate) fn applies_to(&self, figure_kind: &str) -> bool {
        let is_table = figure_kind == TABLE_KIND;
        self.kinds
            .iter()
            .any(|kind| kind == figure_kind || (!is_table && kind == ANY_CHART))
    }

    /// Whether this question enters the manual per-figure checklist when mechanical detectors ran.
    pub(crate) fn needs_checklist(&self, coverage: RuntimeCoverage) -> bool {
        match self.mode {
            CheckMode::Judgment | CheckMode::Hybrid => true,
            CheckMode::Mechanical => {
                coverage == RuntimeCoverage::StaticOnly
                    && self.rules.is_empty()
                    && !self.facts.is_empty()
            }
        }
    }

    /// JSON representation for `xpd chart-review --questions`.
    pub(crate) fn to_catalog_json(&self) -> Value {
        let primary = self.primary_source();
        let rules: Vec<String> = self
            .rules
            .iter()
            .map(|rule| format!("plotly/{rule}"))
            .collect();
        json!({
            "id": self.id,
            "tier": self.tier,
            "task": self.task,
            "book": primary.book,
            "page": primary.page,
            "line": primary.line.unwrap_or(0),
            "chapter": primary.chapter,
            "sources": self.sources,
            "principle": self.principle,
            "text": self.text,
            "look": self.look,
            "kinds": self.kinds,
            "plotly": self.plotly,
            "rules": rules,
            "rule_finding_kinds": self.rules.iter().filter_map(|rule| Kind::of_plotly_rule(rule)).collect::<Vec<_>>(),
            "facts": self.facts,
            "covers": self.covers,
            "mode": self.mode,
        })
    }
}

/// Every book, question, and runtime fact of the chart review.
#[derive(Debug, Deserialize)]
pub(crate) struct Inventory {
    pub(crate) books: BTreeMap<BookId, BookMeta>,
    pub(crate) facts: Vec<Fact>,
    pub(crate) questions: Vec<Question>,
}

/// The inventory that ships with xpd.
pub(crate) fn load() -> Result<Inventory> {
    serde_saphyr::from_str(INVENTORY).context("rules/xpd/chart-review.yml does not parse")
}
