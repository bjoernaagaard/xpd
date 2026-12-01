//! The embedded chart catalog (`rules/xpd/charts.yml`): books, groups, questions, measured facts
//! and finding kinds, shared by `xpd charts` and `xpd rules --format json`. It is the only place a
//! tier, group, heading, citation or plotly rule mapping of a finding kind is written.

use std::collections::{BTreeMap, HashSet};
use std::sync::LazyLock;

use anyhow::{Context as _, Result, anyhow, bail};
use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{Group, Kind};

/// The questions, books, and runtime facts embedded in xpd.
const INVENTORY: &str = include_str!("../../rules/xpd/charts.yml");

/// The kind tag of a question that applies to every chart.
pub(crate) const ANY_CHART: &str = "any";

/// The kind tag of a presentation table figure.
pub(crate) const TABLE_KIND: &str = "table";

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

/// One reference book: its short and full name, and the text file its quotes are checked
/// against on the owner's machine (by `research/charts-unify/check_unified.py`, not by xpd).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct BookMeta {
    pub(crate) short: String,
    pub(crate) title: String,
    pub(crate) path: String,
    pub(crate) sha256: String,
}

/// One book citation: the book key, the printed page and chapter, and a short verbatim quote.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct SourceRef {
    pub(crate) book: String,
    pub(crate) page: u32,
    pub(crate) chapter: String,
    pub(crate) quote: String,
}

/// Where a question applies: to each figure, or once to the report or page around the figures.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Scope {
    #[default]
    Figure,
    Page,
}

/// One group of finding kinds, with the line the ledger prints above its kinds.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct GroupMeta {
    pub(crate) id: String,
    pub(crate) heading: String,
}

/// One mechanical finding kind: the questions it answers (the first is primary and gives the
/// tier and citation), its group, the plotly rules that report it, and an optional own citation.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct FindingMeta {
    pub(crate) id: String,
    pub(crate) questions: Vec<String>,
    pub(crate) group: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) rules: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) cite: Option<SourceRef>,
}

/// Where the books disagree, what each says, and the default xpd takes.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Conflict {
    pub(crate) question: String,
    pub(crate) positions: BTreeMap<String, String>,
    pub(crate) chosen: String,
}

/// Source language family of a surveyed figure, used to determine which static checks ran.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FigureHost {
    Python,
    JavaScript,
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
    #[serde(default)]
    pub(crate) mode: CheckMode,
    #[serde(default)]
    pub(crate) scope: Scope,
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
    pub(crate) fn has_book(&self, book: &str) -> bool {
        self.sources.iter().any(|src| src.book == book)
    }

    /// Whether this question applies to a figure of `figure_kind`.
    pub(crate) fn applies_to(&self, figure_kind: &str) -> bool {
        let is_table = figure_kind == TABLE_KIND;
        self.kinds
            .iter()
            .any(|kind| kind == figure_kind || (!is_table && kind == ANY_CHART))
    }

    /// Whether this question enters the manual per-figure checklist for a figure of `library`
    /// and `host` under `coverage`.
    pub(crate) fn needs_checklist(
        &self,
        library: &str,
        host: FigureHost,
        coverage: RuntimeCoverage,
        inv: &Inventory,
    ) -> bool {
        match self.mode {
            CheckMode::Judgment | CheckMode::Hybrid => true,
            CheckMode::Mechanical => {
                if self.has_static_detector(library, host, inv) {
                    return false;
                }
                if coverage == RuntimeCoverage::WithRuntime && !self.facts.is_empty() {
                    return false;
                }
                true
            }
        }
    }

    fn has_static_detector(&self, library: &str, host: FigureHost, inv: &Inventory) -> bool {
        match (library, host) {
            ("plotly", FigureHost::Python) => {
                !inv.rules_of_question(&self.id).is_empty()
                    || matches!(
                        self.id.as_str(),
                        "dynamite-plot"
                            | "stacked-or-overlapping-histogram"
                            | "log-scale-bars"
                            | "equal-area-choropleth"
                    )
            }
            ("plotly", FigureHost::JavaScript) => matches!(
                self.id.as_str(),
                "zero-baseline"
                    | "dimensions"
                    | "vibration"
                    | "duck"
                    | "color-use"
                    | "pie"
                    | "words-spelled-out"
                    | "horizontal-type"
                    | "type-case"
                    | "dynamite-plot"
                    | "stacked-or-overlapping-histogram"
                    | "log-scale-bars"
                    | "equal-area-choropleth"
                    | "tiny-axis-labels"
            ),
            ("matplotlib" | "seaborn" | "pandas", FigureHost::Python) => matches!(
                self.id.as_str(),
                "zero-baseline"
                    | "dimensions"
                    | "vibration"
                    | "duck"
                    | "color-use"
                    | "pie"
                    | "words-spelled-out"
                    | "horizontal-type"
                    | "type-case"
                    | "dynamite-plot"
                    | "stacked-or-overlapping-histogram"
                    | "log-scale-bars"
                    | "tiny-axis-labels"
            ),
            ("ag-grid", _) => matches!(
                self.id.as_str(),
                "table-alignment-and-precision"
                    | "table-rules-and-borders"
                    | "table-header-clarity"
            ),
            _ => false,
        }
    }

    /// JSON representation for `xpd charts --questions`.
    pub(crate) fn to_catalog_json(&self, inv: &Inventory) -> Value {
        let primary = self.primary_source();
        let rules: Vec<String> = inv
            .rules_of_question(&self.id)
            .iter()
            .map(|rule| format!("plotly/{rule}"))
            .collect();
        let finding_kinds: Vec<&str> = inv
            .findings_of_question(&self.id)
            .map(|finding| finding.id.as_str())
            .collect();
        json!({
            "id": self.id,
            "tier": self.tier,
            "task": self.task,
            "book": primary.book,
            "page": primary.page,
            "chapter": primary.chapter,
            "sources": self.sources,
            "principle": self.principle,
            "text": self.text,
            "look": self.look,
            "kinds": self.kinds,
            "plotly": self.plotly,
            "rules": rules,
            "finding_kinds": finding_kinds,
            "facts": self.facts,
            "mode": self.mode,
            "scope": self.scope,
        })
    }
}

/// Every book, group, question, runtime fact, finding kind and book conflict of the chart review.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Inventory {
    pub(crate) books: BTreeMap<String, BookMeta>,
    pub(crate) groups: Vec<GroupMeta>,
    pub(crate) facts: Vec<Fact>,
    pub(crate) questions: Vec<Question>,
    pub(crate) findings: Vec<FindingMeta>,
    #[serde(default)]
    pub(crate) conflicts: Vec<Conflict>,
}

impl Inventory {
    /// The question with `id`.
    pub(crate) fn question(&self, id: &str) -> Option<&Question> {
        self.questions.iter().find(|question| question.id == id)
    }

    /// The catalog entry of a finding kind. `load` checked that every kind has one.
    pub(crate) fn finding(&self, kind: Kind) -> &FindingMeta {
        let name = kind_name(kind);
        self.findings
            .iter()
            .find(|finding| finding.id == name)
            .expect("load checked that every finding kind has a catalog entry")
    }

    /// The question a finding kind answers first, which gives its tier and citation.
    pub(crate) fn primary_question(&self, kind: Kind) -> &Question {
        self.question(&self.finding(kind).questions[0])
            .expect("load checked that every finding names existing questions")
    }

    /// The tier of a finding kind, which is the tier of its primary question.
    pub(crate) fn tier_of(&self, kind: Kind) -> Tier {
        self.primary_question(kind).tier
    }

    /// The group of a finding kind.
    pub(crate) fn group_of(&self, kind: Kind) -> Group {
        Group::from_str(&self.finding(kind).group, false)
            .expect("load checked that every finding names an existing group")
    }

    /// The heading the ledger prints above the kinds of `group`.
    pub(crate) fn heading_of(&self, group: Group) -> &str {
        let id = group_name(group);
        self.groups
            .iter()
            .find(|meta| meta.id == id)
            .map_or("", |meta| meta.heading.as_str())
    }

    /// Fails when `keys` names a book the catalog does not have.
    pub(crate) fn check_book_keys(&self, keys: &[String]) -> Result<()> {
        if let Some(unknown) = keys.iter().find(|key| !self.books.contains_key(*key)) {
            let known: Vec<&str> = self.books.keys().map(String::as_str).collect();
            bail!(
                "--book names unknown book `{unknown}`; the books are {}",
                known.join(", ")
            );
        }
        Ok(())
    }

    /// The short name of book `key`, such as `Tufte 2001`.
    pub(crate) fn book_short<'a>(&'a self, key: &'a str) -> &'a str {
        self.books.get(key).map_or(key, |book| book.short.as_str())
    }

    /// The full names of every book, for the `book` field of the survey output.
    pub(crate) fn books_line(&self) -> String {
        let titles: Vec<&str> = self
            .books
            .values()
            .map(|book| book.title.as_str())
            .collect();
        titles.join("; ")
    }

    /// The citation a finding of `kind` prints: its own `cite`, else the first source of its
    /// primary question, as `Tufte 2001 p. 178`.
    pub(crate) fn citation_of(&self, kind: Kind) -> String {
        let source = self
            .finding(kind)
            .cite
            .as_ref()
            .unwrap_or_else(|| self.primary_question(kind).primary_source());
        format!("{} p. {}", self.book_short(&source.book), source.page)
    }

    /// `evidence` with the citation of `kind` placed before its closing period.
    pub(crate) fn cited(&self, kind: Kind, evidence: &str) -> String {
        let citation = self.citation_of(kind);
        match evidence.strip_suffix('.') {
            Some(sentence) => format!("{sentence} ({citation})."),
            None => format!("{evidence} ({citation})"),
        }
    }

    /// The finding kind a plotly rule reports, if any.
    pub(crate) fn kind_of_rule(&self, rule: &str) -> Option<Kind> {
        let finding = self
            .findings
            .iter()
            .find(|finding| finding.rules.iter().any(|name| name == rule))?;
        Kind::from_str(&finding.id, false).ok()
    }

    /// The finding kinds that answer question `id`.
    pub(crate) fn findings_of_question<'a>(
        &'a self,
        id: &'a str,
    ) -> impl Iterator<Item = &'a FindingMeta> + 'a {
        self.findings
            .iter()
            .filter(move |finding| finding.questions.iter().any(|question| question == id))
    }

    /// The plotly rules that report a finding answering question `id`, in catalog order.
    pub(crate) fn rules_of_question<'a>(&'a self, id: &'a str) -> Vec<&'a str> {
        let mut rules: Vec<&str> = Vec::new();
        for finding in self.findings_of_question(id) {
            for rule in &finding.rules {
                if !rules.contains(&rule.as_str()) {
                    rules.push(rule);
                }
            }
        }
        rules
    }
}

/// The kebab-case name of a finding kind, as written in `charts.yml`.
pub(crate) fn kind_name(kind: Kind) -> String {
    kind.to_possible_value()
        .expect("no finding kind is skipped")
        .get_name()
        .to_owned()
}

/// The kebab-case id of a group, as written in `charts.yml`.
fn group_name(group: Group) -> String {
    group
        .to_possible_value()
        .expect("no group is skipped")
        .get_name()
        .to_owned()
}

/// Checks that the catalog is whole: every finding kind and group is declared once, and every
/// reference to a question, group or book resolves.
fn validate(inv: &Inventory) -> Result<()> {
    let question_ids: HashSet<&str> = inv.questions.iter().map(|q| q.id.as_str()).collect();
    if question_ids.len() != inv.questions.len() {
        bail!("charts.yml declares a question id twice");
    }
    for kind in Kind::value_variants() {
        let name = kind_name(*kind);
        let count = inv
            .findings
            .iter()
            .filter(|finding| finding.id == name)
            .count();
        if count != 1 {
            bail!(
                "charts.yml findings must declare finding kind `{name}` exactly once, found {count}"
            );
        }
    }
    for group in Group::value_variants() {
        let id = group_name(*group);
        let count = inv.groups.iter().filter(|meta| meta.id == id).count();
        if count != 1 {
            bail!("charts.yml groups must declare group `{id}` exactly once, found {count}");
        }
    }
    let mut rules_seen: HashSet<&str> = HashSet::new();
    for finding in &inv.findings {
        if Kind::from_str(&finding.id, false).is_err() {
            bail!(
                "charts.yml findings names `{}`, which is not a finding kind of xpd",
                finding.id
            );
        }
        if finding.questions.is_empty() {
            bail!("charts.yml finding `{}` names no question", finding.id);
        }
        for question in &finding.questions {
            if !question_ids.contains(question.as_str()) {
                bail!(
                    "charts.yml finding `{}` names unknown question `{question}`",
                    finding.id
                );
            }
        }
        if Group::from_str(&finding.group, false).is_err() {
            bail!(
                "charts.yml finding `{}` names unknown group `{}`",
                finding.id,
                finding.group
            );
        }
        for rule in &finding.rules {
            if !rules_seen.insert(rule) {
                bail!("charts.yml maps plotly rule `{rule}` to more than one finding kind");
            }
        }
    }
    for question in &inv.questions {
        if question.sources.is_empty() {
            bail!("charts.yml question `{}` cites no source", question.id);
        }
        for source in &question.sources {
            if !inv.books.contains_key(&source.book) {
                bail!(
                    "charts.yml question `{}` cites unknown book `{}`",
                    question.id,
                    source.book
                );
            }
        }
    }
    for finding in &inv.findings {
        if let Some(cite) = &finding.cite
            && !inv.books.contains_key(&cite.book)
        {
            bail!(
                "charts.yml finding `{}` cites unknown book `{}`",
                finding.id,
                cite.book
            );
        }
    }
    for conflict in &inv.conflicts {
        if !question_ids.contains(conflict.question.as_str()) {
            bail!(
                "charts.yml conflict names unknown question `{}`",
                conflict.question
            );
        }
        for book in conflict.positions.keys() {
            if !inv.books.contains_key(book) {
                bail!(
                    "charts.yml conflict on `{}` quotes unknown book `{book}`",
                    conflict.question
                );
            }
        }
    }
    Ok(())
}

/// Parses and checks the embedded catalog.
fn parse() -> Result<Inventory> {
    let inv: Inventory =
        serde_saphyr::from_str(INVENTORY).context("rules/xpd/charts.yml does not parse")?;
    validate(&inv).context("rules/xpd/charts.yml is not consistent")?;
    Ok(inv)
}

/// The embedded catalog, parsed and checked once per process.
static CATALOG: LazyLock<Result<Inventory, String>> =
    LazyLock::new(|| parse().map_err(|error| format!("{error:#}")));

/// The catalog that ships with xpd, or the reason it is not consistent.
pub(crate) fn load() -> Result<&'static Inventory> {
    CATALOG
        .as_ref()
        .map_err(|error| anyhow!("chart inventory failed to load: {error}"))
}

/// The catalog, for callers that run after `load` succeeded in the same command.
pub(crate) fn catalog() -> &'static Inventory {
    CATALOG
        .as_ref()
        .expect("xpd charts calls load before it reads finding kinds")
}
