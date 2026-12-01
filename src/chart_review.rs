//! `xpd chart-review`: the Duroxide ledger of Edward Tufte's "The Visual Display of Quantitative
//! Information" across charts and presentation tables in Python (Plotly, `go.Table`, Dash AG Grid,
//! Matplotlib, Seaborn, pandas) and JavaScript and TypeScript (`react-plotly.js`, `plotly.js`,
//! `ag-grid-react`, `ag-grid-community`).
//!
//! Mechanical findings (static AST rules plus optional `--adapter` runtime figure measurements)
//! gate objectively on removal, while remaining per-figure judgment questions form a durable
//! checklist that must be fixed or answered with a reason before `finish`.

mod chart_python;
pub(crate) mod color;
mod inventory;
pub(crate) mod runtime;
mod tsx;

use crate::javascript::is_js_ts;
use crate::ledger::FindingPlace;

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::Result;
use ast_grep_language::SupportLang;
use clap::ValueEnum;
use rayon::prelude::*;
use serde::Serialize;
use serde_json::{Value, json};

use crate::ledger::gix_source::Listing;
use crate::ledger::{
    self, AdapterPolicy, ChecklistEntry, Ledger, Select, SurveyOutput, Tree, WorkflowId,
    WorkflowPackages,
};
use crate::output::Format;
use crate::syntax;
use crate::workspace::Workspace;

pub(crate) use inventory::{Inventory, Tier, catalog, load};

pub(crate) type Finding = ledger::LedgerFinding<Kind>;

/// The groups of `xpd charts` findings. Their headings and members are in `rules/xpd/charts.yml`.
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

/// Mechanical finding kinds of charts and presentation tables. Each kind's questions, tier, group,
/// citation and plotly rules are in the `findings` list of `rules/xpd/charts.yml`.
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
    LegendInsidePlot,
    MissingLabels,
}

impl ledger::LedgerKind for Kind {
    type Group = Group;

    const WORKFLOW: ledger::WorkflowId = ledger::WorkflowId::Charts;

    const GROUPS: &'static [Group] = &[
        Group::GraphicalIntegrity,
        Group::DistributionsAndUncertainty,
        Group::DataInkAndChartjunk,
        Group::EncodingAndForm,
        Group::WordsAndLayout,
        Group::TabularPresentation,
    ];

    fn tier(self) -> Option<&'static str> {
        Some(catalog().tier_of(self).as_str())
    }

    fn group(self) -> Group {
        catalog().group_of(self)
    }

    fn heading(group: Group) -> &'static str {
        catalog().heading_of(group)
    }
}

impl Kind {
    /// The finding kind that the plotly rule `rule` reports, from the `findings` catalog.
    pub(crate) fn of_plotly_rule(rule: &str) -> Option<Self> {
        catalog().kind_of_rule(rule)
    }
}

/// Tests whether Plotly legend paper coordinates overlap the interior of the plot rectangle.
pub(super) fn legend_inside_plot(
    (x, y): (f64, f64),
    (xanchor, yanchor): (Option<&str>, Option<&str>),
) -> bool {
    let resolved_x = match xanchor.unwrap_or("left") {
        "auto" if x <= 1.0 / 3.0 => "left",
        "auto" if x >= 2.0 / 3.0 => "right",
        "auto" => "center",
        other => other,
    };
    let resolved_y = match yanchor.unwrap_or("auto") {
        "auto" if y <= 1.0 / 3.0 => "bottom",
        "auto" if y >= 2.0 / 3.0 => "top",
        "auto" => "middle",
        other => other,
    };
    let x_inside = match resolved_x {
        "left" => (0.0..1.0).contains(&x),
        "right" => x > 0.0 && x <= 1.0,
        _ => (0.0..=1.0).contains(&x),
    };
    let y_inside = match resolved_y {
        "bottom" => (0.0..1.0).contains(&y),
        "top" => y > 0.0 && y <= 1.0,
        _ => (0.0..=1.0).contains(&y),
    };
    x_inside && y_inside
}

/// One detected chart or presentation table in a surveyed file.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct Figure {
    pub(crate) id: String,
    pub(crate) file: String,
    #[serde(skip)]
    pub(crate) tracked: String,
    pub(crate) line: usize,
    pub(crate) symbol: String,
    pub(crate) call: String,
    pub(crate) kind: &'static str,
    pub(crate) library: &'static str,
    pub(crate) route: &'static str,
}

/// What a `chart-review` survey read.
#[derive(Debug, Serialize)]
struct Read {
    files: usize,
    python: usize,
    typescript: usize,
    book: String,
    libraries: Vec<&'static str>,
    figures: Vec<Figure>,
    #[serde(skip_serializing_if = "Option::is_none")]
    facts: Option<Value>,
}

/// Review charts and presentation tables against ten visualization and presentation table books
/// (Tufte, Cleveland, Wilke, Knaflic, Few, Jenkinson, Munzner, Miller, and Aigner) as a Duroxide ledger.
///
/// Inspects Python (Plotly, `go.Table`, Dash AG Grid, Matplotlib, Seaborn, pandas) and
/// JavaScript and TypeScript (`react-plotly.js`, `plotly.js`, `ag-grid-react`, `ag-grid-community`).
/// Mechanical findings (static rules plus optional `--adapter` runtime measurements) carry
/// deterministic IDs and gate objectively on removal, while remaining per-figure judgment
/// questions form a checklist that must be fixed or answered with a reason before `finish`.
#[derive(Debug, clap::Args)]
#[command(after_long_help = "Examples:
  xpd charts src/
  xpd charts report.py --adapter figures.py --format json
  xpd charts start src/ --check \"pytest\" --adapter figures.py
  xpd charts --questions --format json")]
pub(crate) struct ChartReviewArgs {
    #[command(flatten)]
    select: Select<Kind>,
    /// A Python adapter file or shell command that emits rendered figure specs for runtime checks.
    #[arg(long, value_name = "ADAPTER")]
    adapter: Option<String>,
    /// Print the whole inventory of chart-review questions and runtime facts, with no file scan.
    #[arg(long)]
    questions: bool,
    /// Filter questions and checklist items to principles citing these books (comma-separated
    /// keys of `books` in rules/xpd/charts.yml, such as `tufte,wilke`).
    #[arg(long, value_delimiter = ',')]
    book: Vec<String>,
    /// Filter findings and checklist items to these Wilke severity tiers (comma-separated).
    #[arg(long, value_enum, value_delimiter = ',')]
    tier: Vec<Tier>,
}

impl ChartReviewArgs {
    pub(crate) fn run(self, default: Format) -> Result<ExitCode> {
        let books_filter = self.book;
        load()?.check_book_keys(&books_filter)?;
        let tiers_filter = self.tier;
        if self.questions {
            return print_questions(
                self.select.format_override().unwrap_or(default),
                &books_filter,
                &tiers_filter,
            );
        }

        let adapter = self.adapter;
        self.select.print_with_package_probe(
            default,
            adapter.as_deref(),
            |paths, files, top, commit, adapter, policy| {
                survey(
                    paths,
                    files,
                    &Listing::of(paths, files, top, commit)?,
                    adapter,
                    policy,
                    &books_filter,
                    &tiers_filter,
                )
            },
            format_charts_header,
            |read| read.python > 0 || read.typescript == 0,
        )
    }
}

fn format_charts_header(ledger: &Ledger<Kind, Read>) -> String {
    let Read {
        files,
        python,
        typescript,
        libraries,
        figures,
        facts,
        ..
    } = &ledger.read;
    let mut out = String::new();
    let file_word = if *files == 1 { "file" } else { "files" };
    let fig_word = if figures.len() == 1 {
        "figure"
    } else {
        "figures"
    };
    let item_word = if ledger.checklist.len() == 1 {
        "item"
    } else {
        "items"
    };
    let mut wrong_count = 0usize;
    let mut bad_count = 0usize;
    let mut ugly_count = 0usize;
    for (kind, count) in ledger.summary.kind_counts() {
        match catalog().tier_of(kind) {
            Tier::Wrong => wrong_count += count,
            Tier::Bad => bad_count += count,
            Tier::Ugly => ugly_count += count,
        }
    }
    let tier_note = if wrong_count + bad_count + ugly_count > 0 {
        format!(" ({wrong_count} wrong, {bad_count} bad, {ugly_count} ugly)")
    } else {
        String::new()
    };
    let _ = writeln!(
        out,
        "xpd charts: {}{tier_note} in {files} {file_word} ({python} Python, {typescript} JS/TS), {} {fig_word}, {} checklist {item_word}",
        ledger.count(),
        figures.len(),
        ledger.checklist.len(),
    );
    if facts.is_none() && !figures.is_empty() {
        let _ = writeln!(
            out,
            "Note: static-only scan; pass --adapter to run runtime checks (CVD color, banking, density, typography, and table formatting)."
        );
    }
    if !libraries.is_empty() {
        let _ = writeln!(out, "Libraries: {}", libraries.join(", "));
    }
    if !figures.is_empty() {
        out.push_str("Figures:\n");
        for fig in figures {
            let _ = writeln!(
                out,
                "  {}  {}:{}  {} ({} in {}, route: {})",
                fig.id, fig.file, fig.line, fig.call, fig.kind, fig.library, fig.route
            );
        }
    }
    if let Some(facts) = facts {
        if let Some(error) = facts.get("error").and_then(Value::as_str) {
            let _ = writeln!(out, "Adapter error: {error}");
        } else if let Some(measured) = facts.get("figures").and_then(Value::as_array) {
            let names: Vec<&str> = measured
                .iter()
                .filter_map(|f| f.get("name").and_then(Value::as_str))
                .collect();
            let measured_word = if names.len() == 1 {
                "figure"
            } else {
                "figures"
            };
            let _ = writeln!(
                out,
                "Adapter `{}` measured {} {measured_word}: {}",
                facts.get("adapter").and_then(Value::as_str).unwrap_or(""),
                names.len(),
                names.join(", ")
            );
        }
    }
    out
}

/// Runs a static chart-review survey without runtime adapters for `xpd audit`.
pub(crate) fn audit_survey(
    paths: &[PathBuf],
    files: Tree<'_>,
    top: Option<&Path>,
    commit: &str,
) -> Result<ledger::AuditSurvey> {
    let listing = Listing::of(paths, files, top, commit)?;
    Ok(ledger::AuditSurvey::from_output(survey(
        paths,
        files,
        &listing,
        None,
        AdapterPolicy::BestEffort,
        &[],
        &[],
    )?))
}

/// Prints `xpd chart-review --questions`, filtered by optional book and tier flags.
fn print_questions(
    format: Format,
    books_filter: &[String],
    tiers_filter: &[Tier],
) -> Result<ExitCode> {
    let inv = load()?;
    let filtered: Vec<&inventory::Question> = inv
        .questions
        .iter()
        .filter(|q| books_filter.is_empty() || books_filter.iter().any(|b| q.has_book(b)))
        .filter(|q| tiers_filter.is_empty() || tiers_filter.contains(&q.tier))
        .collect();
    let cwd = std::env::current_dir().unwrap_or_default();
    let packages = WorkflowPackages::probe(WorkflowId::Charts, &cwd);
    let catalog = json!({
        "book": inv.books_line(),
        "books": inv.books,
        "facts": inv.facts,
        "groups": inv.groups,
        "questions": filtered.iter().map(|q| q.to_catalog_json(inv)).collect::<Vec<_>>(),
        "findings": inv.findings.iter().map(|finding| finding_json(inv, finding)).collect::<Vec<_>>(),
        "conflicts": inv.conflicts,
        "packages": packages,
    });
    match format {
        Format::Json => println!("{catalog}"),
        Format::Text => {
            let mut text = catalog_text(inv, &filtered);
            if let Some(packages) = packages {
                packages.write_text(&mut text);
            }
            print!("{text}");
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// The JSON of one finding kind in `xpd charts --questions`, with the tier of its primary question.
fn finding_json(inv: &Inventory, finding: &inventory::FindingMeta) -> Value {
    let tier = inv
        .question(&finding.questions[0])
        .map(|question| question.tier);
    json!({
        "id": finding.id,
        "questions": finding.questions,
        "group": finding.group,
        "rules": finding.rules,
        "cite": finding.cite,
        "tier": tier,
    })
}

/// Formats `xpd charts --questions --format text`.
fn catalog_text(inv: &Inventory, questions: &[&inventory::Question]) -> String {
    let mut out = String::new();
    out.push_str("Facts that --adapter measures:\n");
    for fact in &inv.facts {
        let _ = writeln!(out, "  {}: {}", fact.id, fact.text);
    }
    let _ = writeln!(
        out,
        "\nQuestions from {}, {} total:",
        inv.books_line(),
        questions.len()
    );
    for q in questions {
        let cites: Vec<String> = q
            .sources
            .iter()
            .map(|src| format!("{} p. {}", inv.book_short(&src.book), src.page))
            .collect();
        let _ = writeln!(
            out,
            "\n{} [{}] ({}, {:?}): {}\n  {}\n  Look at: {}\n  In plotly/AG Grid: {}",
            q.id,
            q.tier.as_str(),
            cites.join("; "),
            q.mode,
            q.principle,
            q.text,
            q.look,
            q.plotly
        );
    }
    out
}

/// Per-file static extraction result collected across parallel workers.
struct FileResult {
    is_python: bool,
    is_js_ts: bool,
    libraries: Vec<&'static str>,
    figures: Vec<Figure>,
    findings: Vec<Finding>,
}

fn survey_one_file(
    path: &Path,
    language: SupportLang,
    tree: Tree<'_>,
    listing: &Listing,
    workspace: Option<&Workspace>,
) -> Option<FileResult> {
    let is_py = language == SupportLang::Python;
    let is_ts = is_js_ts(language);
    if !is_py && !is_ts {
        return None;
    }
    let text = listing.text(path)?;
    let absolute = listing.absolute(path)?;
    let shown = tree.shown(path);
    let tracked = tree.tracked(&absolute).unwrap_or_else(|| shown.clone());
    let root = syntax::parse_as(&text, language);
    if is_py {
        let surveyed = chart_python::survey_file(path, &shown, &tracked, &text, &root, workspace);
        Some(FileResult {
            is_python: true,
            is_js_ts: false,
            libraries: surveyed.libraries,
            figures: surveyed.figures,
            findings: surveyed.findings,
        })
    } else {
        let surveyed = tsx::survey_file(&shown, &tracked, &root);
        Some(FileResult {
            is_python: false,
            is_js_ts: true,
            libraries: surveyed.libraries,
            figures: surveyed.figures,
            findings: surveyed.findings,
        })
    }
}

/// Surveys `paths` for static figures, mechanical findings, optional runtime measurements, and
/// the per-figure chart-review checklist.
fn survey(
    paths: &[PathBuf],
    tree: Tree<'_>,
    listing: &Listing,
    adapter: Option<&str>,
    policy: AdapterPolicy,
    books_filter: &[String],
    tiers_filter: &[Tier],
) -> Result<SurveyOutput<Kind, Read>> {
    let inv = load()?;
    let files = &listing.files;
    let workspace = files
        .iter()
        .any(|(_, lang)| *lang == SupportLang::Python)
        .then(|| ledger::analysis_pack_workspace(paths, tree, "plotly"))
        .transpose()?;

    let per_file: Vec<FileResult> = (files.par_iter())
        .filter_map(|(path, language)| {
            survey_one_file(path, *language, tree, listing, workspace.as_ref())
        })
        .collect();

    let mut libraries: BTreeSet<&'static str> = BTreeSet::new();
    let mut figures = Vec::new();
    let mut findings = Vec::new();
    let mut python_count = 0usize;
    let mut ts_count = 0usize;

    for result in per_file {
        if result.is_python {
            python_count += 1;
        }
        if result.is_js_ts {
            ts_count += 1;
        }
        libraries.extend(result.libraries);
        figures.extend(result.figures);
        findings.extend(result.findings);
    }

    let runtime_result = match adapter {
        Some(spec) => {
            let work_dir = tree
                .top
                .filter(|_| tree.shown_from.is_some())
                .map(Path::to_path_buf)
                .or_else(|| std::env::current_dir().ok())
                .unwrap_or_else(|| PathBuf::from("."));
            Some(runtime::measure(spec, &work_dir, policy)?)
        }
        None => None,
    };

    let coverage = if runtime_result
        .as_ref()
        .is_some_and(|res| res.summary.get("error").is_none())
    {
        inventory::RuntimeCoverage::WithRuntime
    } else {
        inventory::RuntimeCoverage::StaticOnly
    };
    let facts = runtime_result.map(|res| {
        findings.extend(res.findings);
        res.summary
    });
    for finding in &mut findings {
        finding.evidence = inv.cited(finding.kind, &finding.evidence);
    }
    if !tiers_filter.is_empty() {
        findings.retain(|finding| tiers_filter.contains(&inv.tier_of(finding.kind)));
    }
    let checklist = build_checklist(inv, &figures, coverage, books_filter, tiers_filter);

    let read = Read {
        files: python_count + ts_count,
        python: python_count,
        typescript: ts_count,
        book: inv.books_line(),
        libraries: libraries.into_iter().collect(),
        figures,
        facts,
    };

    Ok(SurveyOutput {
        read,
        findings: ledger::named(findings),
        checklist,
    })
}

/// Builds the per-figure chart-review checklist from the multi-book inventory and detected figures.
fn build_checklist(
    inv: &Inventory,
    figures: &[Figure],
    coverage: inventory::RuntimeCoverage,
    books_filter: &[String],
    tiers_filter: &[Tier],
) -> Vec<ChecklistEntry> {
    let mut checklist = Vec::new();
    let mut page_questions_asked: BTreeSet<(&str, &str)> = BTreeSet::new();
    for fig in figures {
        let host = if Path::new(&fig.file)
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| matches!(ext, "js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx"))
        {
            inventory::FigureHost::JavaScript
        } else {
            inventory::FigureHost::Python
        };
        for q in &inv.questions {
            if !books_filter.is_empty() && !books_filter.iter().any(|book| q.has_book(book)) {
                continue;
            }
            if !tiers_filter.is_empty() && !tiers_filter.contains(&q.tier) {
                continue;
            }
            if !q.applies_to(fig.kind) || !q.needs_checklist(fig.library, host, coverage, inv) {
                continue;
            }
            if q.scope == inventory::Scope::Page
                && !page_questions_asked.insert((fig.file.as_str(), q.id.as_str()))
            {
                continue;
            }
            let primary = q.primary_source();
            let (owner, figure) = if q.scope == inventory::Scope::Page {
                (
                    ledger::finding_id("page", &fig.tracked, 1),
                    format!("{} (the page around its figures)", fig.file),
                )
            } else {
                (
                    fig.id.clone(),
                    format!(
                        "{}:{} ({} in {})",
                        fig.file, fig.line, fig.kind, fig.library
                    ),
                )
            };
            checklist.push(ChecklistEntry {
                requires_na: false,
                answer: None,
                id: format!("{owner}/{}", q.id),
                file: fig.tracked.clone(),
                figure,
                kind: fig.kind.to_owned(),
                question: q.id.clone(),
                book: Some(inv.book_short(&primary.book).to_owned()),
                tier: Some(q.tier.as_str().to_owned()),
                page: primary.page,
                principle: q.principle.clone(),
                text: q.text.clone(),
                look: q.look.clone(),
            });
        }
    }
    checklist
}

/// Recommended Plotly or AG Grid target call for a figure kind.
pub(crate) fn route_for(kind: &str) -> &'static str {
    match kind {
        "table" => "go.Table, or AG Grid (dash_ag_grid.AgGrid / AgGridReact)",
        "pie" => "go.Table, or px.bar sorted by value",
        "bar" => "px.bar",
        "histogram" => "px.histogram",
        "line" => "px.line",
        "area" => "px.area",
        "scatter" => "px.scatter",
        "box" => "px.box, or a quartile plot with go.Scatter",
        "heatmap" => "px.imshow",
        "map" => "px.choropleth",
        _ => "facet_col, or make_subplots",
    }
}

/// Whether `text` contains at least two multi-letter alphabetic words all written in uppercase.
pub(crate) fn is_all_caps(text: &str) -> bool {
    let words: Vec<&str> = text
        .split(|ch: char| !ch.is_alphabetic())
        .filter(|word| word.chars().count() > 1)
        .collect();
    words.len() >= 2
        && words
            .iter()
            .all(|word| word.chars().all(char::is_uppercase))
}

/// Whether `text` looks like a raw `snake_case` or `camelCase` code identifier rather than prose.
pub(crate) fn looks_like_identifier(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.contains(char::is_whitespace) {
        return false;
    }
    if trimmed.contains('_') && trimmed.chars().any(char::is_alphabetic) {
        return true;
    }
    if trimmed.len() >= 5 {
        let chars: Vec<char> = trimmed.chars().collect();
        let has_hump = chars
            .windows(2)
            .any(|pair| pair[0].is_ascii_lowercase() && pair[1].is_ascii_uppercase());
        if has_hump && chars.iter().all(char::is_ascii_alphanumeric) {
            return true;
        }
    }
    false
}

/// Whether a colorscale or colormap name is an unordered rainbow spectrum.
pub(crate) fn is_rainbow_scale(name: &str) -> bool {
    matches!(
        name.trim().to_ascii_lowercase().as_str(),
        "rainbow" | "jet" | "hsv" | "spectral" | "gist_rainbow" | "nipy_spectral" | "turbo"
    )
}

/// Sink for pushing line-anchored chart findings that share `shown` and `tracked` file paths.
pub(super) struct LineFindingSink<'a> {
    pub(super) shown: &'a str,
    pub(super) tracked: &'a str,
    pub(super) findings: &'a mut Vec<Finding>,
}

impl LineFindingSink<'_> {
    /// Appends one line-anchored finding with key `"{tracked}\n{key_tail}"`.
    pub(super) fn push(
        &mut self,
        kind: Kind,
        key_tail: &str,
        line: usize,
        evidence: impl Into<String>,
        weight: usize,
    ) {
        self.findings.push(Finding {
            kind,
            key: format!("{}\n{key_tail}", self.tracked),
            places: vec![FindingPlace::line(self.shown, line)],
            evidence: evidence.into(),
            weight,
        });
    }
}

/// Language-specific wording and key prefix for shared AG Grid column and theme checks.
pub(super) struct AgGridDialect {
    pub(super) key_prefix: &'static str,
    pub(super) true_token: &'static str,
    pub(super) header_evidence: fn(&str) -> String,
    pub(super) field_evidence: fn(&str) -> String,
    pub(super) align_hint: &'static str,
    pub(super) alpha_order_suffix: &'static str,
    pub(super) col_border_evidence: &'static str,
    pub(super) zebra_evidence: &'static str,
}

/// Extracted metadata for one literal AG Grid column definition entry.
pub(super) struct AgGridColumn {
    pub(super) line: usize,
    pub(super) field: Option<String>,
    pub(super) header: Option<String>,
    pub(super) col_type: Option<String>,
    pub(super) data_type: Option<String>,
    pub(super) has_formatter: bool,
    pub(super) has_right_cell_style: bool,
    pub(super) sort: Option<String>,
}

/// Checks extracted table header labels for raw code identifiers or all-caps strings.
pub(super) fn inspect_table_headers(
    headers: &[String],
    key_prefix: &str,
    evidence_for: impl Fn(&str) -> String,
    line: usize,
    sink: &mut LineFindingSink<'_>,
) {
    for raw in headers {
        if is_all_caps(raw) || looks_like_identifier(raw) {
            sink.push(
                Kind::TableRawHeader,
                &format!("{key_prefix}\n{raw}"),
                line,
                evidence_for(raw),
                2,
            );
        }
    }
}

/// Checks AG Grid options or theme text for vertical `columnBorder` rules and zebra striping.
pub(super) fn inspect_ag_grid_options_text(
    text: &str,
    dialect: &AgGridDialect,
    line: usize,
    sink: &mut LineFindingSink<'_>,
) {
    let prefix = dialect.key_prefix;
    if text.contains("columnBorder") && text.contains(dialect.true_token) {
        sink.push(
            Kind::TableVerticalRules,
            &format!("{prefix}-col-border"),
            line,
            dialect.col_border_evidence,
            2,
        );
    }
    if text.contains("oddRowBackgroundColor") {
        sink.push(
            Kind::TableZebraStriping,
            &format!("{prefix}-zebra"),
            line,
            dialect.zebra_evidence,
            2,
        );
    }
}

/// Checks extracted AG Grid column definitions for raw headers, formatting, alignment, and sort order.
pub(super) fn inspect_ag_grid_columns(
    columns: Vec<AgGridColumn>,
    dialect: &AgGridDialect,
    sink: &mut LineFindingSink<'_>,
) {
    let prefix = dialect.key_prefix;
    let mut text_sorted = Vec::new();
    let mut any_numeric_sorted = false;
    let mut has_numeric = false;

    for col in columns {
        if let Some(ref hdr) = col.header {
            if is_all_caps(hdr) || looks_like_identifier(hdr) {
                sink.push(
                    Kind::TableRawHeader,
                    &format!("{prefix}-header\n{hdr}"),
                    col.line,
                    (dialect.header_evidence)(hdr),
                    2,
                );
            }
        } else if let Some(ref fld) = col.field
            && looks_like_identifier(fld)
        {
            sink.push(
                Kind::TableRawHeader,
                &format!("{prefix}-field-no-header\n{fld}"),
                col.line,
                (dialect.field_evidence)(fld),
                2,
            );
        }

        let is_right_aligned = col
            .col_type
            .as_deref()
            .is_some_and(|t| t.contains("numericColumn") || t.contains("rightAligned"))
            || col.has_right_cell_style;
        let is_numeric = is_right_aligned || col.data_type.as_deref() == Some("number");

        if is_numeric {
            has_numeric = true;
            if col.sort.is_some() {
                any_numeric_sorted = true;
            }
            let label = col
                .header
                .as_deref()
                .or(col.field.as_deref())
                .unwrap_or("column");
            if !col.has_formatter {
                sink.push(
                    Kind::TableUnformattedNumbers,
                    &format!("{prefix}-unformatted\n{label}"),
                    col.line,
                    format!(
                        "AG Grid numeric column `{label}` has no `valueFormatter`. Format numbers to consistent decimal precision."
                    ),
                    2,
                );
            }
            if !is_right_aligned {
                sink.push(
                    Kind::TableNumberAlignment,
                    &format!("{prefix}-align\n{label}"),
                    col.line,
                    format!(
                        "AG Grid numeric column `{label}` is not right-aligned. {}",
                        dialect.align_hint
                    ),
                    2,
                );
            }
        } else if col.sort.as_deref() == Some("asc")
            && let Some(label) = col.header.or(col.field)
        {
            text_sorted.push((label, col.line));
        }
    }

    if has_numeric && !any_numeric_sorted {
        for (label, col_line) in text_sorted {
            sink.push(
                Kind::TableAlphabeticalOrder,
                &format!("{prefix}-alpha-sort\n{label}"),
                col_line,
                format!(
                    "AG Grid sorts text column `{label}` ascending while numeric columns are unsorted. {}",
                    dialect.alpha_order_suffix
                ),
                2,
            );
        }
    }
}
