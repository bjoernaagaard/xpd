//! Measures a rendered HTML table, such as the output of great-tables `GT.as_raw_html()` or pandas
//! `Styler.to_html()`, for `xpd tables --adapter`.
//!
//! The module parses the markup and the `<style>` rules, resolves the style of each cell, and
//! reports what a reader sees: rules, striping, alignment, number formats, headings, notes and
//! totals. Style resolution applies matching rules in source order with `!important` and inline
//! styles last. It does not rank selectors by specificity.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Value, json};

use super::{Kind, is_all_caps, looks_like_identifier};

/// More flat data rows than this with no group heading is a wall of rows.
const UNGROUPED_HTML_TABLE_ROWS: usize = 12;
/// Left plus right padding of a data cell below this many pixels leaves no gap between columns.
const MIN_CELL_PADDING_X_PX: f64 = 8.0;
/// The pixel size of `1em` when a length is relative.
const EM_PX: f64 = 16.0;

/// One defect of a rendered HTML table.
#[derive(Debug)]
pub(super) struct TableDefect {
    pub(super) kind: Kind,
    pub(super) key: String,
    pub(super) evidence: String,
}

/// The measured facts and the defects of one rendered HTML table.
#[derive(Debug)]
pub(super) struct HtmlTableReport {
    pub(super) facts: Value,
    pub(super) defects: Vec<TableDefect>,
}

#[derive(Debug)]
enum Child {
    Element(usize),
    Text(String),
}

#[derive(Debug, Default)]
struct Element {
    tag: String,
    attrs: BTreeMap<String, String>,
    classes: Vec<String>,
    parent: Option<usize>,
    children: Vec<Child>,
}

#[derive(Debug, Default)]
struct Document {
    elements: Vec<Element>,
    css: String,
}

const VOID_TAGS: [&str; 8] = ["br", "hr", "img", "col", "input", "meta", "link", "wbr"];

impl Document {
    fn parse(html: &str) -> Self {
        let mut doc = Self {
            elements: vec![Element::default()],
            css: String::new(),
        };
        let mut open = vec![0_usize];
        let mut rest = html;
        while !rest.is_empty() {
            let Some(at) = rest.find('<') else {
                doc.push_text(&open, rest);
                break;
            };
            doc.push_text(&open, &rest[..at]);
            rest = &rest[at..];
            if let Some(after) = rest.strip_prefix("<!--") {
                rest = after.find("-->").map_or("", |end| &after[end + 3..]);
                continue;
            }
            let Some(end) = rest.find('>') else {
                break;
            };
            let tag = &rest[1..end];
            rest = &rest[end + 1..];
            if let Some(name) = tag.strip_prefix('/') {
                let name = name.trim().to_ascii_lowercase();
                if let Some(depth) = open
                    .iter()
                    .rposition(|&idx| doc.elements[idx].tag == name)
                    .filter(|&depth| depth > 0)
                {
                    open.truncate(depth);
                }
                continue;
            }
            if tag.starts_with('!') || tag.starts_with('?') {
                continue;
            }
            let (element, self_closed) = parse_start_tag(tag);
            if element.tag == "style" || element.tag == "script" {
                let close = format!("</{}", element.tag);
                let stop = rest.to_ascii_lowercase().find(&close).unwrap_or(rest.len());
                if element.tag == "style" {
                    doc.css.push_str(&rest[..stop]);
                    doc.css.push('\n');
                }
                rest = rest[stop..]
                    .find('>')
                    .map_or("", |gt| &rest[stop + gt + 1..]);
                continue;
            }
            let void = VOID_TAGS.contains(&element.tag.as_str());
            let idx = doc.elements.len();
            let parent = *open.last().unwrap_or(&0);
            doc.elements.push(Element {
                parent: Some(parent),
                ..element
            });
            doc.elements[parent].children.push(Child::Element(idx));
            if !self_closed && !void {
                open.push(idx);
            }
        }
        doc
    }

    fn push_text(&mut self, open: &[usize], text: &str) {
        if !text.is_empty() {
            let parent = *open.last().unwrap_or(&0);
            self.elements[parent]
                .children
                .push(Child::Text(decode_entities(text)));
        }
    }

    fn child_elements(&self, idx: usize) -> impl Iterator<Item = usize> + '_ {
        self.elements[idx]
            .children
            .iter()
            .filter_map(|child| match child {
                Child::Element(child) => Some(*child),
                Child::Text(_) => None,
            })
    }

    fn descendants(&self, idx: usize, tag: &str, out: &mut Vec<usize>) {
        for child in self.child_elements(idx) {
            if self.elements[child].tag == tag {
                out.push(child);
            } else if !(tag != "table" && self.elements[child].tag == "table") {
                self.descendants(child, tag, out);
            }
        }
    }

    fn text(&self, idx: usize) -> String {
        let mut out = String::new();
        self.collect_text(idx, &mut out);
        out.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    fn collect_text(&self, idx: usize, out: &mut String) {
        for child in &self.elements[idx].children {
            match child {
                Child::Text(text) => out.push_str(text),
                Child::Element(child) => {
                    if self.elements[*child].tag == "br" {
                        out.push(' ');
                    }
                    self.collect_text(*child, out);
                }
            }
        }
    }

    fn has_class(&self, idx: usize, class: &str) -> bool {
        self.elements[idx].classes.iter().any(|have| have == class)
    }

    fn attr_usize(&self, idx: usize, name: &str) -> usize {
        self.elements[idx]
            .attrs
            .get(name)
            .and_then(|value| value.trim().parse::<usize>().ok())
            .filter(|&count| count > 0)
            .unwrap_or(1)
    }

    /// The 1-based position of `idx` among the element children of its parent, and their count.
    fn sibling_position(&self, idx: usize) -> (usize, usize) {
        let Some(parent) = self.elements[idx].parent else {
            return (1, 1);
        };
        let siblings: Vec<usize> = self.child_elements(parent).collect();
        let position = siblings.iter().position(|&have| have == idx).unwrap_or(0);
        (position + 1, siblings.len())
    }
}

fn parse_start_tag(tag: &str) -> (Element, bool) {
    let self_closed = tag.trim_end().ends_with('/');
    let tag = tag.trim_end().trim_end_matches('/');
    let name_end = tag.find(char::is_whitespace).unwrap_or(tag.len());
    let mut element = Element {
        tag: tag[..name_end].to_ascii_lowercase(),
        ..Element::default()
    };
    let mut rest = tag[name_end..].trim_start();
    while !rest.is_empty() {
        let key_end = rest
            .find(|ch: char| ch == '=' || ch.is_whitespace())
            .unwrap_or(rest.len());
        let key = rest[..key_end].to_ascii_lowercase();
        rest = rest[key_end..].trim_start();
        let mut value = String::new();
        if let Some(after) = rest.strip_prefix('=') {
            let after = after.trim_start();
            let quote = after.chars().next().filter(|ch| *ch == '"' || *ch == '\'');
            if let Some(quote) = quote {
                let body = &after[1..];
                let end = body.find(quote).unwrap_or(body.len());
                value = decode_entities(&body[..end]);
                rest = body.get(end + 1..).unwrap_or("").trim_start();
            } else {
                let end = after.find(char::is_whitespace).unwrap_or(after.len());
                value = decode_entities(&after[..end]);
                rest = after[end..].trim_start();
            }
        }
        if key == "class" {
            element.classes = value.split_whitespace().map(str::to_owned).collect();
        }
        if !key.is_empty() {
            element.attrs.insert(key, value);
        }
    }
    (element, self_closed)
}

fn decode_entities(text: &str) -> String {
    static ENTITY: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"&(#[0-9]+|#[xX][0-9a-fA-F]+|[a-zA-Z]+);").expect("valid"));
    ENTITY
        .replace_all(text, |found: &regex::Captures<'_>| {
            let name = &found[1];
            let decoded = match name {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                "minus" => Some('\u{2212}'),
                "ndash" => Some('\u{2013}'),
                "mdash" => Some('\u{2014}'),
                _ => name
                    .strip_prefix("#x")
                    .or_else(|| name.strip_prefix("#X"))
                    .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                    .or_else(|| name.strip_prefix('#').and_then(|dec| dec.parse().ok()))
                    .and_then(char::from_u32),
            };
            decoded.map_or_else(|| found[0].to_owned(), String::from)
        })
        .into_owned()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Nth {
    Even,
    Odd,
    Index(usize),
    First,
    Last,
}

#[derive(Debug, Default)]
struct Compound {
    tag: Option<String>,
    id: Option<String>,
    classes: Vec<String>,
    nth: Option<Nth>,
    /// The compound follows its ancestor compound with `>`.
    child_of_previous: bool,
}

/// A selector as its compounds from the outermost ancestor to the subject.
type Selector = Vec<Compound>;

#[derive(Debug)]
struct Rule {
    selectors: Vec<Selector>,
    declarations: Vec<(String, String, bool)>,
}

fn parse_css(css: &str) -> Vec<Rule> {
    static COMMENT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?s)/\*.*?\*/").expect("valid"));
    let css = COMMENT.replace_all(css, "");
    let mut rules = Vec::new();
    let mut rest: &str = &css;
    while let Some(open) = rest.find('{') {
        let head = rest[..open].trim();
        let body = &rest[open + 1..];
        if head.starts_with('@') {
            let mut depth = 1_usize;
            let mut end = body.len();
            for (at, ch) in body.char_indices() {
                match ch {
                    '{' => depth += 1,
                    '}' => {
                        depth -= 1;
                        if depth == 0 {
                            end = at;
                            break;
                        }
                    }
                    _ => {}
                }
            }
            rest = body.get(end + 1..).unwrap_or("");
            continue;
        }
        let end = body.find('}').unwrap_or(body.len());
        let selectors: Vec<Selector> = head.split(',').filter_map(parse_selector).collect();
        if !selectors.is_empty() {
            rules.push(Rule {
                selectors,
                declarations: parse_declarations(&body[..end]),
            });
        }
        rest = body.get(end + 1..).unwrap_or("");
    }
    rules
}

fn parse_declarations(block: &str) -> Vec<(String, String, bool)> {
    let mut out = Vec::new();
    for declaration in block.split(';') {
        let Some((property, value)) = declaration.split_once(':') else {
            continue;
        };
        let value = value.trim();
        let important = value.to_ascii_lowercase().ends_with("!important");
        let value = if important {
            value[..value.len() - "!important".len()].trim()
        } else {
            value
        };
        for (name, part) in expand_shorthand(&property.trim().to_ascii_lowercase(), value) {
            out.push((name, part, important));
        }
    }
    out
}

/// A selector that xpd can match, or `None` for one with a pseudo-class, attribute or combinator
/// it does not read, which then matches nothing.
fn parse_selector(text: &str) -> Option<Selector> {
    let spaced = text.replace('>', " > ");
    let mut selector = Vec::new();
    let mut child_of_previous = false;
    for token in spaced.split_whitespace() {
        if token == ">" {
            child_of_previous = true;
            continue;
        }
        let mut compound = parse_compound(token)?;
        compound.child_of_previous = child_of_previous;
        child_of_previous = false;
        selector.push(compound);
    }
    (!selector.is_empty()).then_some(selector)
}

fn parse_compound(token: &str) -> Option<Compound> {
    static PART: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:([#.]?)([A-Za-z0-9_\-*]+)|:([a-z\-]+)(?:\(([^)]*)\))?)").expect("valid")
    });
    let mut compound = Compound::default();
    let mut rest = token;
    while !rest.is_empty() {
        let found = PART.captures(rest)?;
        if let Some(pseudo) = found.get(3) {
            let argument = found.get(4).map_or("", |arg| arg.as_str()).replace(' ', "");
            compound.nth = Some(match (pseudo.as_str(), argument.as_str()) {
                ("nth-child", "even" | "2n") => Nth::Even,
                ("nth-child", "odd" | "2n+1") => Nth::Odd,
                ("nth-child", index) => Nth::Index(index.parse().ok()?),
                ("first-child", "") => Nth::First,
                ("last-child", "") => Nth::Last,
                _ => return None,
            });
        } else {
            let name = found[2].to_owned();
            match &found[1] {
                "#" => compound.id = Some(name),
                "." => compound.classes.push(name),
                _ if name == "*" => {}
                _ => compound.tag = Some(name.to_ascii_lowercase()),
            }
        }
        rest = &rest[found[0].len()..];
    }
    Some(compound)
}

const BORDER_STYLES: [&str; 10] = [
    "none", "hidden", "solid", "dashed", "dotted", "double", "groove", "ridge", "inset", "outset",
];
const SIDES: [&str; 4] = ["top", "right", "bottom", "left"];

fn is_length(token: &str) -> bool {
    matches!(token, "thin" | "medium" | "thick")
        || token
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_digit() || ch == '.')
}

/// The longhand declarations of one declaration, which is itself when it has no shorthand form.
fn expand_shorthand(property: &str, value: &str) -> Vec<(String, String)> {
    let tokens: Vec<&str> = value.split_whitespace().collect();
    let four_sides = |values: &[&str]| -> [String; 4] {
        let pick = |at: usize| values.get(at).copied().unwrap_or("").to_owned();
        match values.len() {
            1 => [pick(0), pick(0), pick(0), pick(0)],
            2 => [pick(0), pick(1), pick(0), pick(1)],
            3 => [pick(0), pick(1), pick(2), pick(1)],
            _ => [pick(0), pick(1), pick(2), pick(3)],
        }
    };
    let border_of = |sides: &[&str]| -> Vec<(String, String)> {
        let mut out = Vec::new();
        for side in sides {
            let mut style = "none";
            let mut width = "medium";
            for token in &tokens {
                let lower = token.to_ascii_lowercase();
                if BORDER_STYLES.contains(&lower.as_str()) {
                    style = token;
                } else if is_length(&lower) {
                    width = token;
                }
            }
            out.push((format!("border-{side}-style"), style.to_ascii_lowercase()));
            out.push((format!("border-{side}-width"), width.to_ascii_lowercase()));
        }
        out
    };
    match property {
        "border" => border_of(&SIDES),
        "border-top" | "border-right" | "border-bottom" | "border-left" => {
            border_of(&[&property["border-".len()..]])
        }
        "border-style" | "border-width" => {
            let suffix = &property["border-".len()..];
            SIDES
                .iter()
                .zip(four_sides(&tokens))
                .map(|(side, part)| (format!("border-{side}-{suffix}"), part.to_ascii_lowercase()))
                .collect()
        }
        "padding" => SIDES
            .iter()
            .zip(four_sides(&tokens))
            .map(|(side, part)| (format!("padding-{side}"), part))
            .collect(),
        "background" => tokens
            .iter()
            .find(|token| !token.starts_with("url("))
            .map(|color| vec![("background-color".to_owned(), (*color).to_owned())])
            .unwrap_or_default(),
        _ => vec![(property.to_owned(), value.to_owned())],
    }
}

fn length_px(value: &str) -> f64 {
    let value = value.trim().to_ascii_lowercase();
    match value.as_str() {
        "thin" => return 1.0,
        "medium" => return 3.0,
        "thick" => return 5.0,
        _ => {}
    }
    let digits = value.trim_end_matches(|ch: char| ch.is_ascii_alphabetic() || ch == '%');
    let number: f64 = digits.parse().unwrap_or(0.0);
    match &value[digits.len()..] {
        "em" | "rem" => number * EM_PX,
        "pt" => number * 96.0 / 72.0,
        _ => number,
    }
}

type Style = BTreeMap<String, String>;

struct Styles<'a> {
    doc: &'a Document,
    rules: Vec<Rule>,
}

impl Styles<'_> {
    fn compound_matches(&self, idx: usize, compound: &Compound) -> bool {
        let element = &self.doc.elements[idx];
        if compound.tag.as_ref().is_some_and(|tag| *tag != element.tag)
            || compound
                .id
                .as_ref()
                .is_some_and(|id| element.attrs.get("id") != Some(id))
            || !compound
                .classes
                .iter()
                .all(|class| self.doc.has_class(idx, class))
        {
            return false;
        }
        compound.nth.is_none_or(|nth| {
            let (position, count) = self.doc.sibling_position(idx);
            match nth {
                Nth::Even => position % 2 == 0,
                Nth::Odd => position % 2 == 1,
                Nth::Index(want) => position == want,
                Nth::First => position == 1,
                Nth::Last => position == count,
            }
        })
    }

    fn selector_matches(&self, idx: usize, selector: &[Compound]) -> bool {
        let Some((subject, ancestors)) = selector.split_last() else {
            return true;
        };
        if !self.compound_matches(idx, subject) {
            return false;
        }
        if ancestors.is_empty() {
            return true;
        }
        let mut parent = self.doc.elements[idx].parent;
        while let Some(at) = parent.filter(|&at| at != 0) {
            if self.selector_matches(at, ancestors) {
                return true;
            }
            if subject.child_of_previous {
                return false;
            }
            parent = self.doc.elements[at].parent;
        }
        false
    }

    /// The declared style of `idx`, with no value inherited from an ancestor.
    fn own(&self, idx: usize) -> Style {
        let mut style = Style::new();
        match self.doc.elements[idx].tag.as_str() {
            "th" => {
                style.insert("text-align".to_owned(), "center".to_owned());
                style.insert("font-weight".to_owned(), "bold".to_owned());
            }
            "td" => {}
            _ => return self.declared(idx, style),
        }
        for side in SIDES {
            style.insert(format!("padding-{side}"), "1px".to_owned());
        }
        self.declared(idx, style)
    }

    fn declared(&self, idx: usize, mut style: Style) -> Style {
        let inline = self.doc.elements[idx]
            .attrs
            .get("style")
            .map(|text| parse_declarations(text))
            .unwrap_or_default();
        for important in [false, true] {
            for rule in &self.rules {
                if rule
                    .selectors
                    .iter()
                    .any(|selector| self.selector_matches(idx, selector))
                {
                    for (property, value, flagged) in &rule.declarations {
                        if *flagged == important {
                            style.insert(property.clone(), value.clone());
                        }
                    }
                }
            }
            for (property, value, flagged) in &inline {
                if *flagged == important {
                    style.insert(property.clone(), value.clone());
                }
            }
        }
        style
    }

    /// The value of an inherited property for `idx`, from itself or its nearest ancestor.
    fn inherited(&self, idx: usize, property: &str) -> Option<String> {
        let mut at = Some(idx);
        while let Some(here) = at.filter(|&here| here != 0) {
            if let Some(value) = self.own(here).get(property)
                && value != "inherit"
            {
                return Some(value.to_ascii_lowercase());
            }
            at = self.doc.elements[here].parent;
        }
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RowRole {
    Data,
    GroupHeading,
    Summary,
}

#[derive(Debug)]
struct Cell {
    element: usize,
    text: String,
    in_stub: bool,
}

#[derive(Debug)]
struct BodyRow {
    role: RowRole,
    /// The cell that covers each column, as an index into `cells`.
    columns: Vec<Option<usize>>,
    cells: Vec<Cell>,
}

/// Lays the cells of `rows` on a grid, with each `rowspan` and `colspan` covering its columns.
/// A column that a `rowspan` of an earlier row covers holds `None`.
fn lay_out(doc: &Document, rows: &[usize]) -> Vec<(Vec<Option<usize>>, Vec<usize>)> {
    let mut carried: BTreeMap<usize, usize> = BTreeMap::new();
    let mut out = Vec::new();
    for &row in rows {
        let mut columns: Vec<Option<usize>> = Vec::new();
        let mut cells = Vec::new();
        let mut next_carried = BTreeMap::new();
        let skip_carried = |columns: &mut Vec<Option<usize>>, next: &mut BTreeMap<usize, usize>| {
            while let Some(&left) = carried.get(&columns.len()) {
                if left > 1 {
                    next.insert(columns.len(), left - 1);
                }
                columns.push(None);
            }
        };
        for cell in doc
            .child_elements(row)
            .filter(|&idx| matches!(doc.elements[idx].tag.as_str(), "td" | "th"))
        {
            skip_carried(&mut columns, &mut next_carried);
            let at = cells.len();
            cells.push(cell);
            let rowspan = doc.attr_usize(cell, "rowspan");
            for _ in 0..doc.attr_usize(cell, "colspan") {
                if rowspan > 1 {
                    next_carried.insert(columns.len(), rowspan - 1);
                }
                columns.push(Some(at));
            }
        }
        skip_carried(&mut columns, &mut next_carried);
        for (&column, &left) in carried.range(columns.len()..) {
            if left > 1 {
                next_carried.insert(column, left - 1);
            }
        }
        carried = next_carried;
        out.push((columns, cells));
    }
    out
}

static TOTAL_LABEL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:grand\s+|sub)?totals?\b|\b(?:sub)?totals?$|^sum\b|^overall\b|^all\s")
        .expect("valid")
});

/// What the displayed text of a cell holds.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Shown {
    Number {
        value: f64,
        decimals: usize,
    },
    /// An empty cell, or the raw text of a missing value such as `nan` or `None`.
    RawMissing,
    Text,
}

fn read_shown(text: &str) -> Shown {
    let trimmed = text.trim();
    if matches!(
        trimmed,
        "" | "nan" | "NaN" | "None" | "NA" | "<NA>" | "NaT" | "null"
    ) {
        return Shown::RawMissing;
    }
    let negative_parens = trimmed.starts_with('(') && trimmed.ends_with(')');
    let cleaned: String = trimmed
        .trim_matches(|ch| matches!(ch, '(' | ')' | '%' | '$' | '€' | '£' | '¥'))
        .chars()
        .filter(|ch| !matches!(ch, ',' | '\u{a0}' | '\u{2009}' | '\u{202f}' | ' ' | '+'))
        .map(|ch| if ch == '\u{2212}' { '-' } else { ch })
        .collect();
    let digits_only = !cleaned.is_empty()
        && cleaned
            .chars()
            .all(|ch| ch.is_ascii_digit() || ch == '.' || ch == '-');
    match cleaned.parse::<f64>() {
        Ok(value) if digits_only => Shown::Number {
            value: if negative_parens { -value } else { value },
            decimals: cleaned
                .split_once('.')
                .map_or(0, |(_, fraction)| fraction.len()),
        },
        _ => Shown::Text,
    }
}

struct Measured<'a> {
    doc: &'a Document,
    styles: Styles<'a>,
    title: String,
    subtitle: String,
    notes: Vec<String>,
    header_rows: Vec<(Vec<Option<usize>>, Vec<usize>)>,
    body: Vec<BodyRow>,
    column_count: usize,
    group_headings: usize,
    /// Group heading rows or a stub cell that spans rows divide the body.
    grouped: bool,
}

impl Measured<'_> {
    fn header_label(&self, column: usize) -> (String, Option<usize>) {
        self.header_rows
            .iter()
            .rev()
            .find_map(|(columns, cells)| {
                let cell = cells[(*columns.get(column)?)?];
                let label = self.doc.text(cell);
                (!label.is_empty()).then_some((label, Some(cell)))
            })
            .unwrap_or_default()
    }

    fn spanner_labels(&self) -> Vec<String> {
        let mut labels = Vec::new();
        for (_, cells) in &self.header_rows {
            for &cell in cells {
                if self.doc.attr_usize(cell, "colspan") > 1 {
                    let label = self.doc.text(cell);
                    if !label.is_empty() {
                        labels.push(label);
                    }
                }
            }
        }
        labels
    }

    fn data_rows(&self) -> impl Iterator<Item = &BodyRow> {
        self.body.iter().filter(|row| row.role == RowRole::Data)
    }

    fn column_cells(&self, column: usize) -> Vec<&Cell> {
        self.data_rows()
            .filter_map(|row| Some(&row.cells[(*row.columns.get(column)?)?]))
            .collect()
    }

    fn background(&self, row: &BodyRow) -> String {
        let cell = row.cells.iter().find(|cell| !cell.in_stub);
        let own = cell.and_then(|cell| {
            self.styles
                .own(cell.element)
                .get("background-color")
                .cloned()
        });
        let of_row = || {
            let parent = self.doc.elements[row.cells.first()?.element].parent?;
            self.styles.own(parent).get("background-color").cloned()
        };
        let color = own.or_else(of_row).unwrap_or_default().to_ascii_lowercase();
        if matches!(
            color.as_str(),
            "transparent" | "none" | "inherit" | "initial"
        ) {
            String::new()
        } else {
            color.replace(' ', "")
        }
    }

    fn has_vertical_rule(&self, element: usize) -> bool {
        let style = self.styles.own(element);
        ["left", "right"].iter().any(|side| {
            let drawn = style
                .get(&format!("border-{side}-style"))
                .is_some_and(|value| !matches!(value.as_str(), "none" | "hidden" | ""));
            drawn
                && style
                    .get(&format!("border-{side}-width"))
                    .is_none_or(|width| length_px(width) > 0.0)
        })
    }

    fn top_rule_px(&self, element: usize) -> f64 {
        let style = self.styles.own(element);
        let drawn = style
            .get("border-top-style")
            .is_some_and(|value| !matches!(value.as_str(), "none" | "hidden" | ""));
        if drawn {
            style
                .get("border-top-width")
                .map_or(3.0, |width| length_px(width))
        } else {
            0.0
        }
    }

    fn is_bold(&self, element: usize) -> bool {
        self.styles
            .inherited(element, "font-weight")
            .is_some_and(|weight| {
                weight == "bold"
                    || weight == "bolder"
                    || weight.parse::<f64>().is_ok_and(|n| n >= 600.0)
            })
    }

    fn align(&self, element: usize) -> String {
        self.styles.inherited(element, "text-align").map_or_else(
            || "left".to_owned(),
            |align| {
                if align == "end" {
                    "right".to_owned()
                } else {
                    align
                }
            },
        )
    }
}

fn measure(doc: &Document) -> Option<Measured<'_>> {
    let mut tables = Vec::new();
    doc.descendants(0, "table", &mut tables);
    let table = *tables.first()?;
    let styles = Styles {
        doc,
        rules: parse_css(&doc.css),
    };
    let mut rows = Vec::new();
    doc.descendants(table, "tr", &mut rows);
    let section = |row: usize| {
        doc.elements[row]
            .parent
            .map_or("", |parent| doc.elements[parent].tag.as_str())
    };
    let class_text = |class: &str| {
        let mut found = Vec::new();
        for (idx, _) in doc.elements.iter().enumerate().skip(1) {
            if doc.has_class(idx, class) && matches!(doc.elements[idx].tag.as_str(), "td" | "th") {
                found.push(doc.text(idx));
            }
        }
        found
    };
    let mut captions = Vec::new();
    doc.descendants(table, "caption", &mut captions);
    let caption = captions
        .first()
        .map(|&idx| doc.text(idx))
        .unwrap_or_default();
    let title = class_text("gt_title")
        .into_iter()
        .next()
        .filter(|text| !text.is_empty())
        .unwrap_or(caption);
    let subtitle = class_text("gt_subtitle")
        .into_iter()
        .next()
        .unwrap_or_default();

    let (head_rows, body_rows) = split_head_and_body(doc, &rows);
    let mut notes: Vec<String> = rows
        .iter()
        .copied()
        .filter(|&row| section(row) == "tfoot")
        .map(|row| doc.text(row))
        .filter(|text| !text.is_empty())
        .collect();
    if notes.is_empty() {
        notes.extend(class_text("gt_sourcenote"));
        notes.extend(class_text("gt_footnote"));
    }

    let header_rows = lay_out(doc, &head_rows);
    let laid = lay_out(doc, &body_rows);
    let column_count = header_rows
        .iter()
        .chain(&laid)
        .map(|(columns, _)| columns.len())
        .max()
        .unwrap_or(0);
    let body: Vec<BodyRow> = body_rows
        .iter()
        .zip(laid)
        .map(|(&row, (columns, cells))| classify_row(doc, row, columns, cells, column_count))
        .collect();
    let group_headings = body
        .iter()
        .filter(|row| row.role == RowRole::GroupHeading)
        .count();
    let stub_spans = body.iter().any(|row| {
        row.cells
            .iter()
            .any(|cell| cell.in_stub && doc.attr_usize(cell.element, "rowspan") > 1)
    });
    Some(Measured {
        doc,
        styles,
        title,
        subtitle,
        notes,
        header_rows,
        body,
        column_count,
        group_headings,
        grouped: group_headings > 0 || stub_spans,
    })
}

/// The rows of the column headings and the rows of the body. A table with no `thead` takes its
/// leading rows of only `th` cells as column headings.
fn split_head_and_body(doc: &Document, rows: &[usize]) -> (Vec<usize>, Vec<usize>) {
    let section = |row: usize| {
        doc.elements[row]
            .parent
            .map_or("", |parent| doc.elements[parent].tag.as_str())
    };
    let all_header_cells = |row: usize| {
        let mut cells = doc
            .child_elements(row)
            .filter(|&cell| matches!(doc.elements[cell].tag.as_str(), "td" | "th"))
            .peekable();
        cells.peek().is_some() && cells.all(|cell| doc.elements[cell].tag == "th")
    };
    let leading_header_rows = if rows.iter().any(|&row| section(row) == "thead") {
        0
    } else {
        rows.iter()
            .take_while(|&&row| section(row) != "tfoot" && all_header_cells(row))
            .count()
    };
    let mut head = Vec::new();
    let mut body = Vec::new();
    for (at, &row) in rows.iter().enumerate() {
        match section(row) {
            "tfoot" => {}
            "thead" => {
                if !doc.has_class(row, "gt_heading") {
                    head.push(row);
                }
            }
            _ if at < leading_header_rows => head.push(row),
            _ => body.push(row),
        }
    }
    (head, body)
}

fn classify_row(
    doc: &Document,
    row: usize,
    columns: Vec<Option<usize>>,
    cells: Vec<usize>,
    column_count: usize,
) -> BodyRow {
    let cells: Vec<Cell> = cells
        .into_iter()
        .map(|element| Cell {
            element,
            text: doc.text(element),
            in_stub: doc.elements[element].tag == "th",
        })
        .collect();
    let spans_table = cells.len() == 1
        && column_count > 1
        && doc.attr_usize(cells[0].element, "colspan") >= column_count;
    let summary_class = cells.iter().any(|cell| {
        doc.elements[cell.element]
            .classes
            .iter()
            .any(|class| class.contains("summary"))
    });
    let role = if doc.has_class(row, "gt_group_heading_row") || spans_table {
        RowRole::GroupHeading
    } else if summary_class
        || cells
            .first()
            .is_some_and(|cell| TOTAL_LABEL.is_match(&cell.text))
    {
        RowRole::Summary
    } else {
        RowRole::Data
    };
    BodyRow {
        role,
        columns,
        cells,
    }
}

struct Defects(Vec<TableDefect>);

impl Defects {
    fn push(&mut self, kind: Kind, key: impl Into<String>, evidence: impl Into<String>) {
        self.0.push(TableDefect {
            kind,
            key: key.into(),
            evidence: evidence.into(),
        });
    }
}

/// Measures the first table of `html`, or `None` when `html` holds no `<table>`.
pub(super) fn measure_html_table(html: &str) -> Option<HtmlTableReport> {
    let doc = Document::parse(html);
    let table = measure(&doc)?;
    let mut defects = Defects(Vec::new());
    let headers: Vec<String> = (0..table.column_count)
        .map(|column| table.header_label(column).0)
        .collect();
    let data_row_count = table.data_rows().count();
    let grouped = table.grouped;
    check_headings(&table, &headers, &mut defects);
    let borders = check_rules_and_striping(&table, &mut defects);
    let numbers = check_columns(&table, &mut defects);
    check_notes_and_totals(&table, &mut defects);
    if data_row_count > UNGROUPED_HTML_TABLE_ROWS && !grouped {
        defects.push(
            Kind::TableUngroupedRows,
            "html-ungrouped",
            format!(
                "Table has {data_row_count} flat rows with no group heading. Group into clusters of 3 to 7 rows."
            ),
        );
    }

    let summary_rows = table
        .body
        .iter()
        .filter(|row| row.role == RowRole::Summary)
        .count();
    let has_source = table
        .notes
        .iter()
        .chain([&table.title, &table.subtitle])
        .any(|text| text.to_lowercase().contains("source"));
    Some(HtmlTableReport {
        facts: json!({
            "table-structure": {
                "rows": data_row_count,
                "columns": table.column_count,
                "headers": headers,
                "header_rows": table.header_rows.len(),
                "spanners": table.spanner_labels(),
                "grouped": grouped,
                "group_headings": table.group_headings,
                "summary_rows": summary_rows,
                "notes": table.notes,
                "has_source": has_source,
            },
            "table-borders": borders,
            "table-numbers": numbers,
            "text": {"title": table.title, "subtitle": table.subtitle},
        }),
        defects: defects.0,
    })
}

fn check_headings(table: &Measured<'_>, headers: &[String], defects: &mut Defects) {
    let mut seen = BTreeSet::new();
    for label in headers.iter().chain(&table.spanner_labels()) {
        if (is_all_caps(label) || looks_like_identifier(label)) && seen.insert(label.clone()) {
            defects.push(
                Kind::TableRawHeader,
                format!("html-header-{label}"),
                format!("Table header `{label}` is a raw identifier or all-caps label."),
            );
        }
    }
    let stub_labels: Vec<&str> = table
        .data_rows()
        .filter_map(|row| row.cells.first().filter(|cell| cell.in_stub))
        .map(|cell| cell.text.as_str())
        .collect();
    if stub_labels.len() >= 2
        && stub_labels
            .iter()
            .enumerate()
            .all(|(at, label)| label.parse::<usize>() == Ok(at))
    {
        defects.push(
            Kind::TableRawHeader,
            "html-default-index",
            format!(
                "Row labels are the default index 0 to {}. Hide the index or label each row with a name.",
                stub_labels.len() - 1
            ),
        );
    }
    if !table.title.is_empty() && is_all_caps(&table.title) {
        defects.push(
            Kind::AllCapsText,
            "html-caps-title",
            format!("Table title `{}` is written in all capitals.", table.title),
        );
    }
    if table.header_rows.len() == 1 {
        let words: Vec<Vec<String>> = headers
            .iter()
            .map(|label| {
                label
                    .split(|ch: char| ch.is_whitespace() || ch == '_')
                    .filter(|word| !word.is_empty())
                    .map(str::to_lowercase)
                    .collect()
            })
            .collect();
        let mut at = 0;
        while at < words.len() {
            let shared = |pick: fn(&Vec<String>) -> Option<&String>| {
                let word = pick(&words[at])
                    .filter(|word| word.chars().filter(|ch| ch.is_alphanumeric()).count() >= 3)?;
                let run = words[at..]
                    .iter()
                    .take_while(|other| other.len() >= 2 && pick(other) == Some(word))
                    .count();
                (run >= 2).then(|| (word.clone(), run))
            };
            if let Some((word, run)) =
                shared(|label| label.first()).or_else(|| shared(|label| label.last()))
            {
                let labels = headers[at..at + run]
                    .iter()
                    .map(|label| format!("`{label}`"))
                    .collect::<Vec<_>>()
                    .join(", ");
                defects.push(
                    Kind::TableFlattenedHeadingHierarchy,
                    format!("html-flat-heading-{word}"),
                    format!(
                        "Column headers {labels} each repeat `{word}`. Put the shared word in a spanner above them."
                    ),
                );
                at += run;
            } else {
                at += 1;
            }
        }
    }
}

fn check_rules_and_striping(table: &Measured<'_>, defects: &mut Defects) -> Value {
    let header_cells = table
        .header_rows
        .iter()
        .flat_map(|(_, cells)| cells.iter().copied());
    let data_cells = table
        .data_rows()
        .flat_map(|row| row.cells.iter().filter(|cell| !cell.in_stub))
        .map(|cell| cell.element);
    let ruled = header_cells
        .chain(data_cells)
        .filter(|&cell| table.has_vertical_rule(cell))
        .count();
    if ruled > 0 {
        defects.push(
            Kind::TableVerticalRules,
            "html-vertical-rules",
            format!(
                "{ruled} header and data cells draw a left or right border. Remove vertical rules and keep thin horizontal rules only."
            ),
        );
    }
    let backgrounds: Vec<String> = table.data_rows().map(|row| table.background(row)).collect();
    let alternates = backgrounds.len() >= 3
        && backgrounds[0] != backgrounds[1]
        && backgrounds
            .iter()
            .enumerate()
            .all(|(at, color)| *color == backgrounds[at % 2]);
    let striped_class = table.data_rows().any(|row| {
        row.cells
            .iter()
            .any(|cell| table.doc.has_class(cell.element, "gt_striped"))
    });
    let zebra = alternates || striped_class;
    if zebra {
        defects.push(
            Kind::TableZebraStriping,
            "html-zebra",
            "Table rows alternate background fills. Remove zebra striping and use plain rows.",
        );
    }
    let padding_x = table
        .data_rows()
        .flat_map(|row| row.cells.iter().filter(|cell| !cell.in_stub))
        .map(|cell| {
            let style = table.styles.own(cell.element);
            let side = |name: &str| style.get(name).map_or(0.0, |value| length_px(value));
            side("padding-left") + side("padding-right")
        })
        .fold(f64::INFINITY, f64::min);
    if padding_x < MIN_CELL_PADDING_X_PX {
        defects.push(
            Kind::TableCrampedCells,
            "html-cramped-cells",
            format!(
                "Data cells have {padding_x} px of left plus right padding as standalone HTML, so adjacent columns nearly touch. Give each cell at least 4 px on each side."
            ),
        );
    }
    json!({
        "vertical_rule_cells": ruled,
        "zebra": zebra,
        "cell_padding_x": if padding_x.is_finite() { json!(padding_x) } else { Value::Null },
    })
}

/// What one body column shows across the data rows.
struct ColumnShown {
    label: String,
    numbers: Vec<(f64, usize)>,
    missing: usize,
    aligns: BTreeSet<String>,
    header_align: Option<String>,
}

fn check_columns(table: &Measured<'_>, defects: &mut Defects) -> Value {
    let mut numeric_columns = Vec::new();
    let mut first_text: Option<Vec<String>> = None;
    let mut first_numbers: Option<Vec<f64>> = None;
    let data_row_count = table.data_rows().count();
    for column in 0..table.column_count {
        let cells = table.column_cells(column);
        let (label, header_cell) = table.header_label(column);
        let shown: Vec<Shown> = cells.iter().map(|cell| read_shown(&cell.text)).collect();
        let found = ColumnShown {
            label: if label.is_empty() {
                format!("column {column}")
            } else {
                label
            },
            numbers: shown
                .iter()
                .filter_map(|item| match item {
                    Shown::Number { value, decimals } => Some((*value, *decimals)),
                    _ => None,
                })
                .collect(),
            missing: shown
                .iter()
                .filter(|item| **item == Shown::RawMissing)
                .count(),
            aligns: cells.iter().map(|cell| table.align(cell.element)).collect(),
            header_align: header_cell.map(|cell| table.align(cell)),
        };
        let filled = shown.len() - found.missing;
        let is_numeric = !found.numbers.is_empty()
            && found.numbers.len() * 2 >= filled
            && !cells.iter().any(|cell| cell.in_stub);
        if is_numeric {
            if first_numbers.is_none() && found.numbers.len() == data_row_count {
                first_numbers = Some(found.numbers.iter().map(|(value, _)| *value).collect());
            }
            numeric_columns.push(check_numeric_column(&found, defects));
            continue;
        }
        if let Some(header_align) = &found.header_align
            && found.aligns.len() == 1
            && !found.aligns.contains(header_align)
        {
            defects.push(
                Kind::TableNumberAlignment,
                format!("html-header-align-{}", found.label),
                format!(
                    "Table header `{}` is {header_align}-aligned above {}-aligned cells. Align the header with its column.",
                    found.label,
                    found.aligns.iter().next().map_or("", String::as_str)
                ),
            );
        }
        if first_text.is_none()
            && cells.len() == data_row_count
            && shown.iter().all(|item| *item == Shown::Text)
        {
            first_text = Some(cells.iter().map(|cell| cell.text.clone()).collect());
        }
    }
    if !table.grouped
        && let (Some(labels), Some(values)) = (first_text, first_numbers)
        && labels.len() >= 4
        && labels
            .windows(2)
            .all(|pair| pair[0].to_lowercase() <= pair[1].to_lowercase())
        && !values.windows(2).all(|pair| pair[0] >= pair[1])
        && !values.windows(2).all(|pair| pair[0] <= pair[1])
    {
        defects.push(
            Kind::TableAlphabeticalOrder,
            "html-alpha-order",
            "Table rows are ordered alphabetically while numeric values are unsorted. Order rows by content or value.",
        );
    }
    json!({ "numeric_columns": numeric_columns })
}

fn check_numeric_column(column: &ColumnShown, defects: &mut Defects) -> Value {
    let label = &column.label;
    let decimals: BTreeSet<usize> = column.numbers.iter().map(|(_, places)| *places).collect();
    let max_decimals = decimals.iter().copied().max().unwrap_or(0);
    if max_decimals > 4 || (decimals.len() >= 3 && max_decimals >= 2) {
        defects.push(
            Kind::TableUnformattedNumbers,
            format!("html-unfmt-{label}"),
            format!(
                "Numeric column `{label}` shows unformatted or inconsistent decimals (up to {max_decimals} places)."
            ),
        );
    }
    if column.aligns.iter().any(|align| align != "right") {
        defects.push(
            Kind::TableNumberAlignment,
            format!("html-align-{label}"),
            format!("Numeric column `{label}` is not right-aligned."),
        );
    }
    if column
        .header_align
        .as_deref()
        .is_some_and(|align| align != "right")
    {
        defects.push(
            Kind::TableNumberAlignment,
            format!("html-header-align-{label}"),
            format!("Numeric column header `{label}` is not right-aligned to match its cells."),
        );
    }
    let zeros = column
        .numbers
        .iter()
        .filter(|(value, _)| *value == 0.0)
        .count();
    let missing = column.missing;
    if zeros > 0 && missing > 0 {
        defects.push(
            Kind::TableMissingZeroAmbiguity,
            format!("html-missing-zero-{label}"),
            format!(
                "Column `{label}` shows {zeros} zeros beside {missing} empty or raw missing cells such as `nan` or `None`. Mark missing values with one explicit notation."
            ),
        );
    }
    json!({
        "label": label,
        "align": column.aligns,
        "header_align": column.header_align,
        "decimals": decimals,
        "zeros": zeros,
        "missing": missing,
    })
}

fn check_notes_and_totals(table: &Measured<'_>, defects: &mut Defects) {
    if table.title.is_empty() {
        defects.push(
            Kind::TableMissingTitle,
            "html-missing-title",
            "Table has no title or caption. State what the table shows, with its units and scope.",
        );
    }
    let has_source = table
        .notes
        .iter()
        .chain([&table.title, &table.subtitle])
        .any(|text| text.to_lowercase().contains("source"));
    if !has_source {
        defects.push(
            Kind::TableMissingSource,
            "html-missing-source",
            "Table names no data source. Add a source note below the table.",
        );
    }
    let data_rule = table
        .data_rows()
        .filter_map(|row| row.cells.iter().find(|cell| !cell.in_stub))
        .map(|cell| table.top_rule_px(cell.element))
        .fold(0.0, f64::max);
    let data_bold = table
        .data_rows()
        .filter_map(|row| row.cells.iter().find(|cell| !cell.in_stub))
        .any(|cell| table.is_bold(cell.element));
    let data_backgrounds: BTreeSet<String> =
        table.data_rows().map(|row| table.background(row)).collect();
    for row in table.body.iter().filter(|row| row.role == RowRole::Summary) {
        let Some(label) = row.cells.first() else {
            continue;
        };
        let set_apart = row.cells.iter().any(|cell| {
            table.top_rule_px(cell.element) > data_rule
                || table
                    .styles
                    .own(cell.element)
                    .get("border-top-style")
                    .is_some_and(|style| style == "double")
                || (!data_bold && !cell.in_stub && table.is_bold(cell.element))
        }) || !data_backgrounds.contains(&table.background(row));
        if !set_apart {
            defects.push(
                Kind::TableTotalNotSetApart,
                format!("html-total-{}", label.text),
                format!(
                    "Summary row `{}` looks like a data row. Set it apart with a heavier rule above it or bold figures.",
                    label.text
                ),
            );
        }
    }
}
