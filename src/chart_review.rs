//! `xpd chart-review`: the Duroxide ledger of Edward Tufte's "The Visual Display of Quantitative
//! Information" across charts and presentation tables in Python (Plotly, `go.Table`, Dash AG Grid,
//! Matplotlib, Seaborn, pandas) and React/TypeScript (`react-plotly.js`, `plotly.js`,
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

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::Result;
use ast_grep_language::SupportLang;
use clap::ValueEnum;
use rayon::prelude::*;
use serde::Serialize;
use serde_json::{Value, json};

use crate::catalog::Filters;
use crate::ledger::gix_source::Listing;
use crate::ledger::{
    self, AdapterPolicy, ChecklistEntry, Ledger, Select, SurveyOutput, Tree, WorkflowId,
    WorkflowPackages,
};
use crate::output::Format;
use crate::style::Style;
use crate::syntax;
use crate::workspace::Workspace;

pub(crate) use inventory::{BOOK, BookId, Inventory, Tier, load as inventory};

pub(crate) type Finding = ledger::LedgerFinding<Kind>;

/// The six analytical pillars that group `xpd chart-review` findings across Tufte, Cleveland,
/// and Wilke.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Group {
    GraphicalIntegrity,
    DistributionsAndUncertainty,
    DataInkAndChartjunk,
    EncodingAndForm,
    WordsAndLayout,
    TabularPresentation,
}

/// Mechanical Tufte finding kinds across charts and presentation tables.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Kind {
    /// Bar or area baseline starts above zero (VDQI p. 54).
    NonZeroBaseline,
    /// Two different value scales share one chart panel (VDQI p. 61).
    DualAxis,
    /// Chart depicts more varying dimensions than the data have (VDQI p. 71).
    ExtraDimensions,
    /// Mark area or radius distorts the underlying numerical ratio (VDQI p. 57).
    DistortedSize,
    /// Money shown over time without stating nominal, real, or constant units (VDQI p. 68).
    UndeflatedMoney,
    /// Two isolated points shown without surrounding trend or baseline context (VDQI p. 74).
    MissingContext,
    /// Bar chart plotted on a logarithmic value axis distorts proportional bar lengths (Wilke Ch. 17 pp. 212 to 214, Cleveland Ch. 3.1).
    LogScaleBars,
    /// Choropleth map uses a non-equal-area projection such as Mercator or Equirectangular (Wilke Ch. 15 p. 164).
    NonEqualAreaChoropleth,
    /// Error bars omit whether they show SD, SE, confidence, or credible intervals (Wilke Ch. 16 p. 188, Cleveland Ch. 3.14).
    UnlabeledErrorBars,
    /// Bar chart with error bars hides distribution skew and outliers (Cleveland Fig. 3.75, Wilke Fig. 16-10).
    DynamitePlot,
    /// Stacked or overlapping histograms obscure baselines and blend colors (Wilke Ch. 7 pp. 64 to 66).
    StackedOrOverlappingHistogram,
    /// Kernel density estimate extends into impossible values such as negative ages (Wilke Ch. 7 p. 63).
    KdeBoundaryLeak,
    /// Smooth violin plot summarizes too few observations where raw jittered dots belong (Wilke Ch. 9 p. 84).
    SparseViolin,
    /// Dense or duplicated scatter plot uses opaque markers without transparency, jitter, or 2D binning (Wilke Ch. 18 pp. 219 to 225, Cleveland Ch. 3.5).
    OverplottedScatter,
    /// Default chart theme keeps heavy background tint and software chrome (VDQI p. 96).
    DefaultTemplate,
    /// Full box frame or mirrored spines enclose the plotting field without carrying data (VDQI p. 96).
    BoxedFrame,
    /// Explicit or dark grid competes with the data marks (VDQI p. 112).
    HeavyGrid,
    /// Color repeats a variable already encoded by position (VDQI p. 100).
    RedundantColor,
    /// Hatching or pattern fills produce moire vibration (VDQI p. 108).
    PatternFill,
    /// Decorative gauge or duck replaces plain quantitative marks (VDQI p. 116).
    DecorativeGauge,
    /// Standard box plot adds excess frame ink where a quartile plot fits (VDQI p. 124).
    HeavyBoxPlot,
    /// Heavy line strokes overwhelm the data (VDQI p. 185).
    ThickLine,
    /// Pie, donut, or sunburst forces angle comparison instead of a common scale (VDQI p. 178).
    PieChart,
    /// Twenty or fewer values drawn as a chart where a table or sentence works better (VDQI p. 33).
    SmallDataChart,
    /// Animation hides comparison across frames where small multiples belong (VDQI p. 170).
    AnimationInsteadOfMultiples,
    /// Facet panels use independent scales that break visual comparison (VDQI p. 170).
    FreeFacetScales,
    /// Unordered or nonmonotonic colormap distorts quantitative order (VDQI p. 154, Wilke Ch. 19).
    RainbowColorscale,
    /// Series colors collapse under deuteranomaly, protanomaly, or tritanomaly without secondary cues (VDQI p. 183, Wilke Ch. 19).
    CvdCollision,
    /// More than 8 distinct discrete categorical colors overload visual lookup (Wilke Ch. 19 p. 234).
    TooManyColors,
    /// Large filled bars or areas use overly saturated neon hues (Wilke Ch. 19 p. 236).
    OversaturatedFill,
    /// Spline or heatmap smoothing invents values not in the data (VDQI p. 13).
    SmoothedData,
    /// More axis ticks are drawn than data points (VDQI p. 120).
    ExcessTicks,
    /// Categories are ordered alphabetically while values are unsorted (VDQI p. 178).
    AlphabeticalOrder,
    /// Exact zeros and missing values are mixed without visual distinction (VDQI p. 145).
    ZeroMissingAmbiguity,
    /// Legend forces eye travel where direct series labels belong (VDQI p. 183).
    LegendInsteadOfLabels,
    /// Legend entries disagree with the top-to-bottom visual order of curves (Wilke Ch. 20 p. 248).
    LegendOrderMismatch,
    /// Direct label or annotation sits on an axis edge without range padding or collides with another label (VDQI p. 183).
    LabelCollision,
    /// Scatter data points sit directly on an explicit axis frame edge with zero inset padding (Cleveland Ch. 2.2 p. 32).
    DataOnAxisLine,
    /// Axis or series label shows a raw column name instead of spelled-out words (VDQI p. 183).
    ColumnNameLabel,
    /// Tick labels are rotated instead of running left to right (VDQI p. 183).
    RotatedTicks,
    /// Titles or labels are set in all capitals (VDQI p. 183).
    AllCapsText,
    /// Explicit axis tick or title font size is too small to survive scaling down (Wilke Ch. 24 pp. 291 to 295, Cleveland Ch. 2.2 p. 53).
    TinyAxisLabels,
    /// Multi-panel compound figure assigns conflicting colors to the same named series across panels (Wilke Ch. 21 p. 262).
    InconsistentCompoundColors,
    /// Single-panel chart is taller than wide (VDQI p. 186).
    VerticalAspectRatio,
    /// Line slope banking sits far from 45 degrees (VDQI p. 188).
    PoorBanking,
    /// Table draws vertical gridlines or heavy cell cages (VDQI p. 179).
    TableVerticalRules,
    /// Table uses alternating zebra row fills instead of subtle horizontal dividers (VDQI p. 179).
    TableZebraStriping,
    /// Table rows are ordered alphabetically while numeric columns are unsorted (VDQI p. 178).
    TableAlphabeticalOrder,
    /// Dense table exceeds 12 flat rows with no topical grouping (VDQI p. 179).
    TableUngroupedRows,
    /// Numeric table column renders raw or inconsistently rounded floats (VDQI p. 178).
    TableUnformattedNumbers,
    /// Numeric table column is not right-aligned (VDQI p. 178).
    TableNumberAlignment,
    /// Table header displays a raw field identifier or all-caps text (VDQI p. 183).
    TableRawHeader,
    /// Table numeric column mixes exact zeros and missing values without distinct formatting (VDQI p. 145).
    TableMissingZeroAmbiguity,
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
        Some(self.wilke_tier().as_str())
    }

    fn group(self) -> Group {
        match self {
            Self::NonZeroBaseline
            | Self::DualAxis
            | Self::ExtraDimensions
            | Self::DistortedSize
            | Self::UndeflatedMoney
            | Self::MissingContext
            | Self::LogScaleBars
            | Self::NonEqualAreaChoropleth => Group::GraphicalIntegrity,
            Self::UnlabeledErrorBars
            | Self::DynamitePlot
            | Self::StackedOrOverlappingHistogram
            | Self::KdeBoundaryLeak
            | Self::SparseViolin
            | Self::OverplottedScatter => Group::DistributionsAndUncertainty,
            Self::DefaultTemplate
            | Self::BoxedFrame
            | Self::HeavyGrid
            | Self::RedundantColor
            | Self::PatternFill
            | Self::DecorativeGauge
            | Self::HeavyBoxPlot
            | Self::ThickLine
            | Self::OversaturatedFill => Group::DataInkAndChartjunk,
            Self::PieChart
            | Self::SmallDataChart
            | Self::AnimationInsteadOfMultiples
            | Self::FreeFacetScales
            | Self::RainbowColorscale
            | Self::CvdCollision
            | Self::TooManyColors
            | Self::SmoothedData
            | Self::ExcessTicks
            | Self::AlphabeticalOrder
            | Self::ZeroMissingAmbiguity => Group::EncodingAndForm,
            Self::LegendInsteadOfLabels
            | Self::LegendOrderMismatch
            | Self::LabelCollision
            | Self::DataOnAxisLine
            | Self::ColumnNameLabel
            | Self::RotatedTicks
            | Self::AllCapsText
            | Self::TinyAxisLabels
            | Self::InconsistentCompoundColors
            | Self::VerticalAspectRatio
            | Self::PoorBanking => Group::WordsAndLayout,
            Self::TableVerticalRules
            | Self::TableZebraStriping
            | Self::TableAlphabeticalOrder
            | Self::TableUngroupedRows
            | Self::TableUnformattedNumbers
            | Self::TableNumberAlignment
            | Self::TableRawHeader
            | Self::TableMissingZeroAmbiguity => Group::TabularPresentation,
        }
    }

    fn heading(group: Group) -> &'static str {
        match group {
            Group::GraphicalIntegrity => {
                "Graphical integrity: distortions of scale, baseline, dimensions, money, or context (Tufte Ch. 2-3, Wilke Ch. 17)"
            }
            Group::DistributionsAndUncertainty => {
                "Distributions and uncertainty: variation, error bars, density bounds, and overplotting (Cleveland Ch. 3, Wilke Ch. 7-9, 16, 18)"
            }
            Group::DataInkAndChartjunk => {
                "Data-ink and chartjunk: non-data frames, grids, patterns, and software chrome (Tufte Ch. 4-6, Wilke Ch. 23, 25)"
            }
            Group::EncodingAndForm => {
                "Encoding and form: weak chart types, unordered palettes, smoothing, and ordering (Tufte Ch. 1, 7-8, Cleveland Ch. 4, Wilke Ch. 4, 10, 19)"
            }
            Group::WordsAndLayout => {
                "Words and layout: legends, labels, typography, aspect ratio, and slope banking (Tufte Ch. 1, 7, 9, Cleveland Ch. 2, Wilke Ch. 20-24)"
            }
            Group::TabularPresentation => {
                "Tabular presentation: borders, striping, alignment, formatting, grouping, and headers (Tufte pp. 33, 178-183, Wilke Ch. 22)"
            }
        }
    }
}

impl Kind {
    /// Wilke Ch. 1 severity tier (`wrong`, `bad`, or `ugly`) for a mechanical finding kind.
    pub(crate) const fn wilke_tier(self) -> Tier {
        match self {
            Self::NonZeroBaseline
            | Self::DualAxis
            | Self::ExtraDimensions
            | Self::DistortedSize
            | Self::UndeflatedMoney
            | Self::MissingContext
            | Self::LogScaleBars
            | Self::NonEqualAreaChoropleth
            | Self::FreeFacetScales
            | Self::KdeBoundaryLeak
            | Self::ZeroMissingAmbiguity
            | Self::TableMissingZeroAmbiguity => Tier::Wrong,
            Self::PieChart
            | Self::AnimationInsteadOfMultiples
            | Self::RainbowColorscale
            | Self::CvdCollision
            | Self::TooManyColors
            | Self::SmoothedData
            | Self::UnlabeledErrorBars
            | Self::DynamitePlot
            | Self::StackedOrOverlappingHistogram
            | Self::SparseViolin
            | Self::OverplottedScatter
            | Self::AlphabeticalOrder
            | Self::LegendInsteadOfLabels
            | Self::LegendOrderMismatch
            | Self::LabelCollision
            | Self::DataOnAxisLine
            | Self::TinyAxisLabels
            | Self::InconsistentCompoundColors
            | Self::PoorBanking
            | Self::TableAlphabeticalOrder
            | Self::TableUnformattedNumbers
            | Self::TableNumberAlignment => Tier::Bad,
            Self::DefaultTemplate
            | Self::BoxedFrame
            | Self::HeavyGrid
            | Self::RedundantColor
            | Self::PatternFill
            | Self::DecorativeGauge
            | Self::HeavyBoxPlot
            | Self::ThickLine
            | Self::OversaturatedFill
            | Self::SmallDataChart
            | Self::ExcessTicks
            | Self::ColumnNameLabel
            | Self::RotatedTicks
            | Self::AllCapsText
            | Self::VerticalAspectRatio
            | Self::TableVerticalRules
            | Self::TableZebraStriping
            | Self::TableUngroupedRows
            | Self::TableRawHeader => Tier::Ugly,
        }
    }

    /// Maps each rule in `rules/plotly/*.yml` onto its corresponding ledger finding kind.
    pub(crate) fn of_plotly_rule(rule: &str) -> Option<Self> {
        Some(match rule {
            "bar-axis-without-zero" | "area-axis-without-zero" => Self::NonZeroBaseline,
            "dual-y-axis" => Self::DualAxis,
            "three-d-for-two-d" => Self::ExtraDimensions,
            "marker-size-diameter" | "polar-bar-area" => Self::DistortedSize,
            "default-template" => Self::DefaultTemplate,
            "boxed-axis-frame" => Self::BoxedFrame,
            "explicit-grid" => Self::HeavyGrid,
            "redundant-color" => Self::RedundantColor,
            "pattern-fill" => Self::PatternFill,
            "gauge-indicator" => Self::DecorativeGauge,
            "box-plot-ink" => Self::HeavyBoxPlot,
            "pie-chart" | "sunburst-as-pie" => Self::PieChart,
            "table-for-small-data" => Self::SmallDataChart,
            "animation-frame" => Self::AnimationInsteadOfMultiples,
            "free-facet-scales" => Self::FreeFacetScales,
            "rainbow-colorscale" => Self::RainbowColorscale,
            "spline-line" | "heatmap-smoothing" => Self::SmoothedData,
            "legend-instead-of-labels" => Self::LegendInsteadOfLabels,
            "axis-title-column-name" => Self::ColumnNameLabel,
            "rotated-tick-labels" => Self::RotatedTicks,
            "all-caps-title" => Self::AllCapsText,
            _ => return None,
        })
    }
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
    book: &'static str,
    libraries: Vec<&'static str>,
    figures: Vec<Figure>,
    #[serde(skip_serializing_if = "Option::is_none")]
    facts: Option<Value>,
}

/// Review charts and presentation tables against Tufte (VDQI), Cleveland (The Elements of
/// Graphing Data), and Wilke (Fundamentals of Data Visualization) as a Duroxide ledger.
///
/// Inspects Python (Plotly, `go.Table`, Dash AG Grid, Matplotlib, Seaborn, pandas) and
/// React/TypeScript (`react-plotly.js`, `plotly.js`, `ag-grid-react`, `ag-grid-community`).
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
    /// Filter questions and checklist items to principles citing these books (comma-separated).
    #[arg(long, value_enum, value_delimiter = ',')]
    book: Vec<BookId>,
    /// Filter findings and checklist items to these Wilke severity tiers (comma-separated).
    #[arg(long, value_enum, value_delimiter = ',')]
    tier: Vec<Tier>,
}

impl ChartReviewArgs {
    pub(crate) fn run(self, default: Format) -> Result<ExitCode> {
        let books_filter = self.book;
        let tiers_filter = self.tier;
        if self.questions {
            return print_questions(
                self.select.format_override().unwrap_or(default),
                &books_filter,
                &tiers_filter,
            );
        }

        let header = |ledger: &Ledger<Kind, Read>| {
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
            let _ = writeln!(
                out,
                "xpd charts: {} in {files} {file_word} ({python} Python, {typescript} JS/TS), {} {fig_word}, {} checklist {item_word}",
                ledger.count(),
                figures.len(),
                ledger.checklist.len(),
            );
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
        };

        let adapter = self.adapter;
        (self.select).print_with(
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
            header,
        )
    }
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
    books_filter: &[BookId],
    tiers_filter: &[Tier],
) -> Result<ExitCode> {
    let inv = inventory()?;
    let filtered: Vec<&inventory::Question> = inv
        .questions
        .iter()
        .filter(|q| books_filter.is_empty() || books_filter.iter().any(|b| q.has_book(*b)))
        .filter(|q| tiers_filter.is_empty() || tiers_filter.contains(&q.tier))
        .collect();
    let cwd = std::env::current_dir().unwrap_or_default();
    let packages = WorkflowPackages::probe(WorkflowId::Charts, &cwd);
    let catalog = json!({
        "book": BOOK,
        "books": inv.books,
        "facts": inv.facts,
        "questions": filtered.iter().map(|q| q.to_catalog_json()).collect::<Vec<_>>(),
        "packages": packages,
    });
    match format {
        Format::Json => println!("{catalog}"),
        Format::Text => {
            let mut text = catalog_text(&inv, &filtered);
            if let Some(packages) = packages {
                packages.write_text(&mut text);
            }
            print!("{text}");
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// Formats `xpd chart-review --questions --format text`.
fn catalog_text(inv: &Inventory, questions: &[&inventory::Question]) -> String {
    let mut out = String::new();
    out.push_str("Facts that --adapter measures:\n");
    for fact in &inv.facts {
        let _ = writeln!(out, "  {}: {}", fact.id, fact.text);
    }
    let _ = writeln!(out, "\nQuestions from {BOOK}, {} total:", questions.len());
    for q in questions {
        let cites: Vec<String> = q
            .sources
            .iter()
            .map(|src| format!("{} p. {}", src.book.short(), src.page))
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

/// Whether `lang` is a JavaScript or TypeScript language parsed by `tsx`.
fn is_js_ts(lang: SupportLang) -> bool {
    matches!(
        lang,
        SupportLang::TypeScript | SupportLang::Tsx | SupportLang::JavaScript
    )
}

/// Opens a plotly-only rule workspace for Python files.
fn plotly_workspace(paths: &[PathBuf], tree: Tree<'_>) -> Result<Workspace> {
    let root = tree
        .top
        .map(Path::to_path_buf)
        .or_else(|| {
            let first = paths.first()?;
            let absolute = fs::canonicalize(first).ok()?;
            Some(if absolute.is_dir() {
                absolute
            } else {
                absolute.parent().unwrap_or(&absolute).to_path_buf()
            })
        })
        .unwrap_or_else(|| PathBuf::from("."));
    let filters = Filters {
        rules: vec!["plotly".to_owned()],
        severity: None,
    };
    Workspace::open(root, None, &filters).or_else(|_| Workspace::bundled(Style::Default))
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
    books_filter: &[BookId],
    tiers_filter: &[Tier],
) -> Result<SurveyOutput<Kind, Read>> {
    let inv = inventory()?;
    let files = &listing.files;
    let workspace = files
        .iter()
        .any(|(_, lang)| *lang == SupportLang::Python)
        .then(|| plotly_workspace(paths, tree))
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
    if !tiers_filter.is_empty() {
        findings.retain(|finding| tiers_filter.contains(&finding.kind.wilke_tier()));
    }
    let checklist = build_checklist(&inv, &figures, coverage, books_filter, tiers_filter);

    let read = Read {
        files: python_count + ts_count,
        python: python_count,
        typescript: ts_count,
        book: BOOK,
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
    books_filter: &[BookId],
    tiers_filter: &[Tier],
) -> Vec<ChecklistEntry> {
    let mut checklist = Vec::new();
    for fig in figures {
        for q in &inv.questions {
            if !books_filter.is_empty() && !books_filter.iter().any(|book| q.has_book(*book)) {
                continue;
            }
            if !tiers_filter.is_empty() && !tiers_filter.contains(&q.tier) {
                continue;
            }
            if q.applies_to(fig.kind) && q.needs_checklist(coverage) {
                let primary = q.primary_source();
                checklist.push(ChecklistEntry {
                    requires_na: false,
                    answer: None,
                    id: format!("{}/{}", fig.id, q.id),
                    file: fig.tracked.clone(),
                    figure: format!(
                        "{}:{} ({} in {})",
                        fig.file, fig.line, fig.kind, fig.library
                    ),
                    kind: fig.kind.to_owned(),
                    question: q.id.clone(),
                    book: Some(primary.book.short().to_owned()),
                    tier: Some(q.tier.as_str().to_owned()),
                    page: primary.page,
                    principle: q.principle.clone(),
                    text: q.text.clone(),
                    look: q.look.clone(),
                });
            }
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
