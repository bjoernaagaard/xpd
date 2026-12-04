//! Presentation review ledgers backed by the shared `rules/xpd/present.yml` catalog:
//! `xpd charts` (single-panel statistical charts), `xpd tables` (presentation tables and AG Grid),
//! and `xpd views` (multi-panel layouts, Dash dashboards, geospatial maps, networks, hierarchies,
//! flows, and page-level narrative presentation).
//!
//! Mechanical findings (static AST rules plus optional `--adapter` runtime figure measurements)
//! gate objectively on removal, while remaining per-figure judgment questions form a durable
//! checklist that must be fixed or answered with a reason before `finish`.

mod chart_python;
pub(crate) mod color;
pub(crate) mod create;
mod html_table;
mod inventory;
pub(crate) mod runtime;
mod tsx;

use crate::javascript::is_js_ts;
use crate::ledger::FindingPlace;

use std::collections::{BTreeMap, BTreeSet};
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
    self, AdapterPolicy, ChecklistEntry, Ledger, LedgerFinding, LedgerKind, Select, SurveyOutput,
    Tree, WorkflowId, WorkflowPackages,
};
use crate::output::Format;
use crate::syntax;
use crate::workspace::Workspace;

pub(crate) use inventory::{Inventory, PresentationWorkflow, Tier, catalog, load};

pub(crate) type Finding = LedgerFinding<Kind>;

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
    const fn is_table_specific(self) -> bool {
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

/// Mechanical finding kinds scoped to `xpd charts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum ChartKind {
    NonZeroBaseline,
    DualAxis,
    ExtraDimensions,
    DistortedSize,
    UndeflatedMoney,
    MissingContext,
    LogScaleBars,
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
    VerticalAspectRatio,
    PoorBanking,
    LegendInsidePlot,
    MissingLabels,
    MissingTitle,
    MissingSource,
}

/// Mechanical finding kinds scoped to `xpd tables`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum TableKind {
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
    AllCapsText,
}

/// Mechanical finding kinds scoped to `xpd views`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum ViewKind {
    NonEqualAreaChoropleth,
    ExtraDimensions,
    DistortedSize,
    UndeflatedMoney,
    MissingContext,
    DefaultTemplate,
    BoxedFrame,
    HeavyGrid,
    PatternFill,
    AnimationInsteadOfMultiples,
    FreeFacetScales,
    RainbowColorscale,
    CvdCollision,
    TooManyColors,
    OversaturatedFill,
    ExcessTicks,
    ZeroMissingAmbiguity,
    InconsistentCompoundColors,
    LegendInsteadOfLabels,
    LegendOrderMismatch,
    LabelCollision,
    ColumnNameLabel,
    RotatedTicks,
    AllCapsText,
    TinyAxisLabels,
    LegendInsidePlot,
    MissingLabels,
    MissingTitle,
    MissingSource,
}

trait PresentationKind: LedgerKind<Group = Group> + Into<Kind> + TryFrom<Kind> {
    const PRESENTATION: PresentationWorkflow;
}

macro_rules! impl_presentation_kind {
    (
        $ty:ident,
        workflow = $wf:expr,
        presentation = $pres:expr,
        groups = [$($group:expr),+ $(,)?],
        variants = [$($variant:ident),+ $(,)?]
    ) => {
        impl From<$ty> for Kind {
            fn from(value: $ty) -> Self {
                match value {
                    $($ty::$variant => Self::$variant,)+
                }
            }
        }

        impl TryFrom<Kind> for $ty {
            type Error = ();

            fn try_from(value: Kind) -> std::result::Result<Self, Self::Error> {
                match value {
                    $(Kind::$variant => Ok(Self::$variant),)+
                    _ => Err(()),
                }
            }
        }

        impl LedgerKind for $ty {
            type Group = Group;

            const WORKFLOW: WorkflowId = $wf;
            const GROUPS: &'static [Group] = &[$($group),+];

            fn tier(self) -> Option<&'static str> {
                Some(catalog().tier_of(Kind::from(self)).as_str())
            }

            fn group(self) -> Group {
                catalog().group_of(Kind::from(self))
            }

            fn heading(group: Group) -> &'static str {
                catalog().heading_of(group)
            }
        }

        impl PresentationKind for $ty {
            const PRESENTATION: PresentationWorkflow = $pres;
        }
    };
}

impl_presentation_kind!(
    ChartKind,
    workflow = WorkflowId::Charts,
    presentation = PresentationWorkflow::Charts,
    groups = [
        Group::GraphicalIntegrity,
        Group::DistributionsAndUncertainty,
        Group::DataInkAndChartjunk,
        Group::EncodingAndForm,
        Group::WordsAndLayout,
    ],
    variants = [
        NonZeroBaseline,
        DualAxis,
        ExtraDimensions,
        DistortedSize,
        UndeflatedMoney,
        MissingContext,
        LogScaleBars,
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
        VerticalAspectRatio,
        PoorBanking,
        LegendInsidePlot,
        MissingLabels,
        MissingTitle,
        MissingSource,
    ]
);

impl_presentation_kind!(
    TableKind,
    workflow = WorkflowId::Tables,
    presentation = PresentationWorkflow::Tables,
    groups = [Group::TabularPresentation, Group::WordsAndLayout],
    variants = [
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
        AllCapsText,
    ]
);

impl_presentation_kind!(
    ViewKind,
    workflow = WorkflowId::Views,
    presentation = PresentationWorkflow::Views,
    groups = [
        Group::GraphicalIntegrity,
        Group::DataInkAndChartjunk,
        Group::EncodingAndForm,
        Group::WordsAndLayout,
    ],
    variants = [
        NonEqualAreaChoropleth,
        ExtraDimensions,
        DistortedSize,
        UndeflatedMoney,
        MissingContext,
        DefaultTemplate,
        BoxedFrame,
        HeavyGrid,
        PatternFill,
        AnimationInsteadOfMultiples,
        FreeFacetScales,
        RainbowColorscale,
        CvdCollision,
        TooManyColors,
        OversaturatedFill,
        ExcessTicks,
        ZeroMissingAmbiguity,
        InconsistentCompoundColors,
        LegendInsteadOfLabels,
        LegendOrderMismatch,
        LabelCollision,
        ColumnNameLabel,
        RotatedTicks,
        AllCapsText,
        TinyAxisLabels,
        LegendInsidePlot,
        MissingLabels,
        MissingTitle,
        MissingSource,
    ]
);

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

/// One detected chart, presentation table, or view in a surveyed file.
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

/// What a presentation review survey (`charts`, `tables`, or `views`) read.
#[derive(Debug, Serialize)]
struct Read {
    files: usize,
    python: usize,
    typescript: usize,
    book: String,
    libraries: Vec<&'static str>,
    figures: Vec<Figure>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    other_tracks: BTreeMap<String, usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    facts: Option<Value>,
}

/// Review single-panel statistical charts against ten visualization books (Tufte, Cleveland,
/// Wilke, Knaflic, Few, Jenkinson, Munzner, Miller, and Aigner) as a Duroxide ledger.
///
/// Inspects Python (Plotly, Matplotlib, Seaborn, pandas) and JavaScript or TypeScript
/// (`react-plotly.js`, `plotly.js`). Presentation tables belong to `xpd tables`, and multi-panel
/// views, maps, networks, hierarchies, and report layout belong to `xpd views`.
#[derive(Debug, clap::Args)]
#[command(after_long_help = "Examples:
  xpd charts src/
  xpd charts report.py --adapter figures.py --format json
  xpd charts start src/ --check \"pytest\" --adapter figures.py
  xpd charts --questions --format json")]
pub(crate) struct ChartsArgs {
    #[command(flatten)]
    select: Select<ChartKind, PresentationStage>,
    /// A Python adapter file or shell command that emits rendered figure specs for runtime checks.
    #[arg(long, value_name = "ADAPTER")]
    adapter: Option<String>,
    /// Print the inventory of `xpd charts` questions and runtime facts, with no file scan.
    #[arg(long)]
    questions: bool,
    /// Filter questions and checklist items to principles citing these books (comma-separated
    /// keys of `books` in rules/xpd/present.yml, such as `tufte,wilke`).
    #[arg(long, value_delimiter = ',')]
    book: Vec<String>,
    /// Filter findings and checklist items to these Wilke severity tiers (comma-separated).
    #[arg(long, value_enum, value_delimiter = ',')]
    tier: Vec<Tier>,
}

impl ChartsArgs {
    pub(crate) fn run(self, default: Format) -> Result<ExitCode> {
        let mode = if self.questions {
            CliMode::Questions
        } else {
            CliMode::Survey
        };
        run_presentation_cli(
            self.select,
            self.adapter.as_deref(),
            mode,
            &self.book,
            &self.tier,
            default,
        )
    }
}

/// Review presentation tables and data grids against tabular presentation principles as a Duroxide
/// ledger.
///
/// Inspects Python (`go.Table`, `dash_ag_grid.AgGrid`) and JavaScript or TypeScript
/// (`ag-grid-react`, `ag-grid-community`, Plotly table traces) for vertical rules, zebra striping,
/// number formatting, alignment, topical grouping, raw headers, and zero-versus-missing clarity.
#[derive(Debug, clap::Args)]
#[command(after_long_help = "Examples:
  xpd tables src/
  xpd tables summary.py --adapter table_figures.py --format json
  xpd tables start src/ --check \"pytest\" --adapter table_figures.py
  xpd tables --questions --format json")]
pub(crate) struct TablesArgs {
    #[command(flatten)]
    select: Select<TableKind, PresentationStage>,
    /// A Python adapter file or shell command that emits rendered table specs for runtime checks.
    #[arg(long, value_name = "ADAPTER")]
    adapter: Option<String>,
    /// Print the inventory of table-review questions and runtime facts, with no file scan.
    #[arg(long)]
    questions: bool,
    /// Filter questions and checklist items to principles citing these books (comma-separated
    /// keys of `books` in rules/xpd/present.yml, such as `few,jenkinson`).
    #[arg(long, value_delimiter = ',')]
    book: Vec<String>,
    /// Filter findings and checklist items to these Wilke severity tiers (comma-separated).
    #[arg(long, value_enum, value_delimiter = ',')]
    tier: Vec<Tier>,
}

impl TablesArgs {
    pub(crate) fn run(self, default: Format) -> Result<ExitCode> {
        let mode = if self.questions {
            CliMode::Questions
        } else {
            CliMode::Survey
        };
        run_presentation_cli(
            self.select,
            self.adapter.as_deref(),
            mode,
            &self.book,
            &self.tier,
            default,
        )
    }
}

/// Review multi-panel layouts, Dash dashboards, geospatial maps, networks, hierarchies, flows,
/// and page-level narrative presentation as a Duroxide ledger.
///
/// Inspects small multiples, subplots, facets, choropleths, Sankey or treemap layouts, and
/// document-level headlines, captions, provenance, and cross-figure coherence.
#[derive(Debug, clap::Args)]
#[command(after_long_help = "Examples:
  xpd views src/
  xpd views dashboard.py --adapter view_figures.py --format json
  xpd views start src/ --check \"pytest\" --adapter view_figures.py
  xpd views --questions --format json")]
pub(crate) struct ViewsArgs {
    #[command(flatten)]
    select: Select<ViewKind, PresentationStage>,
    /// A Python adapter file or shell command that emits rendered view specs for runtime checks.
    #[arg(long, value_name = "ADAPTER")]
    adapter: Option<String>,
    /// Print the inventory of view-review questions and runtime facts, with no file scan.
    #[arg(long)]
    questions: bool,
    /// Filter questions and checklist items to principles citing these books (comma-separated
    /// keys of `books` in rules/xpd/present.yml, such as `wilke,munzner`).
    #[arg(long, value_delimiter = ',')]
    book: Vec<String>,
    /// Filter findings and checklist items to these Wilke severity tiers (comma-separated).
    #[arg(long, value_enum, value_delimiter = ',')]
    tier: Vec<Tier>,
}

impl ViewsArgs {
    pub(crate) fn run(self, default: Format) -> Result<ExitCode> {
        let mode = if self.questions {
            CliMode::Questions
        } else {
            CliMode::Survey
        };
        run_presentation_cli(
            self.select,
            self.adapter.as_deref(),
            mode,
            &self.book,
            &self.tier,
            default,
        )
    }
}

/// A stage of `xpd charts`, `xpd tables`, or `xpd views`: a recorded review stage, or a stage
/// of creating a new figure.
#[derive(Debug, clap::Subcommand)]
pub(crate) enum PresentationStage {
    #[command(flatten)]
    Ledger(ledger::run_stage::Action),
    /// Create a new chart, table, or view from a declared spec: xpd routes the reader task to
    /// a form, scaffolds the file, renders and measures it, and asks scoped review questions.
    Create {
        #[command(subcommand)]
        step: create::CreateCommand,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CliMode {
    Questions,
    Survey,
}

fn run_presentation_cli<K: PresentationKind>(
    select: Select<K, PresentationStage>,
    adapter: Option<&str>,
    mode: CliMode,
    books_filter: &[String],
    tiers_filter: &[Tier],
    default: Format,
) -> Result<ExitCode> {
    load()?.check_book_keys(books_filter)?;
    let (created, select) = select.split_stage(|stage| match stage {
        PresentationStage::Ledger(action) => Ok(action),
        PresentationStage::Create { step } => Err(step),
    });
    if let Some(step) = created {
        let format = select.format_override().unwrap_or(default);
        return create::run_create(K::PRESENTATION, step, format);
    }
    if mode == CliMode::Questions {
        return print_questions::<K>(
            select.format_override().unwrap_or(default),
            books_filter,
            tiers_filter,
        );
    }

    select.print_with_package_probe(
        default,
        adapter,
        |paths, files, top, commit, adapter, policy| {
            survey_for::<K>(
                paths,
                files,
                &Listing::of(paths, files, top, commit)?,
                adapter,
                policy,
                books_filter,
                tiers_filter,
            )
        },
        format_presentation_header::<K>,
        |read| read.python > 0 || read.typescript == 0,
    )
}

fn figure_nouns(workflow: PresentationWorkflow, count: usize) -> (&'static str, &'static str) {
    match workflow {
        PresentationWorkflow::Charts => (if count == 1 { "figure" } else { "figures" }, "Figures:"),
        PresentationWorkflow::Tables => (if count == 1 { "table" } else { "tables" }, "Tables:"),
        PresentationWorkflow::Views => (if count == 1 { "view" } else { "views" }, "Views:"),
    }
}

fn tier_summary_note<K: PresentationKind>(ledger: &Ledger<K, Read>) -> String {
    let (mut wrong, mut bad, mut ugly) = (0usize, 0usize, 0usize);
    for (kind, count) in ledger.summary.kind_counts() {
        match catalog().tier_of(kind.into()) {
            Tier::Wrong => wrong += count,
            Tier::Bad => bad += count,
            Tier::Ugly => ugly += count,
        }
    }
    if wrong + bad + ugly > 0 {
        format!(" ({wrong} wrong, {bad} bad, {ugly} ugly)")
    } else {
        String::new()
    }
}

fn format_presentation_header<K: PresentationKind>(ledger: &Ledger<K, Read>) -> String {
    let Read {
        files,
        python,
        typescript,
        libraries,
        figures,
        other_tracks,
        facts,
        ..
    } = &ledger.read;
    let mut out = String::new();
    let file_word = if *files == 1 { "file" } else { "files" };
    let (fig_word, section_heading) = figure_nouns(K::PRESENTATION, figures.len());
    let item_word = if ledger.checklist.len() == 1 {
        "item"
    } else {
        "items"
    };
    let tier_note = tier_summary_note(ledger);
    let _ = writeln!(
        out,
        "xpd {}: {}{tier_note} in {files} {file_word} ({python} Python, {typescript} JS/TS), {} {fig_word}, {} checklist {item_word}",
        K::WORKFLOW.as_str(),
        ledger.count(),
        figures.len(),
        ledger.checklist.len(),
    );
    if facts.is_none() && !figures.is_empty() {
        let runtime_note = match K::PRESENTATION {
            PresentationWorkflow::Charts => {
                "CVD color, banking, density, typography, and axis ranges"
            }
            PresentationWorkflow::Tables => {
                "table borders, decimal formatting, alignment, ordering, and grouping"
            }
            PresentationWorkflow::Views => {
                "compound panel colors, facet scales, choropleth projections, and typography"
            }
        };
        let _ = writeln!(
            out,
            "Note: static-only scan; pass --adapter to run runtime checks ({runtime_note})."
        );
    }
    if !other_tracks.is_empty() {
        let hints: Vec<String> = other_tracks
            .iter()
            .map(|(track, count)| {
                let noun = match (track.as_str(), *count) {
                    ("charts", 1) => "chart",
                    ("charts", _) => "charts",
                    ("tables", 1) => "table",
                    ("tables", _) => "tables",
                    ("views", 1) => "view",
                    ("views", _) => "views",
                    ("animate", 1) => "animation scene",
                    ("animate", _) => "animation scenes",
                    (other, _) => other,
                };
                format!("{count} {noun} (run `xpd {track}`)")
            })
            .collect();
        let _ = writeln!(out, "Also detected in these files: {}.", hints.join(", "));
    }
    if !libraries.is_empty() {
        let _ = writeln!(out, "Libraries: {}", libraries.join(", "));
    }
    if !figures.is_empty() {
        let _ = writeln!(out, "{section_heading}");
        for fig in figures {
            let _ = writeln!(
                out,
                "  {}  {}:{}  {} ({} in {}, route: {})",
                fig.id, fig.file, fig.line, fig.call, fig.kind, fig.library, fig.route
            );
        }
    }
    if let Some(facts) = facts {
        append_adapter_header(&mut out, facts);
    }
    out
}

fn append_adapter_header(out: &mut String, facts: &Value) {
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

/// Runs a static `charts` survey without runtime adapters for `xpd audit` and `xpd present`.
pub(crate) fn audit_survey(
    paths: &[PathBuf],
    files: Tree<'_>,
    top: Option<&Path>,
    commit: &str,
) -> Result<ledger::AuditSurvey> {
    audit_survey_for::<ChartKind>(paths, files, top, commit)
}

/// Runs a static `tables` survey without runtime adapters for `xpd audit` and `xpd present`.
pub(crate) fn audit_tables_survey(
    paths: &[PathBuf],
    files: Tree<'_>,
    top: Option<&Path>,
    commit: &str,
) -> Result<ledger::AuditSurvey> {
    audit_survey_for::<TableKind>(paths, files, top, commit)
}

/// Runs a static `views` survey without runtime adapters for `xpd audit` and `xpd present`.
pub(crate) fn audit_views_survey(
    paths: &[PathBuf],
    files: Tree<'_>,
    top: Option<&Path>,
    commit: &str,
) -> Result<ledger::AuditSurvey> {
    audit_survey_for::<ViewKind>(paths, files, top, commit)
}

fn audit_survey_for<K: PresentationKind>(
    paths: &[PathBuf],
    files: Tree<'_>,
    top: Option<&Path>,
    commit: &str,
) -> Result<ledger::AuditSurvey> {
    let listing = Listing::of(paths, files, top, commit)?;
    Ok(ledger::AuditSurvey::from_output(survey_for::<K>(
        paths,
        files,
        &listing,
        None,
        AdapterPolicy::BestEffort,
        &[],
        &[],
    )?))
}

/// What one runtime survey of a scaffolded figure file found, free of the workflow's kind type.
#[derive(Debug)]
struct CreatedSurvey {
    figures: Vec<Figure>,
    facts: Option<Value>,
    findings: Vec<ledger::AuditFinding>,
    checklist: Vec<ChecklistEntry>,
}

/// Surveys the scaffolded figure file `output` for `workflow`, measuring it through its own
/// `figures()` function. `output` is relative to the current directory, the project root.
fn survey_created_file(workflow: PresentationWorkflow, output: &Path) -> Result<CreatedSurvey> {
    match workflow {
        PresentationWorkflow::Charts => survey_created_file_for::<ChartKind>(output),
        PresentationWorkflow::Tables => survey_created_file_for::<TableKind>(output),
        PresentationWorkflow::Views => survey_created_file_for::<ViewKind>(output),
    }
}

fn survey_created_file_for<K: PresentationKind>(output: &Path) -> Result<CreatedSurvey> {
    let paths = [output.to_path_buf()];
    let top = ledger::git_repository(output);
    let tree = Tree {
        top: top.as_deref(),
        shown_from: None,
    };
    let listing = Listing::of(&paths, tree, top.as_deref(), "HEAD")?;
    let adapter = output.to_string_lossy();
    let mut surveyed = survey_for::<K>(
        &paths,
        tree,
        &listing,
        Some(&adapter),
        AdapterPolicy::Required,
        &[],
        &[],
    )?;
    Ok(CreatedSurvey {
        figures: std::mem::take(&mut surveyed.read.figures),
        facts: surveyed.read.facts.take(),
        checklist: std::mem::take(&mut surveyed.checklist),
        findings: ledger::AuditSurvey::from_output(surveyed).findings,
    })
}

/// Prints `xpd {charts,tables,views} --questions`, filtered by workflow plus optional book and tier flags.
fn print_questions<K: PresentationKind>(
    format: Format,
    books_filter: &[String],
    tiers_filter: &[Tier],
) -> Result<ExitCode> {
    let inv = load()?;
    let workflow = K::PRESENTATION;
    let manifest = inv.manifest(workflow);
    let filtered: Vec<&inventory::Question> = inv
        .questions_for(workflow)
        .filter(|q| books_filter.is_empty() || books_filter.iter().any(|b| q.has_book(b)))
        .filter(|q| tiers_filter.is_empty() || tiers_filter.contains(&q.tier))
        .collect();
    let allowed_groups: BTreeSet<&str> = manifest.groups.iter().map(String::as_str).collect();
    let groups: Vec<&inventory::GroupMeta> = inv
        .groups
        .iter()
        .filter(|group| allowed_groups.contains(group.id.as_str()))
        .collect();
    let findings: Vec<Value> = inv
        .findings
        .iter()
        .filter(|finding| {
            Kind::from_str(&finding.id, false)
                .ok()
                .and_then(|kind| K::try_from(kind).ok())
                .is_some()
        })
        .map(|finding| finding_json(inv, finding))
        .collect();
    let wf_question_ids: BTreeSet<&str> = inv
        .questions_for(workflow)
        .map(|question| question.id.as_str())
        .collect();
    let conflicts: Vec<&inventory::Conflict> = inv
        .conflicts
        .iter()
        .filter(|conflict| wf_question_ids.contains(conflict.question.as_str()))
        .collect();
    let cwd = std::env::current_dir().unwrap_or_default();
    let packages = WorkflowPackages::probe(K::WORKFLOW, &cwd);
    let catalog = json!({
        "workflow": workflow,
        "manifest": manifest,
        "book": inv.books_line(),
        "books": inv.books,
        "facts": inv.facts_for(workflow),
        "groups": groups,
        "questions": filtered.iter().map(|q| q.to_catalog_json(inv)).collect::<Vec<_>>(),
        "findings": findings,
        "conflicts": conflicts,
        "packages": packages,
    });
    match format {
        Format::Json => println!("{catalog}"),
        Format::Text => {
            let mut text = catalog_text(inv, workflow, &filtered);
            if let Some(packages) = packages {
                packages.write_text(&mut text);
            }
            print!("{text}");
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// The JSON of one finding kind in `xpd {charts,tables,views} --questions`, with primary tier.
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

/// Formats `xpd {charts,tables,views} --questions --format text`.
fn catalog_text(
    inv: &Inventory,
    workflow: PresentationWorkflow,
    questions: &[&inventory::Question],
) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "xpd {}: {}",
        workflow.as_str(),
        inv.manifest(workflow).summary
    );
    out.push_str("\nFacts that --adapter measures:\n");
    for fact in inv.facts_for(workflow) {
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
    shown: String,
    tracked: String,
    libraries: Vec<&'static str>,
    figures: Vec<Figure>,
    findings: Vec<Finding>,
    animate_scenes: usize,
}

fn figure_track(kind: &str) -> PresentationWorkflow {
    match kind {
        "table" => PresentationWorkflow::Tables,
        "map" | "panels" | "network" | "hierarchy" | "flow" | "view" => PresentationWorkflow::Views,
        _ => PresentationWorkflow::Charts,
    }
}

/// Counts `ManimGX` scene classes in a Python file without executing Python.
pub(crate) fn extract_manimgx_scenes(text: &str, root: &syntax::Root) -> Vec<String> {
    if !text.contains("manimgx") {
        return Vec::new();
    }
    let mut scenes = Vec::new();
    for node in root.root().dfs() {
        if node.kind() != "class_definition" {
            continue;
        }
        let Some(name) = node.field("name") else {
            continue;
        };
        let Some(supers) = node.field("superclasses") else {
            continue;
        };
        let super_text = supers.text();
        if super_text.contains("Scene") {
            scenes.push(name.text().to_string());
        }
    }
    scenes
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
        let animate_scenes = extract_manimgx_scenes(&text, &root).len();
        let surveyed = chart_python::survey_file(path, &shown, &tracked, &text, &root, workspace);
        Some(FileResult {
            is_python: true,
            is_js_ts: false,
            shown,
            tracked,
            libraries: surveyed.libraries,
            figures: surveyed.figures,
            findings: surveyed.findings,
            animate_scenes,
        })
    } else {
        let surveyed = tsx::survey_file(&shown, &tracked, &root);
        Some(FileResult {
            is_python: false,
            is_js_ts: true,
            shown,
            tracked,
            libraries: surveyed.libraries,
            figures: surveyed.figures,
            findings: surveyed.findings,
            animate_scenes: 0,
        })
    }
}

struct AggregatedStatic {
    python_count: usize,
    ts_count: usize,
    libraries: BTreeSet<&'static str>,
    figures: Vec<Figure>,
    raw_findings: Vec<Finding>,
    other_tracks: BTreeMap<String, usize>,
}

fn aggregate_static_results(
    per_file: Vec<FileResult>,
    workflow: PresentationWorkflow,
) -> AggregatedStatic {
    let mut agg = AggregatedStatic {
        python_count: 0,
        ts_count: 0,
        libraries: BTreeSet::new(),
        figures: Vec::new(),
        raw_findings: Vec::new(),
        other_tracks: BTreeMap::new(),
    };
    for result in per_file {
        if result.is_python {
            agg.python_count += 1;
        }
        if result.is_js_ts {
            agg.ts_count += 1;
        }
        if result.animate_scenes > 0 {
            *agg.other_tracks.entry("animate".to_owned()).or_insert(0) += result.animate_scenes;
        }
        let mut file_matching = Vec::new();
        for fig in &result.figures {
            let track = figure_track(fig.kind);
            if track == workflow {
                file_matching.push(fig.clone());
            } else {
                *agg.other_tracks
                    .entry(track.as_str().to_owned())
                    .or_insert(0) += 1;
            }
        }
        if workflow == PresentationWorkflow::Views
            && file_matching.is_empty()
            && !result.figures.is_empty()
        {
            let first = &result.figures[0];
            file_matching.push(Figure {
                id: ledger::finding_id("view", &result.tracked, 1),
                file: result.shown.clone(),
                tracked: result.tracked.clone(),
                line: first.line,
                symbol: first.symbol.clone(),
                call: "page composition".to_owned(),
                kind: inventory::VIEW_KIND,
                library: first.library,
                route: route_for(inventory::VIEW_KIND),
            });
        }
        if !file_matching.is_empty() {
            agg.libraries.extend(result.libraries);
            agg.figures.extend(file_matching);
            for finding in result.findings {
                if workflow == PresentationWorkflow::Tables && !finding.kind.is_table_specific() {
                    continue;
                }
                agg.raw_findings.push(finding);
            }
        }
    }
    agg
}

/// Surveys `paths` for static figures, mechanical findings, optional runtime measurements, and
/// the per-figure checklist scoped to presentation workflow `K`.
fn survey_for<K: PresentationKind>(
    paths: &[PathBuf],
    tree: Tree<'_>,
    listing: &Listing,
    adapter: Option<&str>,
    policy: AdapterPolicy,
    books_filter: &[String],
    tiers_filter: &[Tier],
) -> Result<SurveyOutput<K, Read>> {
    let inv = load()?;
    let workflow = K::PRESENTATION;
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
    let mut agg = aggregate_static_results(per_file, workflow);

    let runtime_result = match adapter {
        Some(spec) => {
            let work_dir = tree
                .top
                .filter(|_| tree.shown_from.is_some())
                .map(Path::to_path_buf)
                .or_else(|| std::env::current_dir().ok())
                .unwrap_or_else(|| PathBuf::from("."));
            Some(runtime::measure(spec, &work_dir, policy, workflow)?)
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
        agg.raw_findings.extend(res.findings);
        res.summary
    });

    let mut findings: Vec<LedgerFinding<K>> = Vec::new();
    for finding in agg.raw_findings {
        let Ok(scoped_kind) = K::try_from(finding.kind) else {
            continue;
        };
        if !tiers_filter.is_empty() && !tiers_filter.contains(&inv.tier_of(finding.kind)) {
            continue;
        }
        findings.push(LedgerFinding {
            kind: scoped_kind,
            key: finding.key,
            places: finding.places,
            evidence: inv.cited(finding.kind, &finding.evidence),
            weight: finding.weight,
        });
    }

    let checklist = build_checklist(
        inv,
        workflow,
        &agg.figures,
        coverage,
        books_filter,
        tiers_filter,
    );

    let read = Read {
        files: agg.python_count + agg.ts_count,
        python: agg.python_count,
        typescript: agg.ts_count,
        book: inv.books_line(),
        libraries: agg.libraries.into_iter().collect(),
        figures: agg.figures,
        other_tracks: agg.other_tracks,
        facts,
    };

    Ok(SurveyOutput {
        advice: Vec::new(),
        read,
        findings: ledger::named(findings),
        checklist,
    })
}

/// Builds the per-figure checklist from the shared inventory scoped to `workflow`.
fn build_checklist(
    inv: &Inventory,
    workflow: PresentationWorkflow,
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
        for q in inv.questions_for(workflow) {
            if !books_filter.is_empty() && !books_filter.iter().any(|book| q.has_book(book)) {
                continue;
            }
            if !tiers_filter.is_empty() && !tiers_filter.contains(&q.tier) {
                continue;
            }
            if !q.applies_to(workflow, fig.kind)
                || !q.needs_checklist(fig.library, host, coverage, inv)
            {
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

/// Recommended great-tables, Plotly or AG Grid target call for a figure kind.
pub(crate) fn route_for(kind: &str) -> &'static str {
    match kind {
        "table" => "great_tables.GT, go.Table, or AG Grid (dash_ag_grid.AgGrid / AgGridReact)",
        "pie" => "go.Table, or px.bar sorted by value",
        "bar" => "px.bar",
        "histogram" => "px.histogram",
        "line" => "px.line",
        "area" => "px.area",
        "scatter" => "px.scatter",
        "box" => "px.box, or a quartile plot with go.Scatter",
        "heatmap" => "px.imshow",
        "map" => "px.choropleth",
        "hierarchy" => "px.treemap or px.icicle",
        "flow" => "go.Sankey or px.parallel_categories",
        "network" => "go.Scatter node and edge traces placed with a networkx layout",
        "view" => "make_subplots, facet_col, or structured report layout",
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
