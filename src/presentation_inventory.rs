//! The embedded presentation catalog (`rules/xpd/present.yml`) and workflow manifests
//! (`rules/xpd/charts.yml`, `rules/xpd/tables.yml`, `rules/xpd/views.yml`): books, groups,
//! questions, measured facts and finding kinds, shared by `xpd charts`, `xpd tables`, `xpd views`,
//! and `xpd rules --format json`.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::sync::LazyLock;

use anyhow::{Context as _, Result, anyhow, bail, ensure};
use clap::ValueEnum;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::workflow_id::WorkflowId;

/// The shared questions, books, findings, and runtime facts embedded in xpd.
const INVENTORY: &str = include_str!("../rules/xpd/present.yml");
/// Per-workflow manifests embedded in xpd.
const CHARTS_MANIFEST: &str = include_str!("../rules/xpd/charts.yml");
const TABLES_MANIFEST: &str = include_str!("../rules/xpd/tables.yml");
const VIEWS_MANIFEST: &str = include_str!("../rules/xpd/views.yml");

/// The kind tag of a question that applies to every non-table visual figure.
pub(crate) const ANY_CHART: &str = "any";

/// The kind tag of a presentation table figure.
pub(crate) const TABLE_KIND: &str = "table";

/// The kind tag of a synthesized file-level view/narrative composition entry.
pub(crate) const VIEW_KIND: &str = "view";

/// One of the three presentation ledger workflows backed by `rules/xpd/present.yml`.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Deserialize, Serialize, ValueEnum,
)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum PresentationWorkflow {
    Charts,
    Tables,
    Views,
}

impl PresentationWorkflow {
    /// Every presentation ledger workflow in display order.
    pub(crate) const ALL: &'static [Self] = &[Self::Charts, Self::Tables, Self::Views];

    /// Kebab-case workflow slug matching `WorkflowId::as_str`.
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Charts => "charts",
            Self::Tables => "tables",
            Self::Views => "views",
        }
    }

    /// Converts a registered workflow ID if it belongs to the presentation catalog.
    pub(crate) const fn from_workflow_id(id: WorkflowId) -> Option<Self> {
        match id {
            WorkflowId::Charts => Some(Self::Charts),
            WorkflowId::Tables => Some(Self::Tables),
            WorkflowId::Views => Some(Self::Views),
            _ => None,
        }
    }

    /// Gallery directory slug under `website/src/content/docs/guides/`.
    pub(crate) const fn gallery_slug(self) -> &'static str {
        match self {
            Self::Charts => "chart-examples",
            Self::Tables => "table-examples",
            Self::Views => "view-examples",
        }
    }
}

/// Declarative per-workflow manifest stored in `rules/xpd/{charts,tables,views}.yml`.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct WorkflowManifest {
    pub(crate) workflow: PresentationWorkflow,
    pub(crate) catalog: String,
    pub(crate) summary: String,
    pub(crate) figure_kinds: Vec<String>,
    pub(crate) groups: Vec<String>,
    pub(crate) core_questions: Vec<String>,
    pub(crate) create_forms: Vec<CreateForm>,
}

/// One figure form that `xpd {charts,tables,views} create` scaffolds from a declared spec.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct CreateForm {
    /// The figure kind the scaffold draws, one of the manifest's `figure_kinds`.
    pub(crate) form: String,
    pub(crate) summary: String,
    /// The reader tasks of `rules/xpd/present.yml` this form answers.
    pub(crate) tasks: Vec<String>,
    /// Column roles the spec must bind to exactly one column each.
    pub(crate) roles: Vec<String>,
    /// Column roles the spec must bind to a list of columns.
    #[serde(default)]
    pub(crate) list_roles: Vec<String>,
    /// Single-column roles the spec may leave out.
    #[serde(default)]
    pub(crate) optional_roles: Vec<String>,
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

/// One review question with multi-book citations, severity tier, workflow ownership, and task tag.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub(crate) struct Question {
    pub(crate) id: String,
    pub(crate) tier: Tier,
    pub(crate) task: String,
    pub(crate) primary_workflow: PresentationWorkflow,
    pub(crate) workflows: Vec<PresentationWorkflow>,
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

impl CreateForm {
    /// Every role of the form: required single-column roles, list roles, then optional roles.
    pub(crate) fn all_roles(&self) -> impl Iterator<Item = &str> {
        (self.roles.iter())
            .chain(&self.list_roles)
            .chain(&self.optional_roles)
            .map(String::as_str)
    }
}

impl Question {
    /// Primary book citation for compact CLI and gallery summaries.
    pub(crate) fn primary_source(&self) -> &SourceRef {
        self.sources
            .first()
            .expect("every presentation review question declares at least one source")
    }

    /// Page number of the primary source.
    pub(crate) fn page(&self) -> u32 {
        self.primary_source().page
    }

    /// Whether `book` is cited by any source on this principle.
    pub(crate) fn has_book(&self, book: &str) -> bool {
        self.sources.iter().any(|src| src.book == book)
    }

    /// Whether this question applies to `workflow`.
    pub(crate) fn in_workflow(&self, workflow: PresentationWorkflow) -> bool {
        self.workflows.contains(&workflow)
    }

    /// Whether this question applies to a figure of `figure_kind` inside `workflow`.
    pub(crate) fn applies_to(&self, workflow: PresentationWorkflow, figure_kind: &str) -> bool {
        if !self.in_workflow(workflow) {
            return false;
        }
        let is_table = figure_kind == TABLE_KIND;
        if figure_kind == VIEW_KIND {
            return self.scope == Scope::Page
                || (self.primary_workflow == PresentationWorkflow::Views
                    && self.kinds.iter().any(|kind| kind == ANY_CHART));
        }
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

    /// JSON representation for `xpd {charts,tables,views} --questions`.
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
            "primary_workflow": self.primary_workflow,
            "workflows": self.workflows,
            "gallery": self.primary_workflow.gallery_slug(),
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

/// Raw YAML payload of `rules/xpd/present.yml`.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawInventory {
    books: BTreeMap<String, BookMeta>,
    groups: Vec<GroupMeta>,
    facts: Vec<Fact>,
    questions: Vec<Question>,
    findings: Vec<FindingMeta>,
    #[serde(default)]
    conflicts: Vec<Conflict>,
}

/// Every book, group, question, runtime fact, finding kind, book conflict, and workflow manifest.
#[derive(Debug)]
pub(crate) struct Inventory {
    pub(crate) books: BTreeMap<String, BookMeta>,
    pub(crate) groups: Vec<GroupMeta>,
    pub(crate) facts: Vec<Fact>,
    pub(crate) questions: Vec<Question>,
    pub(crate) findings: Vec<FindingMeta>,
    pub(crate) conflicts: Vec<Conflict>,
    pub(crate) manifests: BTreeMap<PresentationWorkflow, WorkflowManifest>,
}

impl Inventory {
    /// Manifest for one presentation workflow.
    pub(crate) fn manifest(&self, workflow: PresentationWorkflow) -> &WorkflowManifest {
        self.manifests
            .get(&workflow)
            .expect("load checked that every presentation workflow has a manifest")
    }

    /// Whether `question_id` is a non-waivable core principle for `workflow`.
    pub(crate) fn is_core_question(
        &self,
        workflow: PresentationWorkflow,
        question_id: &str,
    ) -> bool {
        self.manifest(workflow)
            .core_questions
            .iter()
            .any(|id| id == question_id)
    }

    /// Questions belonging to `workflow`, in catalog order.
    pub(crate) fn questions_for(
        &self,
        workflow: PresentationWorkflow,
    ) -> impl Iterator<Item = &Question> {
        self.questions
            .iter()
            .filter(move |question| question.in_workflow(workflow))
    }

    /// Runtime facts that at least one question of `workflow` reads, in catalog order.
    pub(crate) fn facts_for(&self, workflow: PresentationWorkflow) -> Vec<&Fact> {
        let read: HashSet<&str> = self
            .questions_for(workflow)
            .flat_map(|question| question.facts.iter().map(String::as_str))
            .collect();
        self.facts
            .iter()
            .filter(|fact| read.contains(fact.id.as_str()))
            .collect()
    }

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

/// The kebab-case name of a finding kind, as written in `present.yml`.
pub(crate) fn kind_name(kind: Kind) -> String {
    kind.to_possible_value()
        .expect("no finding kind is skipped")
        .get_name()
        .to_owned()
}

/// The kebab-case id of a group, as written in `present.yml`.
fn group_name(group: Group) -> String {
    group
        .to_possible_value()
        .expect("no group is skipped")
        .get_name()
        .to_owned()
}

/// Checks that the catalog and workflow manifests are whole and consistent.
fn validate(inv: &Inventory) -> Result<()> {
    let question_ids: HashSet<&str> = inv.questions.iter().map(|q| q.id.as_str()).collect();
    if question_ids.len() != inv.questions.len() {
        bail!("present.yml declares a question id twice");
    }
    let group_ids: HashSet<&str> = inv.groups.iter().map(|g| g.id.as_str()).collect();
    for kind in Kind::value_variants() {
        let name = kind_name(*kind);
        let count = inv
            .findings
            .iter()
            .filter(|finding| finding.id == name)
            .count();
        if count != 1 {
            bail!(
                "present.yml findings must declare finding kind `{name}` exactly once, found {count}"
            );
        }
    }
    for group in Group::value_variants() {
        let id = group_name(*group);
        let count = inv.groups.iter().filter(|meta| meta.id == id).count();
        if count != 1 {
            bail!("present.yml groups must declare group `{id}` exactly once, found {count}");
        }
    }
    validate_findings(inv, &question_ids)?;
    for question in &inv.questions {
        if question.sources.is_empty() {
            bail!("present.yml question `{}` cites no source", question.id);
        }
        if !question.workflows.contains(&question.primary_workflow) {
            bail!(
                "present.yml question `{}` primary_workflow `{}` is not listed in workflows",
                question.id,
                question.primary_workflow.as_str()
            );
        }
        for source in &question.sources {
            if !inv.books.contains_key(&source.book) {
                bail!(
                    "present.yml question `{}` cites unknown book `{}`",
                    question.id,
                    source.book
                );
            }
        }
    }
    for conflict in &inv.conflicts {
        if !question_ids.contains(conflict.question.as_str()) {
            bail!(
                "present.yml conflict names unknown question `{}`",
                conflict.question
            );
        }
        for book in conflict.positions.keys() {
            if !inv.books.contains_key(book) {
                bail!(
                    "present.yml conflict on `{}` quotes unknown book `{book}`",
                    conflict.question
                );
            }
        }
    }
    validate_manifests(inv, &group_ids)?;
    Ok(())
}

fn validate_findings(inv: &Inventory, question_ids: &HashSet<&str>) -> Result<()> {
    let mut rules_seen: HashSet<&str> = HashSet::new();
    for finding in &inv.findings {
        if Kind::from_str(&finding.id, false).is_err() {
            bail!(
                "present.yml findings names `{}`, which is not a finding kind of xpd",
                finding.id
            );
        }
        if finding.questions.is_empty() {
            bail!("present.yml finding `{}` names no question", finding.id);
        }
        for question in &finding.questions {
            if !question_ids.contains(question.as_str()) {
                bail!(
                    "present.yml finding `{}` names unknown question `{question}`",
                    finding.id
                );
            }
        }
        if Group::from_str(&finding.group, false).is_err() {
            bail!(
                "present.yml finding `{}` names unknown group `{}`",
                finding.id,
                finding.group
            );
        }
        for rule in &finding.rules {
            if !rules_seen.insert(rule) {
                bail!("present.yml maps plotly rule `{rule}` to more than one finding kind");
            }
        }
        if let Some(cite) = &finding.cite
            && !inv.books.contains_key(&cite.book)
        {
            bail!(
                "present.yml finding `{}` cites unknown book `{}`",
                finding.id,
                cite.book
            );
        }
    }
    Ok(())
}

fn validate_manifests(inv: &Inventory, group_ids: &HashSet<&str>) -> Result<()> {
    for &wf in PresentationWorkflow::ALL {
        let manifest = inv
            .manifests
            .get(&wf)
            .with_context(|| format!("missing manifest for `{}`", wf.as_str()))?;
        if manifest.workflow != wf {
            bail!(
                "rules/xpd/{}.yml declares workflow `{}` instead of `{}`",
                wf.as_str(),
                manifest.workflow.as_str(),
                wf.as_str()
            );
        }
        if manifest.catalog != "present.yml" {
            bail!(
                "rules/xpd/{}.yml must reference catalog `present.yml`, found `{}`",
                wf.as_str(),
                manifest.catalog
            );
        }
        for group in &manifest.groups {
            if !group_ids.contains(group.as_str()) {
                bail!(
                    "rules/xpd/{}.yml references unknown group `{group}`",
                    wf.as_str()
                );
            }
        }
        for core_id in &manifest.core_questions {
            let Some(q) = inv.question(core_id) else {
                bail!(
                    "rules/xpd/{}.yml core_questions names unknown question `{core_id}`",
                    wf.as_str()
                );
            };
            if !q.in_workflow(wf) {
                bail!(
                    "rules/xpd/{}.yml core_questions names `{core_id}`, which does not belong to `{}`",
                    wf.as_str(),
                    wf.as_str()
                );
            }
        }
        validate_create_forms(inv, wf, manifest)?;
    }
    Ok(())
}

/// Checks that every create form of `manifest` names a known figure kind, known reader tasks,
/// distinct roles, and a scaffold template that binds exactly those roles.
fn validate_create_forms(
    inv: &Inventory,
    wf: PresentationWorkflow,
    manifest: &WorkflowManifest,
) -> Result<()> {
    let tasks: HashSet<&str> = (inv.questions.iter().map(|q| q.task.as_str())).collect();
    let kinds: HashSet<&str> = manifest.figure_kinds.iter().map(String::as_str).collect();
    let mut seen = HashSet::new();
    for entry in &manifest.create_forms {
        let form = entry.form.as_str();
        let at = format!("rules/xpd/{}.yml create_forms `{form}`", wf.as_str());
        let fail = |reason: &str| anyhow!("create form in {at} {reason}");
        if !seen.insert(form) {
            return Err(fail("is listed twice"));
        }
        if !kinds.contains(form) {
            return Err(fail("is no figure kind of the workflow"));
        }
        if entry.tasks.is_empty() {
            return Err(fail("names no reader task"));
        }
        for task in &entry.tasks {
            if !tasks.contains(task.as_str()) {
                return Err(fail(&format!("names unknown reader task `{task}`")));
            }
        }
        let mut roles = HashSet::new();
        for role in entry.all_roles() {
            if !roles.insert(role) {
                return Err(fail(&format!("names the role `{role}` twice")));
            }
        }
        check_scaffold_template(entry).with_context(|| format!("create form in {at}"))?;
    }
    Ok(())
}

/// Parses and checks the embedded catalog and per-workflow manifests.
fn parse() -> Result<Inventory> {
    let raw: RawInventory =
        serde_saphyr::from_str(INVENTORY).context("rules/xpd/present.yml does not parse")?;
    let mut manifests = BTreeMap::new();
    for (wf, name, source) in [
        (
            PresentationWorkflow::Charts,
            "rules/xpd/charts.yml",
            CHARTS_MANIFEST,
        ),
        (
            PresentationWorkflow::Tables,
            "rules/xpd/tables.yml",
            TABLES_MANIFEST,
        ),
        (
            PresentationWorkflow::Views,
            "rules/xpd/views.yml",
            VIEWS_MANIFEST,
        ),
    ] {
        let parsed: WorkflowManifest =
            serde_saphyr::from_str(source).with_context(|| format!("{name} does not parse"))?;
        manifests.insert(wf, parsed);
    }
    let inv = Inventory {
        books: raw.books,
        groups: raw.groups,
        facts: raw.facts,
        questions: raw.questions,
        findings: raw.findings,
        conflicts: raw.conflicts,
        manifests,
    };
    validate(&inv).context("presentation catalog is not consistent")?;
    Ok(inv)
}

/// The embedded catalog, parsed and checked once per process.
static CATALOG: LazyLock<Result<Inventory, String>> =
    LazyLock::new(|| parse().map_err(|error| format!("{error:#}")));

/// The catalog that ships with xpd, or the reason it is not consistent.
pub(crate) fn load() -> Result<&'static Inventory> {
    CATALOG
        .as_ref()
        .map_err(|error| anyhow!("presentation inventory failed to load: {error}"))
}

/// The catalog, for callers that run after `load` succeeded in the same command.
pub(crate) fn catalog() -> &'static Inventory {
    CATALOG
        .as_ref()
        .expect("presentation workflows call load before reading finding kinds")
}

/// The groups of presentation findings. Their headings and members are in `rules/xpd/present.yml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Group {
    GraphicalIntegrity,
    DistributionsAndUncertainty,
    DataInkAndChartjunk,
    EncodingAndForm,
    WordsAndLayout,
    TabularPresentation,
}

/// All mechanical finding kinds across charts, presentation tables, and views. Each kind's
/// questions, tier, group, citation, and plotly rules are in `rules/xpd/present.yml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Kind {
    NonZeroBaseline,
    DualAxis,
    ExtraDimensions,
    DistortedSize,
    UndeflatedMoney,
    MissingContext,
    LogScaleBars,
    NonEqualAreaChoropleth,
    UnlabeledErrorBars,
    DynamitePlot,
    StackedOrOverlappingHistogram,
    KdeBoundaryLeak,
    SparseViolin,
    OverplottedScatter,
    DefaultTemplate,
    BoxedFrame,
    HeavyGrid,
    RedundantColor,
    PatternFill,
    DecorativeGauge,
    HeavyBoxPlot,
    ThickLine,
    PieChart,
    SmallDataChart,
    AnimationInsteadOfMultiples,
    FreeFacetScales,
    RainbowColorscale,
    CvdCollision,
    TooManyColors,
    OversaturatedFill,
    SmoothedData,
    ExcessTicks,
    AlphabeticalOrder,
    ZeroMissingAmbiguity,
    LegendInsteadOfLabels,
    LegendOrderMismatch,
    LabelCollision,
    DataOnAxisLine,
    ColumnNameLabel,
    RotatedTicks,
    AllCapsText,
    TinyAxisLabels,
    InconsistentCompoundColors,
    VerticalAspectRatio,
    PoorBanking,
    TableVerticalRules,
    TableZebraStriping,
    TableAlphabeticalOrder,
    TableUngroupedRows,
    TableUnformattedNumbers,
    TableNumberAlignment,
    TableRawHeader,
    TableMissingZeroAmbiguity,
    TableMissingTitle,
    TableMissingSource,
    TableFlattenedHeadingHierarchy,
    TableTotalNotSetApart,
    TableCrampedCells,
    LegendInsidePlot,
    MissingLabels,
    MissingTitle,
    MissingSource,
}

impl Kind {
    /// The finding kind that the plotly rule `rule` reports, from the `findings` catalog.
    pub(crate) fn of_plotly_rule(rule: &str) -> Option<Self> {
        catalog().kind_of_rule(rule)
    }

    /// Whether this finding kind is strictly a tabular-presentation rule.
    pub(crate) const fn is_table_specific(self) -> bool {
        matches!(
            self,
            Self::TableVerticalRules
                | Self::TableZebraStriping
                | Self::TableAlphabeticalOrder
                | Self::TableUngroupedRows
                | Self::TableUnformattedNumbers
                | Self::TableNumberAlignment
                | Self::TableRawHeader
                | Self::TableMissingZeroAmbiguity
                | Self::TableMissingTitle
                | Self::TableMissingSource
                | Self::TableFlattenedHeadingHierarchy
                | Self::TableTotalNotSetApart
                | Self::TableCrampedCells
        )
    }
}

static ROLE_TOKEN_RE: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(r"__(COLS|COL|LABEL)_([A-Z]+)__").expect("valid scaffold role token regex")
});

/// The scaffold template of `form`, embedded from `rules/xpd/create/`.
pub(crate) fn scaffold_template(form: &str) -> Option<&'static str> {
    Some(match form {
        "area" => include_str!("../rules/xpd/create/area.py.tmpl"),
        "bar" => include_str!("../rules/xpd/create/bar.py.tmpl"),
        "box" => include_str!("../rules/xpd/create/box.py.tmpl"),
        "flow" => include_str!("../rules/xpd/create/flow.py.tmpl"),
        "heatmap" => include_str!("../rules/xpd/create/heatmap.py.tmpl"),
        "hierarchy" => include_str!("../rules/xpd/create/hierarchy.py.tmpl"),
        "histogram" => include_str!("../rules/xpd/create/histogram.py.tmpl"),
        "line" => include_str!("../rules/xpd/create/line.py.tmpl"),
        "map" => include_str!("../rules/xpd/create/map.py.tmpl"),
        "network" => include_str!("../rules/xpd/create/network.py.tmpl"),
        "panels" => include_str!("../rules/xpd/create/panels.py.tmpl"),
        "pie" => include_str!("../rules/xpd/create/pie.py.tmpl"),
        "scatter" => include_str!("../rules/xpd/create/scatter.py.tmpl"),
        "table" => include_str!("../rules/xpd/create/table.py.tmpl"),
        "view" => include_str!("../rules/xpd/create/view.py.tmpl"),
        _ => return None,
    })
}

/// The role tokens of a template: `(prefix, role)` pairs such as `("COL", "value")`.
pub(crate) fn template_role_tokens(template: &str) -> BTreeSet<(String, String)> {
    (ROLE_TOKEN_RE.captures_iter(template))
        .map(|found| (found[1].to_owned(), found[2].to_lowercase()))
        .collect()
}

/// Checks that `form` has a template whose column tokens bind exactly the roles of the form.
fn check_scaffold_template(form: &CreateForm) -> Result<()> {
    let template = scaffold_template(&form.form)
        .with_context(|| format!("has no template rules/xpd/create/{}.py.tmpl", form.form))?;
    let tokens = template_role_tokens(template);
    let bound = |prefix: &str| -> BTreeSet<String> {
        (tokens.iter())
            .filter(|(found, _)| found == prefix)
            .map(|(_, role)| role.clone())
            .collect()
    };
    let singles: BTreeSet<String> = (form.roles.iter())
        .chain(&form.optional_roles)
        .cloned()
        .collect();
    let lists: BTreeSet<String> = form.list_roles.iter().cloned().collect();
    ensure!(
        bound("COL") == singles,
        "its template binds the single-column roles {:?}, and the manifest lists {singles:?}",
        bound("COL")
    );
    ensure!(
        bound("COLS") == lists,
        "its template binds the list roles {:?}, and the manifest lists {lists:?}",
        bound("COLS")
    );
    Ok(())
}
