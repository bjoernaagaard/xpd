//! Writes the static tables and the `.pyi` stubs of `xpd_models` from `models/` and `indexes/`.

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::{env, fs};

use serde::Deserialize;
use serde_json::Value;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

/// Results that are not the shape of a value by themselves.
const RETURN_RULES: [&str; 4] = ["receiver", "concat", "reset", "levels"];
const DTYPES: [&str; 5] = ["bool", "int", "real-float", "float64", "real"];

/// One file of `models/`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Model {
    library: String,
    #[serde(default)]
    classes: BTreeMap<String, String>,
    seed: Option<Seed>,
    #[serde(default)]
    functions: Vec<Functions>,
    #[serde(default)]
    methods: Vec<Members>,
    #[serde(default)]
    attributes: Vec<Members>,
    #[serde(default)]
    arrays: Vec<Arrays>,
    #[serde(default)]
    slots: Vec<Slots>,
    #[serde(default)]
    array_methods: Vec<Arrays>,
    #[serde(default)]
    sets: BTreeMap<String, Vec<String>>,
}

/// Which symbols of the library's index have a shape without being listed.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Seed {
    classes_with_method: Option<String>,
    functions_with_parameter: Option<String>,
    within: Option<String>,
    returns: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Functions {
    returns: String,
    #[serde(default)]
    unless: Vec<String>,
    names: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Members {
    on: Vec<String>,
    returns: String,
    #[serde(default)]
    unless: Vec<String>,
    names: Vec<String>,
}

#[derive(Clone, Deserialize)]
#[serde(untagged)]
enum Ndim {
    Exact(u8),
    Rule(String),
}

#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
struct Transfer {
    #[serde(default = "always")]
    array: String,
    #[serde(default = "never")]
    sequence: String,
    dtype: String,
    #[serde(default)]
    dtype_keyword: bool,
    ndim: Ndim,
    #[serde(default = "never")]
    finite: String,
    slot: Option<u8>,
}

#[derive(Deserialize)]
struct Arrays {
    names: Vec<String>,
    #[serde(flatten)]
    transfer: Transfer,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Slots {
    names: Vec<String>,
    requires_ndim: Option<u8>,
    values: Vec<Transfer>,
}

fn always() -> String {
    "always".to_owned()
}

fn never() -> String {
    "never".to_owned()
}

/// The Rust variant for a word of a model, such as `RealFloat` for `real-float`. A word without a
/// variant stops the build of the generated file.
fn variant(word: &str) -> String {
    word.split('-')
        .map(|part| {
            let (first, rest) = part.split_at(part.len().min(1));
            first.to_uppercase() + rest
        })
        .collect()
}

fn returns(word: &str) -> String {
    if RETURN_RULES.contains(&word) {
        format!("Returns::{}", variant(word))
    } else {
        format!("Returns::Shape(Shape::{})", variant(word))
    }
}

/// The rows of one sorted table, by the key that a lookup compares.
struct Table<K>(BTreeMap<K, String>);

impl<K: Ord + std::fmt::Debug> Table<K> {
    fn new() -> Self {
        Self(BTreeMap::new())
    }

    fn add(&mut self, key: K, row: String) -> Result<()> {
        if let Some(earlier) = self.0.get(&key) {
            return Err(format!("{key:?} is modelled twice: {earlier} and {row}").into());
        }
        self.0.insert(key, row);
        Ok(())
    }

    fn write(&self, out: &mut String, name: &str, row: &str) -> Result<()> {
        writeln!(out, "pub(crate) static {name}: &[{row}] = &[")?;
        for text in self.0.values() {
            writeln!(out, "    {text},")?;
        }
        writeln!(out, "];")?;
        Ok(())
    }
}

fn transfer_row(name: &str, requires_ndim: Option<u8>, transfer: &Transfer) -> String {
    let dtype = if DTYPES.contains(&transfer.dtype.as_str()) {
        format!("Is(Dtype::{})", variant(&transfer.dtype))
    } else {
        variant(&transfer.dtype)
    };
    let ndim = match &transfer.ndim {
        Ndim::Exact(count) => format!("Is({count})"),
        Ndim::Rule(rule) => variant(rule),
    };
    format!(
        "ArrayTransfer {{ name: {name:?}, slot: {:?}, array: Flag::{}, sequence: Flag::{}, dtype: DtypeRule::{dtype}, dtype_keyword: {}, ndim: NdimRule::{ndim}, finite: Flag::{}, requires_ndim: {requires_ndim:?} }}",
        transfer.slot,
        variant(&transfer.array),
        variant(&transfer.sequence),
        transfer.dtype_keyword,
        variant(&transfer.finite),
    )
}

/// The classes and functions of the index at `path` that `seed` gives a shape.
fn seeded(path: &Path, library: &str, seed: &Seed) -> Result<(Vec<String>, Vec<String>)> {
    let index: Value = serde_json::from_str(&fs::read_to_string(path)?)?;
    let within = match &seed.within {
        Some(module) => format!("{library}.{module}."),
        None => format!("{library}."),
    };
    let (mut classes, mut functions) = (Vec::new(), Vec::new());
    for entry in index["entries"].as_array().into_iter().flatten() {
        let Some(name) = entry["name"].as_str().filter(|name| {
            entry["kind"] == "symbol" && name.starts_with(&within) && name.split('.').all(is_name)
        }) else {
            continue;
        };
        let name = name[library.len() + 1..].to_owned();
        let has = |field: &str, wanted: &str| {
            (entry[field].as_array().into_iter().flatten())
                .any(|item| item == wanted || item["name"] == wanted)
        };
        if entry["callable"] == "class" {
            if (seed.classes_with_method.as_deref()).is_some_and(|method| has("members", method)) {
                classes.push(name);
            }
        } else if (seed.functions_with_parameter.as_deref())
            .is_some_and(|parameter| has("parameters", parameter))
        {
            functions.push(name);
        }
    }
    Ok((classes, functions))
}

fn is_name(part: &str) -> bool {
    !part.is_empty() && (part.chars()).all(|sign| sign == '_' || sign.is_alphanumeric())
}

/// The stub modules of one library, by dotted path, each with the lines that it holds.
struct Stubs<'m> {
    model: &'m Model,
    modules: BTreeMap<String, String>,
    /// The first class of each shape, which stands for the shape in a signature.
    named: BTreeMap<&'m str, String>,
}

impl<'m> Stubs<'m> {
    fn new(model: &'m Model) -> Self {
        let mut named = BTreeMap::new();
        for (name, shape) in &model.classes {
            named
                .entry(shape.as_str())
                .or_insert_with(|| format!("{}.{name}", model.library));
        }
        let mut stubs = Self {
            model,
            modules: BTreeMap::new(),
            named,
        };
        stubs.module(&model.library);
        stubs
    }

    /// The text of the module `path`, with the packages around it.
    fn module(&mut self, path: &str) -> &mut String {
        if let Some((package, _)) = path.rsplit_once('.') {
            self.module(package);
        }
        self.modules.entry(path.to_owned()).or_default()
    }

    /// The annotation for what a model says a call returns.
    fn annotation(&self, word: &str) -> String {
        match word {
            "receiver" => "Self".to_owned(),
            "frame-or-series" | "concat" => {
                format!(
                    "{} | {}",
                    self.annotation("frame"),
                    self.annotation("series")
                )
            }
            "reset" => self.annotation("frame"),
            _ => (self.named.get(word)).map_or_else(|| "Any".to_owned(), String::clone),
        }
    }

    fn signature(
        out: &mut String,
        indent: &str,
        name: &str,
        receiver: &str,
        returned: &str,
        unless: &[String],
    ) -> Result<()> {
        if unless.is_empty() || returned == "Any" {
            writeln!(
                out,
                "{indent}def {name}({receiver}*args: Any, **kwargs: Any) -> {returned}: ..."
            )?;
            return Ok(());
        }
        let absent: String = unless
            .iter()
            .map(|keyword| match keyword.as_str() {
                "inplace" => "inplace: Literal[False] = ..., ".to_owned(),
                _ => format!("{keyword}: None = ..., "),
            })
            .collect();
        writeln!(out, "{indent}@overload")?;
        writeln!(
            out,
            "{indent}def {name}({receiver}*args: Any, {absent}**kwargs: Any) -> {returned}: ..."
        )?;
        writeln!(out, "{indent}@overload")?;
        writeln!(
            out,
            "{indent}def {name}({receiver}*args: Any, **kwargs: Any) -> Any: ..."
        )?;
        Ok(())
    }

    fn class(&mut self, path: &str, shape: &str) -> Result<()> {
        let (module, name) = self.split(path);
        let mut text = format!(
            "class {name}:\n    def __init__(self, *args: Any, **kwargs: Any) -> None: ...\n    def __getattr__(self, name: str) -> Any: ...\n    def __getitem__(self, key: Any) -> Any: ...\n    def __setitem__(self, key: Any, value: Any) -> None: ...\n"
        );
        for group in &self.model.methods {
            if !group.on.iter().any(|on| on == shape) {
                continue;
            }
            let returned = self.annotation(&group.returns);
            for method in &group.names {
                Self::signature(
                    &mut text,
                    "    ",
                    method,
                    "self, ",
                    &returned,
                    &group.unless,
                )?;
            }
        }
        for group in &self.model.attributes {
            if !group.on.iter().any(|on| on == shape) {
                continue;
            }
            let returned = match group.returns.as_str() {
                "levels" => "Any".to_owned(),
                word => self.annotation(word),
            };
            for attribute in &group.names {
                writeln!(text, "    {attribute}: {returned}")?;
            }
        }
        self.module(&module).push_str(&text);
        Ok(())
    }

    fn function(&mut self, path: &str, returned: &str, unless: &[String]) -> Result<()> {
        let (module, name) = self.split(path);
        let mut text = String::new();
        Self::signature(&mut text, "", &name, "", returned, unless)?;
        self.module(&module).push_str(&text);
        Ok(())
    }

    /// The module and the name of `path`, which is relative to the library.
    fn split(&self, path: &str) -> (String, String) {
        let library = &self.model.library;
        match path.rsplit_once('.') {
            Some((module, name)) => (format!("{library}.{module}"), name.to_owned()),
            None => (library.clone(), path.to_owned()),
        }
    }

    /// Writes one row for each module, with the imports that its annotations need.
    fn write(&self, out: &mut String) -> Result<()> {
        let imports: BTreeSet<&str> = (self.named.values())
            .filter_map(|path| path.rsplit_once('.'))
            .map(|(module, _)| module)
            .collect();
        for (module, body) in &self.modules {
            let mut text = String::from("from typing import Any, Literal, Self, overload\n");
            for import in &imports {
                writeln!(text, "import {import}")?;
            }
            text.push_str("def __getattr__(name: str) -> Any: ...\n");
            text.push_str(body);
            let path = module.replace('.', "/") + "/__init__.pyi";
            writeln!(out, "    ({path:?}, {text:?}),")?;
        }
        Ok(())
    }
}

/// Every output of the build, filled from one model after another.
struct Output {
    functions: Table<String>,
    classes: Table<String>,
    methods: Table<(String, String, usize)>,
    attributes: Table<(String, String, usize)>,
    array_functions: Table<(String, Option<u8>)>,
    array_methods: Table<String>,
    stubs: String,
    sets: String,
}

/// The shapes in the order that `Shape` derives, which a lookup compares.
const SHAPES: [&str; 9] = [
    "frame",
    "series",
    "frame-or-series",
    "index",
    "grouped",
    "lazy",
    "array",
    "estimator",
    "figure",
];

fn member_rows(
    table: &mut Table<(String, String, usize)>,
    library: &str,
    groups: &[Members],
) -> Result<()> {
    for group in groups {
        for on in &group.on {
            let order = (SHAPES.iter().position(|shape| shape == on))
                .ok_or_else(|| format!("`{on}` is not a shape"))?;
            for name in &group.names {
                table.add(
                    (library.to_owned(), name.clone(), order),
                    format!(
                        "Member {{ library: Library::{}, name: {name:?}, on: Shape::{}, returns: {}, unless: &{:?} }}",
                        variant(library),
                        variant(on),
                        returns(&group.returns),
                        group.unless,
                    ),
                )?;
            }
        }
    }
    Ok(())
}

impl Output {
    fn add(&mut self, mut model: Model, indexes: &Path) -> Result<()> {
        if let Some(seed) = &model.seed {
            let index = indexes.join(format!("{}.json", model.library));
            let (classes, functions) = seeded(&index, &model.library, seed)?;
            for class in classes {
                model.classes.insert(class, seed.returns.clone());
            }
            model.functions.push(Functions {
                returns: seed.returns.clone(),
                unless: Vec::new(),
                names: functions,
            });
        }
        let model = &model;
        let library = &model.library;
        let source = variant(library);
        let mut stubs = Stubs::new(model);
        for (name, shape) in &model.classes {
            let path = format!("{library}.{name}");
            self.classes.add(
                path.clone(),
                format!(
                    "Class {{ name: {path:?}, library: Library::{source}, shape: Shape::{} }}",
                    variant(shape)
                ),
            )?;
            stubs.class(name, shape)?;
        }
        for group in &model.functions {
            for name in &group.names {
                let path = format!("{library}.{name}");
                self.functions.add(
                    path.clone(),
                    format!(
                        "Function {{ name: {path:?}, library: Library::{source}, returns: {}, unless: &{:?} }}",
                        returns(&group.returns),
                        group.unless,
                    ),
                )?;
                let owner = name.rsplit_once('.').map(|(owner, _)| owner);
                if owner.is_none_or(|owner| !model.classes.contains_key(owner)) {
                    stubs.function(name, &stubs.annotation(&group.returns), &group.unless)?;
                }
            }
        }
        member_rows(&mut self.methods, library, &model.methods)?;
        member_rows(&mut self.attributes, library, &model.attributes)?;
        for group in &model.arrays {
            for name in &group.names {
                let path = format!("{library}.{name}");
                self.array_functions.add(
                    (path.clone(), None),
                    transfer_row(&path, None, &group.transfer),
                )?;
                let returned = match group.transfer.array.as_str() {
                    "always" => stubs.annotation("array"),
                    _ => "Any".to_owned(),
                };
                stubs.function(name, &returned, &[])?;
            }
        }
        for group in &model.slots {
            for name in &group.names {
                let path = format!("{library}.{name}");
                for value in &group.values {
                    self.array_functions.add(
                        (path.clone(), value.slot),
                        transfer_row(&path, group.requires_ndim, value),
                    )?;
                }
            }
        }
        for group in &model.array_methods {
            for name in &group.names {
                self.array_methods
                    .add(name.clone(), transfer_row(name, None, &group.transfer))?;
            }
        }
        if stubs.modules.values().any(|body| !body.is_empty()) {
            stubs.write(&mut self.stubs)?;
        }
        writeln!(self.sets, "    pub mod {library} {{")?;
        for (name, members) in &model.sets {
            let mut sorted = members.clone();
            sorted.sort();
            sorted.dedup();
            writeln!(
                self.sets,
                "        pub const {}: &[&str] = &{sorted:?};",
                name.to_uppercase()
            )?;
        }
        writeln!(self.sets, "    }}")?;
        Ok(())
    }

    fn text(&self) -> Result<String> {
        let mut out = String::new();
        self.functions.write(&mut out, "FUNCTIONS", "Function")?;
        self.classes.write(&mut out, "CLASSES", "Class")?;
        self.methods.write(&mut out, "METHODS", "Member")?;
        self.attributes.write(&mut out, "ATTRIBUTES", "Member")?;
        self.array_functions
            .write(&mut out, "ARRAY_FUNCTIONS", "ArrayTransfer")?;
        self.array_methods
            .write(&mut out, "ARRAY_METHODS", "ArrayTransfer")?;
        writeln!(
            out,
            "/// The stub files that ty reads, each with its path below a search path.\npub static STUBS: &[(&str, &str)] = &[\n{}];",
            self.stubs
        )?;
        writeln!(
            out,
            "/// Names that a library's code gives one meaning, sorted.\npub mod sets {{\n{}}}",
            self.sets
        )?;
        Ok(out)
    }
}

fn main() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let (models, indexes) = (root.join("models"), root.join("indexes"));
    println!("cargo::rerun-if-changed={}", models.display());
    let mut files = Vec::new();
    for entry in fs::read_dir(&models)? {
        let path = entry?.path();
        if path
            .extension()
            .is_some_and(|extension| extension == "toml")
        {
            files.push(path);
        }
    }
    files.sort();
    let mut output = Output {
        functions: Table::new(),
        classes: Table::new(),
        methods: Table::new(),
        attributes: Table::new(),
        array_functions: Table::new(),
        array_methods: Table::new(),
        stubs: String::new(),
        sets: String::new(),
    };
    for path in files {
        let model: Model = toml::from_str(&fs::read_to_string(&path)?)
            .map_err(|error| format!("{}: {error}", path.display()))?;
        if model.seed.is_some() {
            let index = indexes.join(format!("{}.json", model.library));
            println!("cargo::rerun-if-changed={}", index.display());
        }
        output
            .add(model, &indexes)
            .map_err(|error| format!("{}: {error}", path.display()))?;
    }
    fs::write(
        PathBuf::from(env::var("OUT_DIR")?).join("tables.rs"),
        output.text()?,
    )?;
    Ok(())
}
