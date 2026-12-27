//! Source-only library discovery, and search by keywords and by meaning.
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use anyhow::{Context, Result, ensure};
use rayon::prelude::{IntoParallelIterator, IntoParallelRefIterator, ParallelIterator};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::category::{Categories, Category, IndexCategories};
use crate::embed::{Model, data_folder};
use crate::pack_names::{TransformerMethods, public_module, transformer_methods};
use crate::python_outline::{self as outline, Callable, ParameterText};
use crate::return_identity::ReturnValues;
use crate::search::{
    DIMENSIONS, TAG_ARRAY, TAG_FALSE, TAG_NULL, TAG_OBJECT, TAG_STRING, TAG_TRUE, VECTORS_HEADER,
    parse_vectors_map, text_hash, tokens,
};
use crate::workflow_role::WorkflowRole;
use crate::{pack, venv};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CallableKind {
    Class,
    Function,
    Ufunc,
    Method,
    Property,
}

impl CallableKind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Class => "class",
            Self::Function => "function",
            Self::Ufunc => "ufunc",
            Self::Method => "method",
            Self::Property => "property",
        }
    }
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Serialize,
    Deserialize,
    JsonSchema,
    clap::ValueEnum,
)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Kind {
    Symbol,
    Rule,
    Recipe,
}

impl Kind {
    /// The kind's group in `Matches`, and the number of results it shows by default.
    fn group(self) -> (usize, usize) {
        match self {
            Self::Symbol => (0, 5),
            Self::Rule => (1, 3),
            Self::Recipe => (2, 3),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Member {
    pub(crate) name: String,
    pub(crate) parameters: Vec<String>,
    /// The parameter list as the source writes it, as in `Entry`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) parameters_written: Vec<String>,
    pub(crate) summary: String,
    /// The member is a property, which is read and not called.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) property: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Entry {
    pub(crate) kind: Kind,
    pub(crate) package: String,
    pub(crate) name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) aliases: Vec<String>,
    /// Defining module path when the symbol is re-exported under a shorter public alias.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) defined_in: Option<String>,
    /// `class` or `function` for a symbol, and `method` or `property` for a member of a class
    /// that `api` was asked for.
    pub(crate) callable: Option<CallableKind>,
    pub(crate) parameters: Vec<String>,
    /// The parameter list as the source writes it: each parameter with its type annotation and
    /// its default, and a `*` or `/` that stands alone between parameters. Empty for a function
    /// that only overloads declare.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) parameters_written: Vec<String>,
    pub(crate) summary: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) keywords: Vec<String>,
    /// The `numpy` and `scipy` functions that a local function's body calls, resolved through its
    /// module's imports, in first-use order without repeats. `xpd index` writes them, and
    /// `find(duplicates)` scores the overlap of two lists as call-sequence clone evidence.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) calls: Vec<String>,
    /// The canonical return expression of a local function, as an S-expression over its
    /// parameters (`$0` is the first). `xpd index` writes it, and `find(duplicates)` tests two
    /// expressions for numeric identity at seeded random points.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) return_expression: Option<String>,
    /// The dataflow shapes of the loop recursions in a local function or the methods of a local
    /// class, such as `backward:t+1:seed[-1]<-[-1]:reduce(last)`. `xpd index` writes them, and
    /// `find(duplicates)` lifts pairs that share one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) recursions: Vec<String>,
    /// Hex-encoded FNV-1a hash of the symbol name and source body, matching `.code.vectors.bin`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) code_hash: Option<String>,
    pub(crate) members: Vec<Member>,
    pub(crate) rules: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) recipe: Option<Recipe>,
    #[serde(
        default,
        skip_deserializing,
        skip_serializing_if = "BTreeSet::is_empty"
    )]
    pub(crate) categories: BTreeSet<Category>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) workflow_role: Option<WorkflowRole>,
    #[serde(default, skip_deserializing, skip_serializing_if = "Option::is_none")]
    pub(crate) installed: Option<bool>,
    #[serde(default, skip_deserializing, skip_serializing_if = "Option::is_none")]
    pub(crate) installed_version: Option<String>,
}

/// The version of an index file. Version 2 records which members of a class are properties, so
/// a member without `property` is a method. Version 1 left that out for every member.
pub(crate) const INDEX_SCHEMA: u32 = 2;

#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Index {
    pub(crate) schema_version: u32,
    pub(crate) package: String,
    pub(crate) version: String,
    pub(crate) entries: Vec<Entry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) recipes: Option<RecipeStats>,
    #[serde(flatten)]
    pub(crate) categories: IndexCategories,
}

/// Worked example or house-style playbook embedded in an index [`Entry`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Recipe {
    pub(crate) title: String,
    pub(crate) symbols: Vec<String>,
    pub(crate) source: String,
    pub(crate) code: Option<String>,
    pub(crate) license: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(crate) attribution: String,
    pub(crate) modified: bool,
    /// What a user asks for when this playbook is the answer. Empty for an example taken from
    /// a library.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) asks: Vec<String>,
    /// The commands to run for a playbook, in order. Empty for an example taken from a library.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) commands: Vec<String>,
}

impl Recipe {
    /// Whether this is one of xpd's own recipes, which state the house style for a kind of
    /// task. `build.rs` reads them from `rules/xpd/playbooks`.
    pub(crate) fn is_playbook(&self) -> bool {
        !self.commands.is_empty()
    }
}

/// Filtering counts recorded while extracting recipes for an [`Index`].
#[derive(Debug, Default, Serialize, Deserialize)]
pub(crate) struct RecipeStats {
    pub(crate) candidates: usize,
    pub(crate) clean: usize,
    pub(crate) fixed: usize,
    pub(crate) dropped: usize,
    pub(crate) capped: usize,
    pub(crate) retained: usize,
}

/// A function or method whose parameters an entry takes. `receiver` says that Python binds its
/// first parameter to the object or the class, so a call does not pass it.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum Definition {
    /// A definition in the source, by the file and the line where it starts.
    Source {
        name: String,
        file: PathBuf,
        line: usize,
        receiver: bool,
    },
    /// A function that Griffe builds, such as the `__init__` of a dataclass, which has no
    /// definition to read. Griffe writes its parameters from the fields of the class.
    Built {
        parameters: Vec<ParameterText>,
        receiver: bool,
    },
}

/// A member as `py/griffe_index.py` writes it, with the definitions whose parameters it takes.
#[derive(Debug, Deserialize)]
struct ResolvedMember {
    name: String,
    definitions: Vec<Definition>,
    summary: String,
    property: bool,
}

/// An entry as `py/griffe_index.py` writes it: Griffe's public name and documentation, and the
/// definitions whose parameters it takes.
#[derive(Debug, Deserialize)]
struct Resolved {
    kind: Kind,
    package: String,
    name: String,
    #[serde(default)]
    aliases: Vec<String>,
    #[serde(default)]
    defined_in: Option<String>,
    callable: Option<CallableKind>,
    definitions: Vec<Definition>,
    summary: String,
    keywords: Vec<String>,
    members: Vec<ResolvedMember>,
    rules: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct ResolvedIndex {
    package: String,
    version: String,
    entries: Vec<Resolved>,
}

/// The functions and methods of each source file that an index reads, outlined once.
#[derive(Debug, Default)]
struct Sources(HashMap<PathBuf, Vec<Callable>>);

/// The parameters of a symbol, by name and as the source writes them.
#[derive(Debug)]
struct Parameters {
    names: Vec<String>,
    written: Vec<String>,
}

impl Sources {
    /// The parameters of `name`: those of each of its definitions, each name once, without the
    /// receiver of a method. Only one definition gives a written list, because several
    /// overloads write a parameter in several ways.
    fn parameters(&mut self, name: &str, definitions: &[Definition]) -> Result<Parameters> {
        let mut parameters: Vec<ParameterText> = Vec::new();
        for definition in definitions {
            let (mut read, receiver) = match definition {
                Definition::Source {
                    name: function,
                    file,
                    line,
                    receiver,
                } => {
                    if !self.0.contains_key(file) {
                        let src = std::fs::read_to_string(file)
                            .with_context(|| format!("cannot read {}", file.display()))?;
                        self.0.insert(file.clone(), outline::python_callables(&src));
                    }
                    let callable = (self.0[file].iter())
                        .find(|c| c.line == *line && c.name == *function)
                        .with_context(|| {
                            format!("{name}: no {function} at {}:{line}", file.display())
                        })?;
                    (callable.parameters.as_slice(), *receiver)
                }
                Definition::Built {
                    parameters,
                    receiver,
                } => (parameters.as_slice(), *receiver),
            };
            if receiver
                && let [first, rest @ ..] = read
                && first.name.is_some()
                && !first.written.starts_with('*')
            {
                read = rest;
                if let [slash, rest @ ..] = read
                    && slash.written == "/"
                {
                    read = rest;
                }
            }
            for parameter in read {
                let known = (parameter.name.as_ref())
                    .is_some_and(|name| parameters.iter().any(|p| p.name.as_ref() == Some(name)));
                if !known {
                    parameters.push(parameter.clone());
                }
            }
        }
        let names = parameters.iter().filter_map(|p| p.name.clone()).collect();
        let written = match definitions {
            [_] => parameters.into_iter().map(|p| p.written).collect(),
            _ => Vec::new(),
        };
        Ok(Parameters { names, written })
    }
}

/// Gets the public API from Griffe without importing the library, and the parameters of each
/// symbol from its source.
pub(crate) fn generate(source: &Path, package: &str, version: &str) -> Result<Index> {
    let native_inventory = include_str!("../indexes/coverage/native-callables.json");
    let output = std::process::Command::new(venv::project_python())
        .arg("-I")
        .arg("-c")
        .arg(include_str!("../py/griffe_index.py"))
        .arg(source)
        .arg(package)
        .arg(version)
        .arg(native_inventory)
        .output()
        .context("could not start Python for Griffe")?;
    ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr).trim()
    );
    let resolved: ResolvedIndex =
        serde_json::from_slice(&output.stdout).context("invalid Griffe index")?;
    let mut sources = Sources::default();
    let mut entries = Vec::with_capacity(resolved.entries.len());
    for entry in resolved.entries {
        let mut members = Vec::with_capacity(entry.members.len());
        for member in entry.members {
            let name = format!("{}.{}", entry.name, member.name);
            let parameters = sources.parameters(&name, &member.definitions)?;
            members.push(Member {
                parameters: parameters.names,
                parameters_written: parameters.written,
                name: member.name,
                summary: member.summary,
                property: member.property,
            });
        }
        let parameters = sources.parameters(&entry.name, &entry.definitions)?;
        entries.push(Entry {
            parameters: parameters.names,
            parameters_written: parameters.written,
            kind: entry.kind,
            package: entry.package,
            name: entry.name,
            aliases: entry.aliases,
            defined_in: entry.defined_in,
            callable: entry.callable,
            summary: entry.summary,
            keywords: entry.keywords,
            members,
            rules: entry.rules,
            recipe: None,
            categories: BTreeSet::new(),
            workflow_role: None,
            installed: None,
            installed_version: None,
            calls: Vec::new(),
            return_expression: None,
            recursions: Vec::new(),
            code_hash: None,
        });
    }
    let mut index = Index {
        schema_version: INDEX_SCHEMA,
        package: resolved.package,
        version: resolved.version,
        entries,
        recipes: None,
        categories: IndexCategories::default(),
    };
    ensure!(!index.entries.is_empty(), "Griffe found no public symbols");
    attach_rules(&mut index.entries, &[package])?;
    Ok(index)
}

impl Index {
    pub(crate) fn classify(&mut self, categories: &Categories) {
        self.categories.default_category = categories.default_for(&self.package);
        for entry in self
            .entries
            .iter()
            .filter(|entry| entry.kind == Kind::Symbol)
        {
            let module = entry.module();
            self.categories
                .module_categories
                .entry(module.to_owned())
                .or_insert_with(|| categories.module(&self.package, module));
            if categories
                .exact_category(&self.package, &entry.name)
                .is_some()
            {
                self.categories.module_categories.insert(
                    entry.name.clone(),
                    categories.module(&self.package, &entry.name),
                );
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EmbedMode {
    Auto,
    KeywordsOnly,
}

/// Default Matryoshka dimension for sidecar code-retrieval vectors.
pub(crate) const CODE_DIMENSIONS: usize = 256;

#[derive(Debug)]
struct LibraryLayer {
    package: String,
    entries: Vec<Entry>,
    categories: IndexCategories,
    vectors: Vec<[u8; DIMENSIONS]>,
    code_dims: usize,
    code_vectors: Vec<Vec<u8>>,
}

impl LibraryLayer {
    fn from_index(
        index: Index,
        vectors: Vec<[u8; DIMENSIONS]>,
        code_dims: usize,
        code_vectors: Vec<Vec<u8>>,
    ) -> Self {
        Self {
            package: index.package,
            entries: index.entries,
            categories: index.categories,
            vectors,
            code_dims,
            code_vectors,
        }
    }
}

/// Returns the companion `.vectors.bin` path beside a sidecar `.json` index file.
pub(crate) fn sidecar_vectors_path(index_path: &Path) -> PathBuf {
    index_path.with_extension("vectors.bin")
}

/// Returns the companion `.code.vectors.bin` path beside a sidecar `.json` index file.
pub(crate) fn sidecar_code_vectors_path(index_path: &Path) -> PathBuf {
    index_path.with_extension("code.vectors.bin")
}

/// Formats the FNV-1a hash of a symbol's name and source body for sidecar `.json` entries.
pub(crate) fn code_hash(name: &str, source: &str) -> String {
    format!("{:016x}", text_hash(name, source))
}

fn code_hash_matches(expected: Option<&str>, stored_hash: u64) -> bool {
    expected.is_none_or(|hex| u64::from_str_radix(hex, 16).is_ok_and(|hash| stored_hash == hash))
}

fn code_vectors_header(dims: usize) -> String {
    format!("xpd code vectors {dims} v1\n")
}

type CodeVectorsTable<'a> = (usize, BTreeMap<&'a str, (u64, &'a [u8])>);

fn parse_code_vectors_map<'a>(bytes: &'a [u8], label: &str) -> Result<CodeVectorsTable<'a>> {
    let nl = bytes
        .iter()
        .position(|&b| b == b'\n')
        .with_context(|| format!("{label} has no code-vectors header line"))?;
    let header = std::str::from_utf8(&bytes[..nl])
        .with_context(|| format!("{label} header is not UTF-8"))?;
    let dims_str = header
        .strip_prefix("xpd code vectors ")
        .and_then(|rest| rest.strip_suffix(" v1"))
        .with_context(|| format!("{label} has unrecognized header {header:?}"))?;
    let dims: usize = dims_str
        .parse()
        .with_context(|| format!("{label} has invalid dimension {dims_str:?}"))?;
    ensure!(
        matches!(dims, 128 | 256 | 512 | 768),
        "{label} has unsupported Matryoshka dimension {dims}"
    );
    let mut rest = &bytes[nl + 1..];
    let mut found = BTreeMap::new();
    while let Some((length, tail)) = rest.split_first_chunk::<2>() {
        let (name, tail) = tail
            .split_at_checked(usize::from(u16::from_le_bytes(*length)))
            .with_context(|| format!("{label} ends inside a name"))?;
        let (hash, tail) = tail
            .split_first_chunk::<8>()
            .with_context(|| format!("{label} ends inside a text hash"))?;
        let (vector, tail) = tail
            .split_at_checked(dims)
            .with_context(|| format!("{label} ends inside a code vector"))?;
        found.insert(
            std::str::from_utf8(name)?,
            (u64::from_le_bytes(*hash), vector),
        );
        rest = tail;
    }
    ensure!(rest.is_empty(), "{label} ends inside a name length");
    Ok((dims, found))
}

fn read_sidecar_code_vectors(
    index_path: &Path,
    entries: &[Entry],
) -> Result<(usize, Vec<Vec<u8>>)> {
    let mut aligned = vec![Vec::new(); entries.len()];
    let vectors_path = sidecar_code_vectors_path(index_path);
    if !vectors_path.is_file() {
        return Ok((0, aligned));
    }
    let bytes = std::fs::read(&vectors_path).with_context(|| {
        format!(
            "cannot read sidecar code vectors {}",
            vectors_path.display()
        )
    })?;
    let label = vectors_path.display().to_string();
    let (dims, map) = parse_code_vectors_map(&bytes, &label)?;
    for (entry, slot) in entries.iter().zip(&mut aligned) {
        if let Some((stored_hash, vector)) = map.get(entry.name.as_str())
            && code_hash_matches(entry.code_hash.as_deref(), *stored_hash)
        {
            *slot = (*vector).to_vec();
        }
    }
    Ok((dims, aligned))
}

fn cached_vector<'a>(
    existing: &BTreeMap<&str, (u64, &'a [u8])>,
    name: &str,
    hash: u64,
) -> Option<&'a [u8]> {
    let &(stored_hash, vector) = existing.get(name)?;
    (stored_hash == hash && vector.iter().any(|&v| v != 0)).then_some(vector)
}

fn push_vector_record(data: &mut Vec<u8>, name: &str, hash: u64, vector: &[u8]) -> Result<()> {
    data.extend(u16::try_from(name.len())?.to_le_bytes());
    data.extend(name.as_bytes());
    data.extend(hash.to_le_bytes());
    data.extend(vector);
    Ok(())
}

/// Removes stale entries from an existing `.code.vectors.bin` table when reindexing without
/// `--write-vectors`, preserving still-current cached vectors and deleting the file when none
/// remain.
pub(crate) fn prune_sidecar_code_vectors(
    sources: &BTreeMap<String, String>,
    output_path: &Path,
) -> Result<()> {
    if !output_path.is_file() {
        return Ok(());
    }
    let bytes = std::fs::read(output_path)
        .with_context(|| format!("cannot read {}", output_path.display()))?;
    let label = output_path.display().to_string();
    let Ok((dims, existing)) = parse_code_vectors_map(&bytes, &label) else {
        return Ok(());
    };
    let mut kept = 0_usize;
    let mut data = code_vectors_header(dims).into_bytes();
    for (name, source) in sources {
        let hash = text_hash(name, source);
        if let Some(vector) = cached_vector(&existing, name, hash) {
            push_vector_record(&mut data, name, hash, vector)?;
            kept += 1;
        }
    }
    if kept == existing.len() {
        return Ok(());
    }
    if kept == 0 {
        std::fs::remove_file(output_path)
            .with_context(|| format!("cannot remove stale {}", output_path.display()))
    } else {
        std::fs::write(output_path, data)
            .with_context(|| format!("cannot write {}", output_path.display()))
    }
}

/// Reads companion sidecar vectors aligned to `entries` by name and text hash, or all zeros when absent.
fn read_sidecar_vectors(index_path: &Path, entries: &[Entry]) -> Result<Vec<[u8; DIMENSIONS]>> {
    let mut aligned = vec![[0_u8; DIMENSIONS]; entries.len()];
    let vectors_path = sidecar_vectors_path(index_path);
    if !vectors_path.is_file() {
        return Ok(aligned);
    }
    let bytes = std::fs::read(&vectors_path)
        .with_context(|| format!("cannot read sidecar vectors {}", vectors_path.display()))?;
    let label = vectors_path.display().to_string();
    let map = parse_vectors_map(&bytes, &label)?;
    for (entry, slot) in entries.iter().zip(&mut aligned) {
        if let Some((hash, vector)) = map.get(entry.name.as_str())
            && *hash == text_hash(&entry.name, &entry.summary)
        {
            *slot = **vector;
        }
    }
    Ok(aligned)
}

#[derive(Debug)]
pub(crate) struct Library {
    include_bundled: bool,
    layers: Vec<LibraryLayer>,
    embed_mode: EmbedMode,
    /// Loaded on the first search, so `api` never loads it. `None` inside when it is absent.
    model: OnceLock<Option<Model>>,
}

impl Library {
    /// The same library, searched by keywords only.
    pub(crate) fn keywords_only(self) -> Self {
        let model = OnceLock::new();
        let _ = model.set(None);
        Self {
            embed_mode: EmbedMode::KeywordsOnly,
            model,
            ..self
        }
    }

    /// The embedding model, respecting the configured embedding mode.
    pub(crate) fn model(&self) -> Option<&Model> {
        match self.embed_mode {
            EmbedMode::KeywordsOnly => None,
            EmbedMode::Auto => self.model.get_or_init(Model::open).as_ref(),
        }
    }

    fn shadowed_packages(&self) -> BTreeSet<&str> {
        self.layers
            .iter()
            .filter(|layer| layer.entries.iter().any(|entry| entry.kind == Kind::Symbol))
            .map(|layer| layer.package.as_str())
            .collect()
    }

    fn layer_for_package(&self, package: &str) -> Option<&LibraryLayer> {
        self.layers
            .iter()
            .rev()
            .find(|layer| layer.package == package)
    }
}

impl Library {
    fn portable_policy(&self, categories: &Categories, package: &str) -> Option<&IndexCategories> {
        if categories.has_policy(package) {
            return None;
        }
        self.layer_for_package(package)
            .map(|layer| &layer.categories)
    }

    fn module_category(&self, categories: &Categories, package: &str, module: &str) -> Category {
        if let Some(policy) = self.portable_policy(categories, package) {
            return policy.module_categories.get(module).map_or_else(
                || policy.default_category.unwrap_or_default(),
                |row| row.category,
            );
        }
        categories.module(package, module).category
    }

    fn package_default(&self, categories: &Categories, package: &str) -> Category {
        self.portable_policy(categories, package)
            .and_then(|policy| policy.default_category)
            .or_else(|| categories.default_for(package))
            .unwrap_or_default()
    }

    fn symbol_category(
        &self,
        categories: &Categories,
        package: &str,
        name: &str,
    ) -> Option<Category> {
        if let Some(policy) = self.portable_policy(categories, package) {
            return policy.module_categories.get(name).map(|row| row.category);
        }
        categories.exact_category(package, name)
    }

    pub(crate) fn entry_categories(
        &self,
        categories: &Categories,
        entry: &Entry,
    ) -> BTreeSet<Category> {
        match entry.kind {
            Kind::Symbol => self.symbol_categories(categories, entry).collect(),
            Kind::Rule => {
                if let Some(layer) = self.layer_for_package(&entry.package)
                    && !records()
                        .iter()
                        .any(|record| record.kind == Kind::Rule && record.name == entry.name)
                {
                    let mut linked = layer
                        .entries
                        .iter()
                        .filter(|symbol| {
                            symbol.kind == Kind::Symbol && symbol.rules.contains(&entry.name)
                        })
                        .flat_map(|symbol| self.symbol_categories(categories, symbol))
                        .collect::<BTreeSet<_>>();
                    if linked.is_empty() {
                        linked.insert(self.package_default(categories, &entry.package));
                    }
                    linked
                } else {
                    categories.bundled_rule(&entry.package, &entry.name)
                }
            }
            Kind::Recipe => {
                let mut found = BTreeSet::new();
                if let Some(recipe) = &entry.recipe {
                    for name in &recipe.symbols {
                        if let Ok(Some(symbol)) = api(self, name)
                            && symbol.kind == Kind::Symbol
                        {
                            found.extend(self.symbol_categories(categories, &symbol));
                        }
                    }
                    if recipe.is_playbook() {
                        for id in &entry.rules {
                            if let Some((package, _)) = id.split_once('/') {
                                found.extend(categories.bundled_rule(package, id));
                            }
                        }
                    }
                }
                if found.is_empty() {
                    found.insert(self.package_default(categories, &entry.package));
                }
                found
            }
        }
    }

    fn symbol_categories(
        &self,
        categories: &Categories,
        entry: &Entry,
    ) -> impl Iterator<Item = Category> {
        let owner = if matches!(
            entry.callable,
            Some(CallableKind::Method | CallableKind::Property)
        ) {
            entry.name.rsplit_once('.').map(|(class, _)| class)
        } else {
            None
        };
        let transformer = owner.map_or_else(
            || entry.transformer(),
            |class| {
                api(self, class)
                    .ok()
                    .flatten()
                    .map_or(TransformerMethods::Absent, |owner| owner.transformer())
            },
        );
        self.module_category(categories, &entry.package, entry.module())
            .with_transformer(
                transformer,
                self.symbol_category(categories, &entry.package, owner.unwrap_or(&entry.name)),
            )
    }
}

pub(crate) fn read_index_file(path: &Path) -> Result<Index> {
    let raw = std::fs::read_to_string(path)
        .with_context(|| format!("cannot read index {}", path.display()))?;
    let index: Index = serde_json::from_str(&raw)
        .with_context(|| format!("cannot parse index {}", path.display()))?;
    validate_index(&index, &path.display().to_string())?;
    Ok(index)
}

fn validate_index(index: &Index, label: &str) -> Result<()> {
    ensure!(
        index.schema_version == INDEX_SCHEMA,
        "{label} has index schema {}, and this xpd reads schema {INDEX_SCHEMA}. Build the index again with cargo xtask index.",
        index.schema_version
    );
    for entry in &index.entries {
        let valid_callable = match entry.kind {
            Kind::Symbol => entry.callable.is_some(),
            Kind::Rule | Kind::Recipe => entry.callable.is_none(),
        };
        ensure!(
            valid_callable,
            "{label}: entry {} has invalid callable {:?} for kind {:?}",
            entry.name,
            entry.callable,
            entry.kind
        );
    }
    Ok(())
}

/// Load a candidate index without bundled symbols or semantic ranking.
pub(crate) fn coverage_layer(candidate: &Index) -> Library {
    let vector_count = candidate.entries.len();
    Library {
        include_bundled: false,
        layers: vec![LibraryLayer {
            package: candidate.package.clone(),
            entries: candidate.entries.clone(),
            categories: candidate.categories.clone(),
            vectors: vec![[0_u8; DIMENSIONS]; vector_count],
            code_dims: 0,
            code_vectors: vec![Vec::new(); vector_count],
        }],
        embed_mode: EmbedMode::KeywordsOnly,
        model: {
            let cell = OnceLock::new();
            let _ = cell.set(None);
            cell
        },
    }
}

/// Expands explicit index files and directories into a deterministic ordered list of `.json` files.
pub(crate) fn expand_index_paths(paths: &[PathBuf]) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for path in paths {
        if path.is_dir() {
            let mut dir_files = Vec::new();
            for entry in std::fs::read_dir(path)
                .with_context(|| format!("cannot read index directory {}", path.display()))?
            {
                let child = entry?.path();
                if child.is_file() && child.extension().is_some_and(|ext| ext == "json") {
                    dir_files.push(child);
                }
            }
            dir_files.sort();
            files.extend(dir_files);
        } else {
            files.push(path.clone());
        }
    }
    Ok(files)
}

/// Discovers installed sidecar index files or directories from nearest `.xpd/indexes`,
/// `$XDG_DATA_HOME/xpd/indexes.d`, and `XPD_EXTRA_INDEXES` unless `XPD_NO_EXTRA_INDEXES` is set.
pub(crate) fn discover_sidecar_paths() -> Vec<PathBuf> {
    let cwd = std::env::current_dir().ok();
    discover_sidecar_paths_from(cwd.as_deref(), crate::project::boundary().as_deref())
}

fn discover_sidecar_paths_from(start: Option<&Path>, bound: Option<&Path>) -> Vec<PathBuf> {
    if std::env::var_os("XPD_NO_EXTRA_INDEXES")
        .is_some_and(|value| !value.is_empty() && value != "0")
    {
        return Vec::new();
    }
    let mut paths = Vec::new();
    if let Some(cwd) = start {
        for dir in cwd
            .ancestors()
            .take_while(|dir| bound.is_none_or(|root| dir.starts_with(root)))
        {
            let local_dir = dir.join(".xpd").join("indexes");
            if local_dir.is_dir() && !paths.contains(&local_dir) {
                paths.push(local_dir);
            }
        }
    }
    if let Ok(data) = data_folder() {
        let dir = data.join("indexes.d");
        if dir.is_dir() && !paths.contains(&dir) {
            paths.push(dir);
        }
    }
    if let Some(raw) = std::env::var_os("XPD_EXTRA_INDEXES") {
        for path in std::env::split_paths(&raw) {
            if !path.as_os_str().is_empty()
                && (path.is_file() || path.is_dir())
                && !paths.contains(&path)
            {
                paths.push(path);
            }
        }
    }
    paths
}

/// Loads bundled records, auto-discovered sidecar indexes, and explicit `--index` layers.
pub(crate) fn load_with_discovered(extras: &[PathBuf]) -> Result<Library> {
    let mut combined = discover_sidecar_paths();
    combined.extend_from_slice(extras);
    load(&combined)
}

/// Loads bundled records and sidecar indexes discovered relative to `root`.
pub(crate) fn load_with_discovered_at(root: &Path, extras: &[PathBuf]) -> Result<Library> {
    let mut combined = discover_sidecar_paths_from(Some(root), Some(root));
    combined.extend_from_slice(extras);
    load(&combined)
}

pub(crate) fn load(extras: &[PathBuf]) -> Result<Library> {
    let mut layers = Vec::new();
    for path in expand_index_paths(extras)? {
        let index = read_index_file(&path)?;
        let vectors = read_sidecar_vectors(&path, &index.entries)?;
        let (code_dims, code_vectors) = read_sidecar_code_vectors(&path, &index.entries)?;
        layers.push(LibraryLayer::from_index(
            index,
            vectors,
            code_dims,
            code_vectors,
        ));
    }
    Ok(Library {
        include_bundled: true,
        layers,
        embed_mode: EmbedMode::Auto,
        model: OnceLock::new(),
    })
}

impl Entry {
    fn transformer(&self) -> TransformerMethods {
        if self.callable != Some(CallableKind::Class) {
            return TransformerMethods::Absent;
        }
        transformer_methods(
            self.members
                .iter()
                .filter(|member| !member.property)
                .map(|member| member.name.as_str()),
        )
    }

    fn module(&self) -> &str {
        let owner = if matches!(
            self.callable,
            Some(CallableKind::Method | CallableKind::Property)
        ) {
            self.name
                .rsplit_once('.')
                .map_or(self.name.as_str(), |(class, _)| class)
        } else {
            &self.name
        };
        public_module(&self.package, owner)
    }

    /// Whether this is one of xpd's own recipes, which state the house style for a kind of
    /// task.
    pub(crate) fn is_playbook(&self) -> bool {
        (self.recipe.as_ref()).is_some_and(Recipe::is_playbook)
    }

    /// The method or property `name` of this class, as an entry of its own.
    fn member(self, name: &str) -> Option<Self> {
        let member = self.members.into_iter().find(|m| m.name == name)?;
        let callable = if member.property {
            CallableKind::Property
        } else {
            CallableKind::Method
        };
        Some(Self {
            kind: Kind::Symbol,
            package: self.package,
            name: format!("{}.{}", self.name, member.name),
            aliases: Vec::new(),
            defined_in: self.defined_in,
            callable: Some(callable),
            parameters: member.parameters,
            parameters_written: member.parameters_written,
            summary: member.summary,
            keywords: Vec::new(),
            members: Vec::new(),
            rules: Vec::new(),
            recipe: None,
            categories: BTreeSet::new(),
            workflow_role: None,
            installed: None,
            installed_version: None,
            calls: Vec::new(),
            return_expression: None,
            recursions: Vec::new(),
            code_hash: None,
        })
    }
}

struct RecordIndex {
    by_name: HashMap<&'static str, Vec<usize>>,
    by_alias: HashMap<&'static str, Vec<usize>>,
    symbols_by_package: HashMap<&'static str, Vec<usize>>,
}

static RECORD_INDEX: OnceLock<RecordIndex> = OnceLock::new();

fn record_index() -> &'static RecordIndex {
    RECORD_INDEX.get_or_init(|| {
        let all = records();
        let mut by_name: HashMap<&'static str, Vec<usize>> = HashMap::with_capacity(all.len());
        let mut by_alias: HashMap<&'static str, Vec<usize>> = HashMap::new();
        let mut symbols_by_package: HashMap<&'static str, Vec<usize>> = HashMap::new();
        for (idx, record) in all.iter().enumerate() {
            by_name.entry(record.name).or_default().push(idx);
            for &alias in &record.aliases {
                by_alias.entry(alias).or_default().push(idx);
            }
            if record.kind == Kind::Symbol {
                symbols_by_package
                    .entry(record.package)
                    .or_default()
                    .push(idx);
            }
        }
        RecordIndex {
            by_name,
            by_alias,
            symbols_by_package,
        }
    })
}

/// The entry named `name`, or else the member that `name` names as `Class.member`.
pub(crate) fn api(library: &Library, name: &str) -> Result<Option<Entry>> {
    let shadowed = library.shadowed_packages();
    let idx = record_index();
    let entry = |name: &str| -> Result<Option<Entry>> {
        for layer in library.layers.iter().rev() {
            if let Some(found) = layer
                .entries
                .iter()
                .find(|entry| entry.name == name)
                .or_else(|| {
                    layer
                        .entries
                        .iter()
                        .find(|entry| entry.aliases.iter().any(|alias| alias == name))
                })
            {
                return Ok(Some(found.clone()));
            }
        }
        if !library.include_bundled {
            return Ok(None);
        }
        let all = records();
        idx.by_name
            .get(name)
            .and_then(|indices| {
                indices
                    .iter()
                    .map(|&i| &all[i])
                    .find(|record| record.kind == Kind::Rule || !shadowed.contains(record.package))
            })
            .or_else(|| {
                idx.by_alias.get(name).and_then(|indices| {
                    indices
                        .iter()
                        .map(|&i| &all[i])
                        .find(|record| !shadowed.contains(record.package))
                })
            })
            .map(|record| record.entry().context("embedded entry"))
            .transpose()
    };
    if let Some(found) = entry(name)? {
        return Ok(Some(found));
    }
    let Some((class, member)) = name.rsplit_once('.') else {
        return Ok(None);
    };
    Ok(entry(class)?.and_then(|class| class.member(member)))
}

/// A method of a class of the index: the name of the class with its package, and the
/// parameters of the method as the source writes them.
pub(crate) type Method = (String, Vec<String>);

/// The methods of the classes of `packages`, by the name of the method.
///
/// The first classes appear in default-argument findings, so parallel decoding
/// keeps the package and record order when grouping methods.
pub(crate) fn methods(
    library: &Library,
    packages: &BTreeSet<String>,
) -> Result<HashMap<String, Vec<Method>>> {
    let mut methods: HashMap<String, Vec<Method>> = HashMap::new();
    let shadowed = library.shadowed_packages();
    for layer in &library.layers {
        if packages.contains(&layer.package) {
            for class in layer
                .entries
                .iter()
                .filter(|entry| entry.kind == Kind::Symbol)
            {
                for member in class.members.iter().filter(|member| !member.property) {
                    let method = (class.name.clone(), member.parameters_written.clone());
                    methods.entry(member.name.clone()).or_default().push(method);
                }
            }
        }
    }
    if library.include_bundled {
        let all = records();
        let by_package = &record_index().symbols_by_package;
        let indices: Vec<_> = packages
            .iter()
            .filter(|pkg| !shadowed.contains(pkg.as_str()))
            .filter_map(|pkg| by_package.get(pkg.as_str()))
            .flatten()
            .copied()
            .collect();
        let classes: Vec<_> = indices
            .into_par_iter()
            .map(|i| all[i].methods())
            .collect::<Result<_>>()?;
        for (name, method) in classes.into_iter().flatten() {
            methods.entry(name.to_owned()).or_default().push(method);
        }
    }
    Ok(methods)
}

#[derive(Debug)]
struct Stored {
    name: &'static str,
    aliases: Vec<&'static str>,
    package: &'static str,
    kind: Kind,
    summary: &'static str,
    transformer: TransformerMethods,
    workflow_role: Option<WorkflowRole>,
    /// The hash of the name and the summary, which build.rs computes.
    text: u64,
    start: u32,
    len: u32,
}
static DATA: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/entries.bin"));
static STRINGS_BIN: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/strings.bin"));
static RECORDS_BIN: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/records.bin"));

fn read_u16_le(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes(
        bytes[offset..offset + 2]
            .try_into()
            .expect("build writes u16 values"),
    )
}

fn read_u32_le(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(
        bytes[offset..offset + 4]
            .try_into()
            .expect("build writes u32 values"),
    )
}

fn read_u64_le(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(
        bytes[offset..offset + 8]
            .try_into()
            .expect("build writes u64 values"),
    )
}

fn interned_string(id: usize) -> &'static str {
    let count = usize::try_from(read_u32_le(STRINGS_BIN, 0)).expect("string count fits usize");
    let data_start = 4 + (count + 1) * 4;
    let start = data_start
        + usize::try_from(read_u32_le(STRINGS_BIN, 4 + id * 4)).expect("offset fits usize");
    let end = data_start
        + usize::try_from(read_u32_le(STRINGS_BIN, 4 + (id + 1) * 4)).expect("offset fits usize");
    std::str::from_utf8(&STRINGS_BIN[start..end]).expect("build writes UTF-8 strings")
}

fn records() -> &'static [Stored] {
    static CACHE: OnceLock<Vec<Stored>> = OnceLock::new();
    CACHE.get_or_init(|| {
        let count = usize::try_from(read_u32_le(RECORDS_BIN, 0)).expect("record count fits usize");
        let mut out = Vec::with_capacity(count);
        let mut cursor = 4;
        for _ in 0..count {
            let name = interned_string(
                usize::try_from(read_u32_le(RECORDS_BIN, cursor)).expect("name id fits usize"),
            );
            let package = interned_string(
                usize::try_from(read_u32_le(RECORDS_BIN, cursor + 4))
                    .expect("package id fits usize"),
            );
            let summary = interned_string(
                usize::try_from(read_u32_le(RECORDS_BIN, cursor + 8))
                    .expect("summary id fits usize"),
            );
            let kind = match RECORDS_BIN[cursor + 12] {
                1 => Kind::Rule,
                2 => Kind::Recipe,
                _ => Kind::Symbol,
            };
            let transformer = if RECORDS_BIN[cursor + 13] == 1 {
                TransformerMethods::Present
            } else {
                TransformerMethods::Absent
            };
            let role_byte = RECORDS_BIN[cursor + 14];
            let workflow_role = if role_byte == 0 {
                None
            } else {
                Some(WorkflowRole::ALL[usize::from(role_byte - 1)])
            };
            let alias_count = usize::from(read_u16_le(RECORDS_BIN, cursor + 15));
            cursor += 17;
            let mut aliases = Vec::with_capacity(alias_count);
            for _ in 0..alias_count {
                let alias_id =
                    usize::try_from(read_u32_le(RECORDS_BIN, cursor)).expect("alias id fits usize");
                cursor += 4;
                aliases.push(interned_string(alias_id));
            }
            let text = read_u64_le(RECORDS_BIN, cursor);
            let start = read_u32_le(RECORDS_BIN, cursor + 8);
            let len = read_u32_le(RECORDS_BIN, cursor + 12);
            cursor += 16;
            out.push(Stored {
                name,
                aliases,
                package,
                kind,
                summary,
                transformer,
                workflow_role,
                text,
                start,
                len,
            });
        }
        out
    })
}

impl Stored {
    /// Whether the record is one of xpd's own recipes. build.rs gives no other record the
    /// kind and the package of a playbook.
    fn is_playbook(&self) -> bool {
        self.kind == Kind::Recipe && self.package == "xpd"
    }

    fn entry(&self) -> Result<Entry, serde_json::Error> {
        serde_json::from_value(decode(&mut self.data()))
    }
}

fn integer(data: &mut &[u8]) -> usize {
    let (bytes, rest) = data.split_at(2);
    *data = rest;
    usize::from(u16::from_le_bytes(
        bytes.try_into().expect("build writes u16 lengths"),
    ))
}

fn string_id(data: &mut &[u8]) -> usize {
    let (bytes, rest) = data.split_at(4);
    *data = rest;
    usize::try_from(u32::from_le_bytes(
        bytes.try_into().expect("build writes u32 string IDs"),
    ))
    .expect("string ID fits usize")
}

fn decode(data: &mut &[u8]) -> serde_json::Value {
    use serde_json::Value;
    match take_tag(data) {
        TAG_NULL => Value::Null,
        TAG_FALSE => Value::Bool(false),
        TAG_TRUE => Value::Bool(true),
        TAG_STRING => Value::String(interned_string(string_id(data)).to_owned()),
        TAG_ARRAY => Value::Array((0..integer(data)).map(|_| decode(data)).collect()),
        TAG_OBJECT => Value::Object(
            (0..integer(data))
                .map(|_| {
                    let key = interned_string(string_id(data)).to_owned();
                    (key, decode(data))
                })
                .collect(),
        ),
        _ => unreachable!("build writes validated entry tags"),
    }
}

static POSTINGS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/postings.bin"));
static SEARCH_BIN: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/search.bin"));
/// `DIMENSIONS` signed bytes for each of `records()`, all zero for a record that has no vector
/// of its current text.
static VECTORS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/vectors.bin"));

fn lookup_postings(word: &str) -> Option<(usize, usize)> {
    let count = usize::try_from(read_u32_le(SEARCH_BIN, 0)).expect("search count fits usize");
    let words_base = 4 + count * 16;
    let mut lo = 0;
    let mut hi = count;
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let slot = 4 + mid * 16;
        let w_start = words_base
            + usize::try_from(read_u32_le(SEARCH_BIN, slot)).expect("word offset fits usize");
        let w_len =
            usize::try_from(read_u32_le(SEARCH_BIN, slot + 4)).expect("word len fits usize");
        let candidate = std::str::from_utf8(&SEARCH_BIN[w_start..w_start + w_len])
            .expect("build writes UTF-8 search terms");
        match candidate.cmp(word) {
            std::cmp::Ordering::Less => lo = mid + 1,
            std::cmp::Ordering::Greater => hi = mid,
            std::cmp::Ordering::Equal => {
                let p_start = usize::try_from(read_u32_le(SEARCH_BIN, slot + 8))
                    .expect("posting start fits usize");
                let p_end = usize::try_from(read_u32_le(SEARCH_BIN, slot + 12))
                    .expect("posting end fits usize");
                return Some((p_start, p_end));
            }
        }
    }
    None
}
/// Reciprocal rank fusion adds `weight / (FUSION_K + rank)` from each ranking.
const FUSION_K: f64 = 60.0;

#[derive(Debug, Default, Serialize)]
pub(crate) struct Matches {
    pub(crate) symbols: Vec<Entry>,
    pub(crate) rules: Vec<Entry>,
    pub(crate) recipes: Vec<Entry>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) package_policy: Option<&'static str>,
}

impl Matches {
    fn collect(entries: impl IntoIterator<Item = Entry>, limit: Option<usize>) -> Self {
        let mut found = Self::default();
        for entry in entries {
            let (_, default) = entry.kind.group();
            let group = match entry.kind {
                Kind::Symbol => &mut found.symbols,
                Kind::Rule => &mut found.rules,
                Kind::Recipe => &mut found.recipes,
            };
            if group.len() < limit.unwrap_or(default) {
                group.push(entry);
            }
        }
        found
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Candidate {
    Bundled(usize),
    Layer(usize, usize),
}

impl Candidate {
    fn kind(self, library: &Library) -> Kind {
        match self {
            Self::Bundled(index) => records()[index].kind,
            Self::Layer(layer, index) => library.layers[layer].entries[index].kind,
        }
    }

    fn name(self, library: &Library) -> &str {
        match self {
            Self::Bundled(index) => records()[index].name,
            Self::Layer(layer, index) => &library.layers[layer].entries[index].name,
        }
    }

    fn is_playbook(self, library: &Library) -> bool {
        match self {
            Self::Bundled(index) => records()[index].is_playbook(),
            Self::Layer(layer, index) => library.layers[layer].entries[index].is_playbook(),
        }
    }

    fn to_entry(self, library: &Library) -> Entry {
        match self {
            Self::Bundled(index) => records()[index]
                .entry()
                .expect("build validated index entry"),
            Self::Layer(layer, index) => library.layers[layer].entries[index].clone(),
        }
    }
}

pub(crate) fn list_by_role(
    library: &Library,
    role: WorkflowRole,
    package: Option<&str>,
    limit: Option<usize>,
) -> Matches {
    let shadowed = library.shadowed_packages();
    let mut entries = Vec::new();
    if library.include_bundled {
        for record in records() {
            if record.kind == Kind::Symbol
                && record.workflow_role == Some(role)
                && !shadowed.contains(record.package)
                && package.is_none_or(|pkg| record.package == pkg)
            {
                entries.push(record.entry().expect("build validated index entry"));
            }
        }
    }
    for layer in &library.layers {
        if package.is_some_and(|pkg| layer.package != pkg) {
            continue;
        }
        for entry in &layer.entries {
            if entry.kind == Kind::Symbol && entry.workflow_role == Some(role) {
                entries.push(entry.clone());
            }
        }
    }
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    let cap = limit.unwrap_or(entries.len());
    entries.truncate(cap);
    Matches {
        symbols: entries,
        rules: Vec::new(),
        recipes: Vec::new(),
        package_policy: None,
    }
}

/// Evaluates many `(query, kind)` searches in one batched embedding pass and parallel scoring.
/// An empty vector map forces keyword scoring even when the library has a live model.
pub(crate) fn find_batch(
    library: &Library,
    requests: &[(&str, Kind)],
    limit: usize,
    model: Option<&Model>,
) -> Result<Vec<Matches>> {
    let mut precomputed = HashMap::new();
    if let Some(model) = model {
        let mut unique: Vec<String> = Vec::new();
        let mut seen: BTreeSet<String> = BTreeSet::new();
        for &(query, kind) in requests {
            if seen.insert(query.to_owned()) {
                unique.push(query.to_owned());
            }
            if kind == Kind::Rule && limit != 0 {
                for part in rule_query_parts(query) {
                    if seen.insert(part.to_owned()) {
                        unique.push(part.to_owned());
                    }
                }
            }
        }
        let refs: Vec<&str> = unique.iter().map(String::as_str).collect();
        let vectors = model
            .queries(&refs)
            .context("cannot embed ranking questions")?;
        ensure!(vectors.len() == unique.len(), "incomplete embedding batch");
        precomputed.extend(unique.into_iter().zip(vectors));
    }
    Ok(requests
        .par_iter()
        .map(|&(query, kind)| {
            find_with_optional_vectors(
                library,
                query,
                None,
                Some(kind),
                Some(limit),
                None,
                None,
                Some(&precomputed),
            )
        })
        .collect())
}

pub(crate) fn find_with_filters(
    library: &Library,
    query: &str,
    package: Option<&str>,
    kind: Option<Kind>,
    limit: Option<usize>,
    category: Option<(&Categories, Category)>,
    role: Option<WorkflowRole>,
) -> Matches {
    find_with_optional_vectors(library, query, package, kind, limit, category, role, None)
}

#[expect(
    clippy::too_many_arguments,
    reason = "search helper forwards filter parameters plus optional precomputed batch query vectors"
)]
fn find_with_optional_vectors(
    library: &Library,
    query: &str,
    package: Option<&str>,
    kind: Option<Kind>,
    limit: Option<usize>,
    category: Option<(&Categories, Category)>,
    role: Option<WorkflowRole>,
    precomputed: Option<&HashMap<String, Vec<f32>>>,
) -> Matches {
    let shadowed = library.shadowed_packages();
    let active_layers: Vec<usize> = (0..library.layers.len())
        .filter(|&layer_idx| {
            let layer = &library.layers[layer_idx];
            package.is_none_or(|pkg| layer.package == pkg)
                && layer
                    .entries
                    .iter()
                    .any(|entry| kind.is_none_or(|wanted| entry.kind == wanted))
        })
        .collect();
    let passes = |record: &Stored| {
        (record.kind == Kind::Rule || !shadowed.contains(record.package))
            && package.is_none_or(|pkg| record.package == pkg)
            && kind.is_none_or(|wanted| record.kind == wanted)
            && role.is_none_or(|wanted| record.workflow_role == Some(wanted))
    };
    let mut ranked = Vec::new();
    if library.include_bundled {
        ranked.extend(
            keyword_ranking(query, passes)
                .into_iter()
                .map(|(index, score)| (Candidate::Bundled(index), score)),
        );
    }
    for &layer_idx in &active_layers {
        ranked.extend(layer_keyword_ranking(
            &library.layers[layer_idx],
            layer_idx,
            query,
            package,
            kind,
        ));
    }
    sort_candidates(library, &mut ranked);

    let mut queries = vec![query];
    if kind.is_none_or(|wanted| wanted == Kind::Rule) && limit != Some(0) {
        queries.extend(rule_query_parts(query));
    }
    let query_vectors: Option<Vec<Vec<f32>>> = if let Some(map) = precomputed {
        queries
            .iter()
            .map(|q| map.get(*q).cloned())
            .collect::<Option<Vec<_>>>()
    } else if let Some(model) = library.model() {
        match model.queries(&queries) {
            Ok(vectors) => Some(vectors),
            Err(error) => {
                eprintln!("xpd: cannot embed the query: {error:#}. Search uses keywords only.");
                None
            }
        }
    } else {
        None
    };

    if let Some(query_vectors) = query_vectors {
        let mut meaning = Vec::new();
        if library.include_bundled {
            meaning.extend(
                meaning_ranking(&query_vectors[0], passes)
                    .into_iter()
                    .map(|(index, score)| (Candidate::Bundled(index), score)),
            );
        }
        for &layer_idx in &active_layers {
            meaning.extend(layer_meaning_ranking(
                &library.layers[layer_idx],
                layer_idx,
                &query_vectors[0],
                package,
                kind,
                role,
            ));
        }
        sort_candidates(library, &mut meaning);
        ranked = fuse_candidates(library, &ranked, &meaning);
        prioritize_rule_candidates(
            library,
            &mut ranked,
            &queries[1..],
            &query_vectors[1..],
            package,
        );
    }

    collect_candidates(library, ranked, limit, category, role)
}

fn collect_candidates(
    library: &Library,
    ranked: Vec<(Candidate, f64)>,
    limit: Option<usize>,
    category: Option<(&Categories, Category)>,
    role: Option<WorkflowRole>,
) -> Matches {
    let mut counts = [0; 3];
    let mut seen_names = BTreeSet::new();
    Matches::collect(
        ranked
            .into_iter()
            .filter(|&(candidate, _)| {
                if !seen_names.insert((candidate.kind(library), candidate.name(library).to_owned()))
                {
                    return false;
                }
                if let Some(wanted_role) = role {
                    let matches_role = match candidate {
                        Candidate::Bundled(index) => {
                            records()[index].workflow_role == Some(wanted_role)
                        }
                        Candidate::Layer(layer_idx, entry_idx) => {
                            library.layers[layer_idx].entries[entry_idx].workflow_role
                                == Some(wanted_role)
                        }
                    };
                    if !matches_role {
                        return false;
                    }
                }
                if let Some((policy, wanted)) = category {
                    let matches = match candidate {
                        Candidate::Bundled(index) => {
                            bundled_matches_category(library, &records()[index], policy, wanted)
                        }
                        Candidate::Layer(layer_idx, entry_idx) => library
                            .entry_categories(policy, &library.layers[layer_idx].entries[entry_idx])
                            .contains(&wanted),
                    };
                    if !matches {
                        return false;
                    }
                }
                let (slot, default) = candidate.kind(library).group();
                counts[slot] += 1;
                counts[slot] <= limit.unwrap_or(default)
            })
            .map(|(candidate, _)| candidate.to_entry(library)),
        limit,
    )
}

fn bundled_matches_category(
    library: &Library,
    record: &Stored,
    policy: &Categories,
    wanted: Category,
) -> bool {
    match record.kind {
        Kind::Symbol => {
            let module = public_module(record.package, record.name);
            library
                .module_category(policy, record.package, module)
                .with_transformer(
                    record.transformer,
                    library.symbol_category(policy, record.package, record.name),
                )
                .any(|category| category == wanted)
        }
        Kind::Rule => policy
            .bundled_rule(record.package, record.name)
            .contains(&wanted),
        Kind::Recipe => {
            let recipe = record.entry().expect("build validated recipe");
            library.entry_categories(policy, &recipe).contains(&wanted)
        }
    }
}

fn sort_candidates(library: &Library, ranked: &mut [(Candidate, f64)]) {
    ranked.sort_by(|(a, sa), (b, sb)| {
        sb.total_cmp(sa)
            .then_with(|| b.is_playbook(library).cmp(&a.is_playbook(library)))
            .then_with(|| a.name(library).cmp(b.name(library)))
    });
}

fn fuse_candidates(
    library: &Library,
    keywords: &[(Candidate, f64)],
    meaning: &[(Candidate, f64)],
) -> Vec<(Candidate, f64)> {
    let mut fused = BTreeMap::<Candidate, f64>::new();
    for (ranking, weight, bonus) in [
        (keywords, 1.10, [0.05, 0.02, 0.02]),
        (meaning, 1.0, [0.0; 3]),
    ] {
        let mut counts = [0_u32; 3];
        for &(candidate, _) in ranking {
            let (slot, _) = candidate.kind(library).group();
            counts[slot] += 1;
            let rank = counts[slot];
            let top = usize::try_from(rank - 1)
                .ok()
                .and_then(|place| bonus.get(place))
                .copied()
                .unwrap_or_default();
            *fused.entry(candidate).or_default() += weight / (FUSION_K + f64::from(rank)) + top;
        }
    }
    let mut ranked: Vec<_> = fused.into_iter().collect();
    sort_candidates(library, &mut ranked);
    ranked
}

fn prioritize_rule_candidates(
    library: &Library,
    ranked: &mut [(Candidate, f64)],
    queries: &[&str],
    vectors: &[Vec<f32>],
    package: Option<&str>,
) {
    if queries.is_empty() {
        return;
    }
    let rankings: Vec<_> = vectors
        .iter()
        .map(|vector| {
            meaning_ranking(vector, |entry| {
                entry.kind == Kind::Rule && package.is_none_or(|pkg| entry.package == pkg)
            })
        })
        .collect();
    let mut leads: Vec<_> = rankings
        .iter()
        .filter_map(|ranking| ranking.first().map(|&(index, _)| Candidate::Bundled(index)))
        .collect();
    let all = records();
    if let ([Candidate::Bundled(first), Candidate::Bundled(second)], [one, two]) =
        (&leads[..], queries)
        && one.ends_with('?') != two.ends_with('?')
        && all[*first].package == all[*second].package
    {
        let pkg = all[*first].package;
        let focus = usize::from(two.ends_with('?'));
        leads.swap(0, 1 - focus);
        let keywords: Vec<_> = keyword_ranking(queries[focus], |entry| {
            entry.kind == Kind::Rule && entry.package == pkg
        })
        .into_iter()
        .map(|(index, score)| (Candidate::Bundled(index), score))
        .collect();
        let meaning: Vec<_> = rankings[focus]
            .iter()
            .copied()
            .filter(|&(index, _)| all[index].package == pkg)
            .map(|(index, score)| (Candidate::Bundled(index), score))
            .collect();
        leads.extend(
            fuse_candidates(library, &keywords, &meaning)
                .into_iter()
                .take(5)
                .map(|(candidate, _)| candidate),
        );
        ranked.sort_by_key(|&(candidate, _)| {
            leads
                .iter()
                .position(|&lead| lead == candidate)
                .unwrap_or(usize::MAX)
        });
    } else {
        ranked.sort_by_key(|&(candidate, _)| !leads.contains(&candidate));
    }
}

fn layer_keyword_ranking(
    layer: &LibraryLayer,
    layer_idx: usize,
    query: &str,
    package: Option<&str>,
    kind: Option<Kind>,
) -> Vec<(Candidate, f64)> {
    let documents = layer
        .entries
        .iter()
        .map(|entry| {
            let qualified = match entry.defined_in.as_deref() {
                Some(module) if module != entry.package && !entry.name.starts_with(module) => {
                    format!("{} {module}", entry.name)
                }
                _ => entry.name.clone(),
            };
            let enriched_summary = match entry.defined_in.as_deref() {
                Some(module) if module != entry.package && !entry.name.starts_with(module) => {
                    let module_words = module.replace('.', " ");
                    if entry.summary.is_empty() {
                        module_words
                    } else {
                        format!("{} {module_words}", entry.summary)
                    }
                }
                _ => entry.summary.clone(),
            };
            [
                entry
                    .name
                    .rsplit('.')
                    .next()
                    .unwrap_or(&entry.name)
                    .to_owned(),
                qualified,
                enriched_summary,
                serde_json::to_string(&entry.parameters).unwrap_or_default(),
                serde_json::to_string(&entry.keywords).unwrap_or_default(),
                entry
                    .members
                    .iter()
                    .map(|member| member.summary.as_str())
                    .collect::<Vec<_>>()
                    .join(" "),
            ]
        })
        .collect::<Vec<_>>();
    let table = crate::search::weights(&documents);
    let words: BTreeSet<_> = tokens(query).into_iter().collect();
    let mut scores = vec![0.0; layer.entries.len()];
    for word in &words {
        if let Some(postings) = table.get(word) {
            for &(index, score) in postings {
                scores[index] += score;
            }
        }
    }
    layer
        .entries
        .iter()
        .enumerate()
        .zip(scores)
        .filter(|((_, entry), score)| {
            *score > 0.0
                && package.is_none_or(|pkg| entry.package == pkg)
                && kind.is_none_or(|wanted| entry.kind == wanted)
        })
        .map(|((entry_idx, entry), score)| {
            (
                Candidate::Layer(layer_idx, entry_idx),
                rank_score(
                    &entry.name,
                    &entry.summary,
                    entry.kind,
                    query,
                    words.len(),
                    score,
                ),
            )
        })
        .collect()
}

fn rule_query_parts(query: &str) -> Vec<&str> {
    let mut start = 0;
    let mut parts = Vec::new();
    for (index, mark) in query.match_indices(['.', '?', '!', ';', '\n']) {
        let end = index + mark.len();
        if mark == "\n" || query[end..].starts_with(char::is_whitespace) {
            parts.push(query[start..end].trim());
            start = end;
        }
    }
    parts.push(query[start..].trim());
    parts.retain(|part| tokens(part).len() >= 3);
    if !(2..=5).contains(&parts.len()) {
        parts.clear();
    }
    parts
}

/// Sorts `(record, score)` pairs by score, best first. Between equal scores a playbook comes
/// before a recipe taken from a library, and then the name decides.
fn sort_ranking(ranked: &mut [(usize, f64)]) {
    let all = records();
    ranked.sort_by(|(a, sa), (b, sb)| {
        let (a, b) = (&all[*a], &all[*b]);
        sb.total_cmp(sa)
            .then_with(|| b.is_playbook().cmp(&a.is_playbook()))
            .then_with(|| a.name.cmp(b.name))
    });
}

/// The playbooks, which are the recipes of xpd's own package.
pub(crate) fn playbooks() -> Result<Vec<Entry>> {
    (records().iter())
        .filter(|record| record.is_playbook())
        .map(|record| record.entry().context("embedded playbook"))
        .collect()
}

/// The records that share a keyword with the query, best first.
fn keyword_ranking(query: &str, passes: impl Fn(&Stored) -> bool) -> Vec<(usize, f64)> {
    let all = records();
    let words: BTreeSet<_> = tokens(query).into_iter().collect();
    let role_intents: BTreeSet<_> = words
        .iter()
        .filter_map(|word| WorkflowRole::from_query_token(word))
        .collect();
    let mut scores = vec![0.0; all.len()];
    for word in &words {
        if let Some((start, end)) = lookup_postings(word) {
            for posting in POSTINGS[start..end].as_chunks::<4>().0 {
                let entry = usize::from(u16::from_le_bytes(
                    posting[..2]
                        .try_into()
                        .expect("build writes two byte entry IDs"),
                ));
                let score = u16::from_le_bytes(
                    posting[2..]
                        .try_into()
                        .expect("build writes two byte scores"),
                );
                scores[entry] += f64::from(score) / 256.0;
            }
        }
    }
    let mut ranked: Vec<_> = scores
        .into_iter()
        .enumerate()
        .filter(|(i, score)| *score > 0.0 && passes(&all[*i]))
        .map(|(i, score)| {
            let e = &all[i];
            let role_bonus = if e
                .workflow_role
                .is_some_and(|role| role_intents.contains(&role))
            {
                30.0
            } else {
                0.0
            };
            (
                i,
                rank_score(e.name, e.summary, e.kind, query, words.len(), score) + role_bonus,
            )
        })
        .collect();
    sort_ranking(&mut ranked);
    ranked
}

/// Every sidecar layer entry with a non-zero vector, by cosine similarity to `meaning`.
fn layer_meaning_ranking(
    layer: &LibraryLayer,
    layer_idx: usize,
    meaning: &[f32],
    package: Option<&str>,
    kind: Option<Kind>,
    role: Option<WorkflowRole>,
) -> Vec<(Candidate, f64)> {
    layer
        .entries
        .iter()
        .zip(&layer.vectors)
        .enumerate()
        .filter(|(_, (entry, _))| {
            package.is_none_or(|pkg| entry.package == pkg)
                && kind.is_none_or(|wanted| entry.kind == wanted)
                && role.is_none_or(|wanted| entry.workflow_role == Some(wanted))
        })
        .filter_map(|(entry_idx, (_, vector))| {
            cosine_quantized(vector, meaning)
                .map(|score| (Candidate::Layer(layer_idx, entry_idx), score))
        })
        .collect()
}

/// Every record with a vector, by its cosine similarity to the query's vector, best first.
fn normalized_vectors() -> &'static [(usize, [f32; DIMENSIONS])] {
    static CACHE: OnceLock<Vec<(usize, [f32; DIMENSIONS])>> = OnceLock::new();
    CACHE.get_or_init(|| {
        VECTORS
            .as_chunks::<DIMENSIONS>()
            .0
            .iter()
            .enumerate()
            .filter_map(|(i, raw)| {
                let mut norm_sq = 0.0_f32;
                let mut vec = [0.0_f32; DIMENSIONS];
                for (slot, &byte) in vec.iter_mut().zip(raw.iter()) {
                    let v = f32::from(byte.cast_signed());
                    *slot = v;
                    norm_sq += v * v;
                }
                if norm_sq <= 0.0 {
                    return None;
                }
                let inv_norm = norm_sq.sqrt().recip();
                for slot in &mut vec {
                    *slot *= inv_norm;
                }
                Some((i, vec))
            })
            .collect()
    })
}

fn meaning_ranking(meaning: &[f32], passes: impl Fn(&Stored) -> bool) -> Vec<(usize, f64)> {
    let all = records();
    let mut ranked: Vec<_> = normalized_vectors()
        .iter()
        .filter(|(i, _)| passes(&all[*i]))
        .map(|(i, vector)| {
            let mut dot = 0.0_f32;
            for (v, m) in vector.iter().zip(meaning) {
                dot += v * m;
            }
            (*i, f64::from(dot))
        })
        .collect();
    sort_ranking(&mut ranked);
    ranked
}

/// The names of the embedded records that have no vector.
pub(crate) fn records_without_vector() -> Vec<&'static str> {
    records()
        .iter()
        .zip(VECTORS.as_chunks::<DIMENSIONS>().0)
        .filter(|(_, vector)| vector.iter().all(|&v| v == 0))
        .map(|(e, _)| e.name)
        .collect()
}

/// Quantizes a float embedding vector into signed 8-bit coordinates scaled to `[-127, 127]`.
fn quantize_vector(vector: &[f32]) -> [u8; DIMENSIONS] {
    let bytes = quantize_dynamic(vector);
    let mut out = [0_u8; DIMENSIONS];
    let len = bytes.len().min(DIMENSIONS);
    out[..len].copy_from_slice(&bytes[..len]);
    out
}

/// Writes the vector of every embedded record to `path`, as build.rs reads it. A record keeps
/// the vector that this build holds for it. build.rs drops the vector of a record whose text
/// changed, so only new and changed records are embedded, and a new rule costs one text. Each vector is scaled so its largest value is 127. Search
/// compares directions, so the scale drops out.
pub(crate) fn write_vectors(path: &Path) -> Result<()> {
    let all = records();
    let stored = VECTORS.as_chunks::<DIMENSIONS>().0;
    let missing: Vec<_> = (all.iter().zip(stored))
        .filter(|(_, vector)| vector.iter().all(|&v| v == 0))
        .map(|(e, _)| (e.name, e.summary))
        .collect();
    let mut embedded = if missing.is_empty() {
        Vec::new()
    } else {
        let model = Model::open().context("the embedding model is needed to write vectors")?;
        model.documents(&missing)?
    }
    .into_iter();
    let mut data = VECTORS_HEADER.to_vec();
    for (record, vector) in all.iter().zip(stored) {
        if vector.iter().any(|&v| v != 0) {
            push_vector_record(&mut data, record.name, record.text, vector)?;
        } else {
            let vector = embedded
                .next()
                .context("every missing record was embedded")?;
            push_vector_record(
                &mut data,
                record.name,
                record.text,
                &quantize_vector(&vector),
            )?;
        }
    }
    eprintln!(
        "xpd: embedded {} records and kept {}",
        missing.len(),
        all.len() - missing.len()
    );
    std::fs::write(path, data).with_context(|| format!("cannot write {}", path.display()))
}

fn quantize_dynamic(vector: &[f32]) -> Vec<u8> {
    let largest = vector.iter().fold(f32::EPSILON, |m, v| m.max(v.abs()));
    let mut out = Vec::with_capacity(vector.len());
    for v in vector {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::as_conversions,
            reason = "clamped and rounded value within -127..=127"
        )]
        let byte = (v / largest * 127.0).round().clamp(-127.0, 127.0) as i8;
        out.push(byte.cast_unsigned());
    }
    out
}

fn cosine_quantized(stored: &[u8], query: &[f32]) -> Option<f64> {
    if stored.len() != query.len() || stored.is_empty() {
        return None;
    }
    let (dot, norm) = stored
        .iter()
        .zip(query)
        .fold((0.0_f32, 0.0_f32), |(dot, norm), (&v, &m)| {
            let v = f32::from(v.cast_signed());
            (dot + v * m, norm + v * v)
        });
    (norm > 0.0).then(|| f64::from(dot / norm.sqrt()))
}

fn dequantize_unit(stored: &[u8]) -> Option<Vec<f32>> {
    if stored.is_empty() {
        return None;
    }
    let norm_sq: f32 = stored
        .iter()
        .map(|&v| {
            let x = f32::from(v.cast_signed());
            x * x
        })
        .sum();
    if norm_sq <= 0.0 {
        return None;
    }
    let inv = norm_sq.sqrt().recip();
    Some(
        stored
            .iter()
            .map(|&v| f32::from(v.cast_signed()) * inv)
            .collect(),
    )
}

/// Ranks indexed definitions by code similarity to a Python snippet using `EmbeddingGemma`'s
/// code-retrieval query prompt over loaded sidecar `.code.vectors.bin` files.
pub(crate) fn find_by_code(
    library: &Library,
    code: &str,
    package: Option<&str>,
    limit: Option<usize>,
) -> Result<Matches> {
    let active_layers: Vec<usize> = (0..library.layers.len())
        .filter(|&layer_idx| {
            let layer = &library.layers[layer_idx];
            package.is_none_or(|pkg| layer.package == pkg)
                && layer.code_dims > 0
                && layer.code_vectors.iter().any(|vec| !vec.is_empty())
        })
        .collect();
    ensure!(
        !active_layers.is_empty(),
        "no sidecar code vectors loaded; run `uvx xpd@latest index <target> --write-vectors` (or MCP `index` with `write_vectors: true`) first"
    );
    let model = library
        .model()
        .context("the embedding model is required for `--code` search")?;
    let mut query_by_dims: BTreeMap<usize, Vec<f32>> = BTreeMap::new();
    for &layer_idx in &active_layers {
        let dims = library.layers[layer_idx].code_dims;
        if let std::collections::btree_map::Entry::Vacant(slot) = query_by_dims.entry(dims) {
            let mut embedded = model.code_queries(&[code], dims)?;
            let vec = embedded
                .pop()
                .context("embedding model returned no code query vector")?;
            slot.insert(vec);
        }
    }
    let mut ranked = Vec::new();
    for &layer_idx in &active_layers {
        let layer = &library.layers[layer_idx];
        let query_vec = &query_by_dims[&layer.code_dims];
        for (entry_idx, (entry, vec)) in layer.entries.iter().zip(&layer.code_vectors).enumerate() {
            if entry.kind != Kind::Symbol {
                continue;
            }
            if let Some(score) = cosine_quantized(vec, query_vec) {
                ranked.push((Candidate::Layer(layer_idx, entry_idx), score));
            }
        }
    }
    sort_candidates(library, &mut ranked);
    Ok(collect_candidates(library, ranked, limit, None, None))
}

/// Ranks indexed definitions nearest in implementation to an existing indexed symbol (excluding
/// the query symbol itself) using loaded sidecar `.code.vectors.bin` vectors.
pub(crate) fn find_similar_symbol(
    library: &Library,
    symbol: &str,
    package: Option<&str>,
    limit: Option<usize>,
) -> Result<Matches> {
    let mut target: Option<(String, usize, Vec<f32>)> = None;
    for layer in library.layers.iter().rev() {
        if layer.code_dims == 0 {
            continue;
        }
        if let Some((entry_idx, entry)) = layer
            .entries
            .iter()
            .enumerate()
            .find(|(_, e)| e.name == symbol || e.aliases.iter().any(|alias| alias == symbol))
            && let Some(unit) = dequantize_unit(&layer.code_vectors[entry_idx])
        {
            target = Some((entry.name.clone(), layer.code_dims, unit));
            break;
        }
    }
    let (canonical_name, target_dims, query_vec) = target.with_context(|| {
        format!(
            "no code vector found for `{symbol}`; run `uvx xpd@latest index <target> --write-vectors` (or MCP `index` with `write_vectors: true`) first"
        )
    })?;
    let mut ranked = Vec::new();
    for (layer_idx, layer) in library.layers.iter().enumerate() {
        if layer.code_dims != target_dims || package.is_some_and(|pkg| layer.package != pkg) {
            continue;
        }
        for (entry_idx, (entry, vec)) in layer.entries.iter().zip(&layer.code_vectors).enumerate() {
            if entry.kind != Kind::Symbol || entry.name == canonical_name {
                continue;
            }
            if let Some(score) = cosine_quantized(vec, &query_vec) {
                ranked.push((Candidate::Layer(layer_idx, entry_idx), score));
            }
        }
    }
    sort_candidates(library, &mut ranked);
    Ok(collect_candidates(library, ranked, limit, None, None))
}

/// Default minimum score for pairwise duplicate search.
pub(crate) const DEFAULT_MIN_SIMILARITY: f32 = 0.85;
/// Default maximum duplicate pairs returned when `--limit` is omitted.
const DEFAULT_DUPLICATE_LIMIT: usize = 25;
/// The fewest `numpy`/`scipy` calls two bodies must share before their call overlap counts as
/// clone evidence, so one shared `np.einsum` never lifts a pair.
const CALL_EVIDENCE_MIN_SHARED: usize = 3;
/// The code-vector cosine a pair needs before call overlap may lift its score. Below it the
/// bodies read too differently for shared calls to mean the same computation.
const CALL_EVIDENCE_COSINE_FLOOR: f32 = 0.75;
/// One shared call must be rare: made by at most this share of the symbols that make calls
/// (or by just the two of the pair). Without such an anchor, bodies that share only
/// `asarray`, `mean` and `std` would score as clones.
const CALL_EVIDENCE_ANCHOR_SHARE: f32 = 0.01;
/// The largest share of the gap between a pair's cosine and 1.0 that call evidence may close.
/// Identical call sets alone never score a pair as an exact clone.
const CALL_EVIDENCE_MAX_LIFT: f32 = 0.6;
/// The code-vector cosine and the lift of a pair whose return expressions agree at every seeded
/// random point (dynd/xpd#126). The floor keeps `w * h` and `price * quantity` apart: equal
/// values alone do not make two functions the same concept.
const EQUAL_RETURN_COSINE_FLOOR: f32 = 0.75;
const EQUAL_RETURN_MAX_LIFT: f32 = 0.6;
/// The code-vector cosine and the lift of a pair that shares a rare two-pass recursion tag, one
/// whose seed copies the end of another array (`seed[-1]<-[-1]`, dynd/xpd#127). A recursion copy
/// rarely embeds close to another: the Kim smoother inside `SpikeRegimeParameters.infer` reaches
/// only 0.55 against the scikit-com smoother functions. Two coupled passes are the evidence, so
/// the floor is lower and the lift larger than for calls. Any pair at the floor that shares such
/// a tag scores at least `0.5 + 0.5 * 0.7 = 0.85`, the default threshold.
const TWO_PASS_RECURSION_COSINE_FLOOR: f32 = 0.5;
const TWO_PASS_RECURSION_MAX_LIFT: f32 = 0.7;
/// A single-pass recursion tag, such as backward induction from a terminal value, is common in
/// dynamic programming, so it lifts only as far as call evidence does.
const RECURSION_EVIDENCE_COSINE_FLOOR: f32 = CALL_EVIDENCE_COSINE_FLOOR;
const RECURSION_EVIDENCE_MAX_LIFT: f32 = CALL_EVIDENCE_MAX_LIFT;
/// A recursion tag must be rare to lift a pair: held by at most this share of the compared
/// symbols, or by at most [`RECURSION_EVIDENCE_ANCHOR_MIN`] of them in a small package.
const RECURSION_EVIDENCE_ANCHOR_SHARE: f32 = 0.01;
/// A recipe copied three times, as the Kim smoother is in scikit-com, stays rare.
const RECURSION_EVIDENCE_ANCHOR_MIN: f32 = 3.0;

/// Scope of candidate pairs considered by [`find_duplicate_symbols`].
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema, clap::ValueEnum,
)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum DuplicateScope {
    /// Compare every pair of distinct indexed symbols, including same-module siblings.
    All,
    /// Compare only symbol pairs whose parent module paths differ.
    CrossModule,
}

/// One pair of similar indexed symbols, ranked by code-vector cosine similarity lifted by the
/// `numpy`/`scipy` calls both bodies make, equal return expressions or a shared recursion.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct SimilarPair {
    pub(crate) left: Entry,
    pub(crate) right: Entry,
    /// The ranking score: the code-vector cosine, raised by the strongest evidence that applies.
    /// Shared `numpy`/`scipy` calls give `cosine + (1 - cosine) * 0.6 * calls`, with `calls`
    /// their weighted overlap; equal return expressions give `cosine + (1 - cosine) * 0.6`; a
    /// shared recursion tag gives `cosine + (1 - cosine) * 0.6`, or `0.7` for a two-pass tag.
    pub(crate) similarity: f32,
    /// The plain code-vector cosine, when evidence lifted `similarity` above it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) code_similarity: Option<f32>,
    /// The `numpy`/`scipy` calls both bodies make, when they lifted `similarity`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) shared_calls: Vec<String>,
    /// Whether the two return expressions agree at every seeded random point, when that lifted
    /// `similarity`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub(crate) equal_return: bool,
    /// The recursion tags both bodies carry, when they lifted `similarity`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(crate) shared_recursions: Vec<String>,
}

/// The `numpy`/`scipy` calls of each compared symbol as sorted ids, with one inverse document
/// frequency weight per id, `ln(N / df)` over the symbols that make any call. A call that most
/// symbols make, such as `numpy.asarray`, weighs almost nothing.
struct CallWeights {
    names: Vec<String>,
    weights: Vec<f32>,
    /// Whether each call id is rare enough to anchor call evidence.
    anchors: Vec<bool>,
    calls: Vec<Vec<u32>>,
}

fn intern_term_lists<'e>(
    lists: impl Iterator<Item = &'e [String]>,
) -> (Vec<String>, Vec<u32>, Vec<Vec<u32>>) {
    let mut ids: HashMap<&'e str, u32> = HashMap::new();
    let mut names = Vec::new();
    let mut df: Vec<u32> = Vec::new();
    let mut interned = Vec::new();
    for list in lists {
        let mut own: Vec<u32> = list
            .iter()
            .map(|name| {
                *ids.entry(name.as_str()).or_insert_with(|| {
                    names.push(name.clone());
                    df.push(0);
                    u32::try_from(names.len() - 1).unwrap_or(u32::MAX)
                })
            })
            .collect();
        own.sort_unstable();
        own.dedup();
        for &id in &own {
            df[id as usize] += 1;
        }
        interned.push(own);
    }
    (names, df, interned)
}

impl CallWeights {
    fn new<'e>(symbol_calls: impl Iterator<Item = &'e [String]>) -> Self {
        let (names, df, calls) = intern_term_lists(symbol_calls);
        let with_calls = calls.iter().filter(|own| !own.is_empty()).count().max(1);
        #[expect(
            clippy::cast_precision_loss,
            reason = "symbol counts stay far below f32 precision"
        )]
        let (weights, anchors) = {
            let anchor_df = (with_calls as f32 * CALL_EVIDENCE_ANCHOR_SHARE).max(2.0);
            df.iter()
                .map(|&count| {
                    let count = count.max(1) as f32;
                    (
                        (with_calls as f32 / count).ln().max(0.0),
                        count <= anchor_df,
                    )
                })
                .unzip()
        };
        Self {
            names,
            weights,
            anchors,
            calls,
        }
    }

    /// The weighted Jaccard overlap of the calls of symbols `i` and `j`, with the shared call
    /// ids, or `None` when they share fewer than [`CALL_EVIDENCE_MIN_SHARED`] calls or no rare
    /// anchor call.
    fn overlap(&self, i: usize, j: usize) -> Option<CallEvidence> {
        let (left, right) = (&self.calls[i], &self.calls[j]);
        let weight = |ids: &[u32]| ids.iter().map(|&id| self.weights[id as usize]).sum::<f32>();
        let shared: Vec<u32> = left
            .iter()
            .copied()
            .filter(|id| right.binary_search(id).is_ok())
            .collect();
        let shared_weight = weight(&shared);
        let union_weight = weight(left) + weight(right) - shared_weight;
        let anchored = shared.iter().any(|&id| self.anchors[id as usize]);
        (shared.len() >= CALL_EVIDENCE_MIN_SHARED && anchored && union_weight > 0.0)
            .then(|| (shared_weight / union_weight, shared))
    }
}

/// The weighted call overlap of a pair and the ids of the calls both bodies make.
type CallEvidence = (f32, Vec<u32>);

/// The recursion tags of each compared symbol as sorted ids, whether each tag is rare enough to
/// lift a pair, and whether it couples two passes.
struct RecursionTags {
    names: Vec<String>,
    anchors: Vec<bool>,
    two_pass: Vec<bool>,
    tags: Vec<Vec<u32>>,
}

impl RecursionTags {
    fn new<'e>(symbol_tags: impl Iterator<Item = &'e [String]>) -> Self {
        let (names, df, tags) = intern_term_lists(symbol_tags);
        #[expect(
            clippy::cast_precision_loss,
            reason = "symbol counts stay far below f32 precision"
        )]
        let anchor_df = (tags.len() as f32 * RECURSION_EVIDENCE_ANCHOR_SHARE)
            .max(RECURSION_EVIDENCE_ANCHOR_MIN);
        #[expect(
            clippy::cast_precision_loss,
            reason = "symbol counts stay far below f32 precision"
        )]
        let anchors = df.iter().map(|&count| count as f32 <= anchor_df).collect();
        let two_pass = names.iter().map(|name| name.contains("<-")).collect();
        Self {
            names,
            anchors,
            two_pass,
            tags,
        }
    }

    /// The rare recursion tags that symbols `i` and `j` share.
    fn shared(&self, i: usize, j: usize) -> Vec<u32> {
        let right = &self.tags[j];
        self.tags[i]
            .iter()
            .copied()
            .filter(|id| self.anchors[*id as usize] && right.binary_search(id).is_ok())
            .collect()
    }
}

/// What lifted a pair's score above its code-vector cosine.
#[derive(Default)]
struct Evidence {
    cosine: f32,
    shared_calls: Vec<u32>,
    equal_return: bool,
    shared_recursions: Vec<u32>,
}

/// A pair of compared symbols by index, its score, and the evidence that lifted the score.
type ScoredPair = (usize, usize, f32, Option<Evidence>);

/// The score of a pair with code-vector `cosine` lifted by evidence of `strength` in `[0, 1]`,
/// which closes up to `max_lift` of the gap to 1.0, or `None` below the evidence's cosine
/// `floor`. A lift never lowers a score.
fn lifted_score(cosine: f32, floor: f32, max_lift: f32, strength: f32) -> Option<f32> {
    (cosine >= floor && strength > 0.0)
        .then(|| cosine + (1.0 - cosine) * max_lift * strength.clamp(0.0, 1.0))
}

/// Whether no dotted part of a symbol name starts with an underscore.
fn is_public_name(name: &str) -> bool {
    name.split('.').all(|part| !part.starts_with('_'))
}

/// One page of [`find_duplicate_symbols`] results, ordered by similarity then by name.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct DuplicatePage {
    pub(crate) pairs: Vec<SimilarPair>,
    /// How many pairs met the threshold and the module filter, across all pages.
    pub(crate) total: usize,
    /// Whether pairs remain after this page.
    pub(crate) truncated: bool,
    /// The `offset` of the next page, when pairs remain.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) next_offset: Option<usize>,
}

/// What [`find_duplicate_symbols`] compares and which page it returns.
#[derive(Debug, Clone, Default)]
pub(crate) struct DuplicateQuery<'q> {
    pub(crate) package: Option<&'q str>,
    /// Dotted module prefixes. A pair is kept when either side is one of them or lies below one.
    pub(crate) modules: &'q [String],
    pub(crate) min_similarity: Option<f32>,
    pub(crate) limit: Option<usize>,
    /// How many ranked pairs to skip before the page starts.
    pub(crate) offset: usize,
}

/// Whether `name` is the dotted `prefix` or lies below it.
fn under_module(name: &str, prefix: &str) -> bool {
    let prefix = prefix.trim_end_matches('.');
    name.strip_prefix(prefix)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

fn symbol_module(name: &str) -> &str {
    name.rsplit_once('.').map_or("", |(module, _)| module)
}

/// Ranks nearest pairs of distinct indexed symbols across loaded sidecar `.code.vectors.bin`
/// files whose score meets `min_similarity` (default [`DEFAULT_MIN_SIMILARITY`]). The score is
/// the code-vector cosine, lifted by rare `numpy`/`scipy` calls that both bodies make, by return
/// expressions that agree at seeded random points, or by a rare recursion tag both carry.
pub(crate) fn find_duplicate_symbols(
    library: &Library,
    scope: DuplicateScope,
    query: &DuplicateQuery<'_>,
) -> Result<DuplicatePage> {
    let package = query.package;
    let threshold = query.min_similarity.unwrap_or(DEFAULT_MIN_SIMILARITY);
    ensure!(
        threshold.is_finite() && threshold > 0.0 && threshold <= 1.0,
        "min_similarity must be a finite number in (0.0, 1.0], got {threshold}"
    );
    let active_layers: Vec<usize> = (0..library.layers.len())
        .filter(|&layer_idx| {
            let layer = &library.layers[layer_idx];
            package.is_none_or(|pkg| layer.package == pkg)
                && layer.code_dims > 0
                && layer.code_vectors.iter().any(|vec| !vec.is_empty())
        })
        .collect();
    ensure!(
        !active_layers.is_empty(),
        "no sidecar code vectors loaded; run `uvx xpd@latest index <target> --write-vectors` (or MCP `index` with `write_vectors: true`) first"
    );
    let mut seen_names: BTreeSet<String> = BTreeSet::new();
    let mut items: Vec<(usize, usize, String, usize, Vec<f32>)> = Vec::new();
    for &layer_idx in active_layers.iter().rev() {
        let layer = &library.layers[layer_idx];
        for (entry_idx, (entry, vec)) in layer.entries.iter().zip(&layer.code_vectors).enumerate() {
            if entry.kind != Kind::Symbol || seen_names.contains(&entry.name) {
                continue;
            }
            if let Some(unit) = dequantize_unit(vec) {
                seen_names.insert(entry.name.clone());
                items.push((
                    layer_idx,
                    entry_idx,
                    entry.name.clone(),
                    layer.code_dims,
                    unit,
                ));
            }
        }
    }
    let count = items.len();
    let selected: Vec<bool> = items
        .iter()
        .map(|item| {
            query.modules.is_empty() || query.modules.iter().any(|m| under_module(&item.2, m))
        })
        .collect();
    let selected = selected.as_slice();
    let slice = items.as_slice();
    let call_weights = CallWeights::new(
        items
            .iter()
            .map(|(li, ei, ..)| library.layers[*li].entries[*ei].calls.as_slice()),
    );
    let call_weights = &call_weights;
    let entry_of =
        |(li, ei, ..): &(usize, usize, String, usize, Vec<f32>)| &library.layers[*li].entries[*ei];
    let return_values = ReturnValues::new(
        items
            .iter()
            .map(|item| entry_of(item).return_expression.as_deref()),
    );
    let return_values = &return_values;
    let recursion_tags = RecursionTags::new(
        items
            .iter()
            .map(|item| entry_of(item).recursions.as_slice()),
    );
    let recursion_tags = &recursion_tags;
    let evidence_floor = CALL_EVIDENCE_COSINE_FLOOR
        .min(EQUAL_RETURN_COSINE_FLOOR)
        .min(RECURSION_EVIDENCE_COSINE_FLOOR)
        .min(TWO_PASS_RECURSION_COSINE_FLOOR);
    let mut scored: Vec<ScoredPair> = (0..count)
        .into_par_iter()
        .flat_map_iter(|i| {
            let dims_i = slice[i].3;
            let mod_i = symbol_module(&slice[i].2);
            let vec_i = slice[i].4.as_slice();
            ((i + 1)..count).filter_map(move |j| {
                if dims_i != slice[j].3 || !(selected[i] || selected[j]) {
                    return None;
                }
                if scope == DuplicateScope::CrossModule && mod_i == symbol_module(&slice[j].2) {
                    return None;
                }
                let cosine: f32 = vec_i.iter().zip(&slice[j].4).map(|(a, b)| a * b).sum();
                if cosine < evidence_floor {
                    return (cosine >= threshold).then_some((i, j, cosine, None));
                }
                let (left, right) = (entry_of(&slice[i]), entry_of(&slice[j]));
                let mut similarity = cosine;
                let mut evidence = Evidence {
                    cosine,
                    ..Evidence::default()
                };
                let calls = (cosine >= CALL_EVIDENCE_COSINE_FLOOR)
                    .then(|| call_weights.overlap(i, j))
                    .flatten();
                if let Some((overlap, shared)) = calls
                    && let Some(score) = lifted_score(
                        cosine,
                        CALL_EVIDENCE_COSINE_FLOOR,
                        CALL_EVIDENCE_MAX_LIFT,
                        overlap,
                    )
                {
                    similarity = similarity.max(score);
                    evidence.shared_calls = shared;
                }
                if cosine >= EQUAL_RETURN_COSINE_FLOOR
                    && left.parameters.len() == right.parameters.len()
                    && (is_public_name(&left.name) || is_public_name(&right.name))
                    && return_values.equal(i, j)
                    && let Some(score) = lifted_score(
                        cosine,
                        EQUAL_RETURN_COSINE_FLOOR,
                        EQUAL_RETURN_MAX_LIFT,
                        1.0,
                    )
                {
                    similarity = similarity.max(score);
                    evidence.equal_return = true;
                }
                for id in recursion_tags.shared(i, j) {
                    let (floor, max_lift) = if recursion_tags.two_pass[id as usize] {
                        (TWO_PASS_RECURSION_COSINE_FLOOR, TWO_PASS_RECURSION_MAX_LIFT)
                    } else {
                        (RECURSION_EVIDENCE_COSINE_FLOOR, RECURSION_EVIDENCE_MAX_LIFT)
                    };
                    if let Some(score) = lifted_score(cosine, floor, max_lift, 1.0) {
                        similarity = similarity.max(score);
                        evidence.shared_recursions.push(id);
                    }
                }
                let lifted = !evidence.shared_calls.is_empty()
                    || evidence.equal_return
                    || !evidence.shared_recursions.is_empty();
                (similarity >= threshold).then(|| (i, j, similarity, lifted.then_some(evidence)))
            })
        })
        .collect();
    scored.sort_by(|(i1, j1, s1, _), (i2, j2, s2, _)| {
        s2.total_cmp(s1)
            .then_with(|| items[*i1].2.cmp(&items[*i2].2))
            .then_with(|| items[*j1].2.cmp(&items[*j2].2))
    });
    let total = scored.len();
    let limit = query.limit.unwrap_or(DEFAULT_DUPLICATE_LIMIT);
    let end = query.offset.saturating_add(limit).min(total);
    let truncated = end < total;
    let pairs = scored
        .into_iter()
        .skip(query.offset)
        .take(limit)
        .map(|(i, j, similarity, evidence)| {
            let (li, ei, _, _, _) = &items[i];
            let (lj, ej, _, _, _) = &items[j];
            let mut left = library.layers[*li].entries[*ei].clone();
            let mut right = library.layers[*lj].entries[*ej].clone();
            for side in [&mut left, &mut right] {
                side.calls.clear();
                side.return_expression = None;
                side.recursions.clear();
                side.code_hash = None;
            }
            let (left, right) = if left.name <= right.name {
                (left, right)
            } else {
                (right, left)
            };
            let evidence = evidence.unwrap_or_default();
            let names = |ids: &[u32], names: &[String]| {
                let mut out: Vec<String> =
                    ids.iter().map(|&id| names[id as usize].clone()).collect();
                out.sort_unstable();
                out
            };
            let lifted = !evidence.shared_calls.is_empty()
                || evidence.equal_return
                || !evidence.shared_recursions.is_empty();
            SimilarPair {
                left,
                right,
                similarity,
                code_similarity: lifted.then_some(evidence.cosine),
                shared_calls: names(&evidence.shared_calls, &call_weights.names),
                equal_return: evidence.equal_return,
                shared_recursions: names(&evidence.shared_recursions, &recursion_tags.names),
            }
        })
        .collect();
    Ok(DuplicatePage {
        pairs,
        total,
        truncated,
        next_offset: truncated.then_some(end),
    })
}

fn write_vector_table(
    pairs: &[(&str, &str)],
    existing: &BTreeMap<&str, (u64, &[u8])>,
    header: &[u8],
    output_path: &Path,
    noun: &str,
    embed: impl FnOnce(&[(&str, &str)]) -> Result<Vec<Vec<u8>>>,
) -> Result<()> {
    let mut aligned: Vec<Option<&[u8]>> = Vec::with_capacity(pairs.len());
    let mut missing: Vec<(&str, &str)> = Vec::new();
    for &(name, text) in pairs {
        let hash = text_hash(name, text);
        if let Some(vector) = cached_vector(existing, name, hash) {
            aligned.push(Some(vector));
        } else {
            aligned.push(None);
            missing.push((name, text));
        }
    }
    let mut embedded = if missing.is_empty() {
        Vec::new()
    } else {
        embed(&missing)?
    }
    .into_iter();
    let mut data = header.to_vec();
    for (&(name, text), cached) in pairs.iter().zip(aligned) {
        let hash = text_hash(name, text);
        if let Some(vector) = cached {
            push_vector_record(&mut data, name, hash, vector)?;
        } else {
            let vector = embedded
                .next()
                .with_context(|| format!("every missing {noun} record was embedded"))?;
            push_vector_record(&mut data, name, hash, &vector)?;
        }
    }
    eprintln!(
        "xpd: embedded {} {noun} records and kept {}",
        missing.len(),
        pairs.len() - missing.len()
    );
    std::fs::write(output_path, data)
        .with_context(|| format!("cannot write {}", output_path.display()))
}

/// Embeds source definitions into a sidecar `.code.vectors.bin` table using `EmbeddingGemma`'s
/// document prompt (`title: {name} | text: {source}`).
pub(crate) fn write_sidecar_code_vectors(
    sources: &BTreeMap<String, String>,
    output_path: &Path,
    dims: usize,
) -> Result<()> {
    let existing_bytes = if output_path.is_file() {
        Some(
            std::fs::read(output_path)
                .with_context(|| format!("cannot read {}", output_path.display()))?,
        )
    } else {
        None
    };
    let label = output_path.display().to_string();
    let existing = match existing_bytes.as_deref() {
        Some(bytes) => match parse_code_vectors_map(bytes, &label) {
            Ok((stored_dims, map)) if stored_dims == dims => map,
            _ => BTreeMap::new(),
        },
        None => BTreeMap::new(),
    };
    let pairs: Vec<(&str, &str)> = sources
        .iter()
        .map(|(name, source)| (name.as_str(), source.as_str()))
        .collect();
    let header = code_vectors_header(dims).into_bytes();
    write_vector_table(&pairs, &existing, &header, output_path, "code", |missing| {
        let model = Model::open().context("the embedding model is needed to write code vectors")?;
        Ok(model
            .code_documents(missing, dims)?
            .into_iter()
            .map(|vector| quantize_dynamic(&vector))
            .collect())
    })
}

/// Embeds entries from sidecar index files into a `VECTORS_HEADER` binary table at `output_path`.
pub(crate) fn write_sidecar_vectors(extras: &[PathBuf], output_path: &Path) -> Result<()> {
    let mut entries = Vec::new();
    for index_path in expand_index_paths(extras)? {
        entries.extend(read_index_file(&index_path)?.entries);
    }
    let existing_bytes = if output_path.is_file() {
        Some(
            std::fs::read(output_path)
                .with_context(|| format!("cannot read {}", output_path.display()))?,
        )
    } else {
        None
    };
    let label = output_path.display().to_string();
    let existing: BTreeMap<&str, (u64, &[u8])> = match existing_bytes.as_deref() {
        Some(bytes) => parse_vectors_map(bytes, &label)?
            .into_iter()
            .map(|(name, (hash, vec))| (name, (hash, vec.as_slice())))
            .collect(),
        None => BTreeMap::new(),
    };
    let pairs: Vec<(&str, &str)> = entries
        .iter()
        .map(|entry| (entry.name.as_str(), entry.summary.as_str()))
        .collect();
    write_vector_table(
        &pairs,
        &existing,
        VECTORS_HEADER,
        output_path,
        "sidecar",
        |missing| {
            let model = Model::open().context("the embedding model is needed to write vectors")?;
            Ok(model
                .documents(missing)?
                .into_iter()
                .map(|vector| quantize_vector(&vector).to_vec())
                .collect())
        },
    )
}

fn rank_score(
    name: &str,
    summary: &str,
    kind: Kind,
    query: &str,
    words: usize,
    mut score: f64,
) -> f64 {
    let phrase = query.to_lowercase();
    if words > 1 && summary.to_lowercase().contains(&phrase) {
        score += 12.0;
    }
    let leaf = name.rsplit('.').next().unwrap_or(name);
    if leaf.len() > 2
        && leaf.chars().all(|c| c.is_uppercase() || c.is_ascii_digit())
        && phrase
            .split(|c: char| !c.is_alphanumeric())
            .any(|s| s == leaf.to_lowercase())
    {
        score += 30.0;
    }
    let depth = u32::try_from(name.split('.').count().saturating_sub(2)).unwrap_or(u32::MAX);
    if kind == Kind::Symbol {
        score /= 1.0 + 0.25 * f64::from(depth);
    }
    score
}

/// Reads wheel metadata without executing the distribution.
pub(crate) fn source_version(source: &Path, package: &str) -> Result<String> {
    for item in std::fs::read_dir(source)? {
        let path = item?.path();
        if path.extension().is_none_or(|e| e != "dist-info") {
            continue;
        }
        let top = std::fs::read_to_string(path.join("top_level.txt")).unwrap_or_default();
        let record = std::fs::read_to_string(path.join("RECORD")).unwrap_or_default();
        if top.lines().any(|line| line == package)
            || record
                .lines()
                .any(|line| line.starts_with(&format!("{package}/")))
        {
            let metadata = std::fs::read_to_string(path.join("METADATA"))?;
            return metadata
                .lines()
                .find_map(|line| line.strip_prefix("Version: "))
                .map(str::to_owned)
                .context("METADATA has no Version");
        }
    }
    anyhow::bail!("no distribution metadata for {package}; pass --version for a source checkout")
}

pub(crate) fn attach_rules(entries: &mut [Entry], packs: &[&str]) -> Result<()> {
    for pack in packs {
        let targets = pack::symbol_rules(pack)?;
        for entry in entries
            .iter_mut()
            .filter(|e| e.package == *pack && e.kind == Kind::Symbol)
        {
            entry.rules = targets.rules_for(&entry.name, entry.callable);
        }
    }
    Ok(())
}

impl Stored {
    fn data(&self) -> &'static [u8] {
        let start = usize::try_from(self.start).expect("entry offset fits usize");
        let end = start + usize::try_from(self.len).expect("entry length fits usize");
        &DATA[start..end]
    }

    /// Reads only the member signatures from the tagged record written by `build.rs`.
    /// Keys and string values are interned IDs, so skipped fields need no allocation.
    fn methods(&self) -> Result<Vec<(&'static str, Method)>> {
        let mut data = self.data();
        for _ in 0..collection_len(&mut data, TAG_OBJECT)? {
            if interned_string(string_id(&mut data)) != "members" {
                skip_value(&mut data);
                continue;
            }
            let count = collection_len(&mut data, TAG_ARRAY)?;
            let mut methods = Vec::with_capacity(count);
            for _ in 0..count {
                if let Some((name, parameters)) = read_method(&mut data)? {
                    methods.push((name, (self.name.to_owned(), parameters)));
                }
            }
            return Ok(methods);
        }
        anyhow::bail!("embedded entry missing members")
    }
}

fn read_method(data: &mut &[u8]) -> Result<Option<(&'static str, Vec<String>)>> {
    let mut name = None;
    let mut property = false;
    let mut parameters = Vec::new();
    for _ in 0..collection_len(data, TAG_OBJECT)? {
        match interned_string(string_id(data)) {
            "name" => name = Some(read_string(data)?),
            "property" => {
                let tag = take_tag(data);
                ensure!(matches!(tag, TAG_TRUE | TAG_FALSE), "invalid property flag");
                property = tag == TAG_TRUE;
            }
            "parameters_written" => {
                let count = collection_len(data, TAG_ARRAY)?;
                parameters.reserve(count);
                for _ in 0..count {
                    parameters.push(read_string(data)?.to_owned());
                }
            }
            _ => skip_value(data),
        }
    }
    let name = name.context("embedded member missing name")?;
    Ok((!property).then_some((name, parameters)))
}

fn collection_len(data: &mut &[u8], tag: u8) -> Result<usize> {
    ensure!(take_tag(data) == tag, "invalid embedded collection");
    Ok(integer(data))
}

fn read_string(data: &mut &[u8]) -> Result<&'static str> {
    ensure!(take_tag(data) == TAG_STRING, "invalid embedded string");
    Ok(interned_string(string_id(data)))
}

fn skip_value(data: &mut &[u8]) {
    match take_tag(data) {
        TAG_NULL | TAG_FALSE | TAG_TRUE => {}
        TAG_STRING => {
            string_id(data);
        }
        tag @ (TAG_ARRAY | TAG_OBJECT) => {
            for _ in 0..integer(data) {
                if tag == TAG_OBJECT {
                    string_id(data);
                }
                skip_value(data);
            }
        }
        _ => unreachable!("build writes validated entry tags"),
    }
}

fn take_tag(data: &mut &[u8]) -> u8 {
    *data.split_off_first().expect("build writes entry tags")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local_index::{IndexOptions, Visibility};
    use tempfile::TempDir;

    #[test]
    fn bundled_methods_match_full_entry_decoding() {
        let by_package = &record_index().symbols_by_package;
        let packages = by_package.keys().map(|name| (*name).to_owned()).collect();
        let actual = methods(&load(&[]).unwrap(), &packages).unwrap();
        let mut expected = HashMap::<String, Vec<Method>>::new();
        for package in &packages {
            for &i in &by_package[package.as_str()] {
                let class = records()[i].entry().unwrap();
                for member in class.members.into_iter().filter(|member| !member.property) {
                    let method = (class.name.clone(), member.parameters_written);
                    expected.entry(member.name).or_default().push(method);
                }
            }
        }
        assert_eq!(actual, expected);
    }

    fn write_synthetic_code_vectors(path: &Path, dims: usize, rows: &[(&str, u64, Vec<u8>)]) {
        let mut data = code_vectors_header(dims).into_bytes();
        for (name, hash, vec) in rows {
            assert_eq!(vec.len(), dims);
            push_vector_record(&mut data, name, *hash, vec).unwrap();
        }
        std::fs::write(path, data).unwrap();
    }

    fn unit_vec(dims: usize, axis: usize) -> Vec<u8> {
        let mut out = vec![0_u8; dims];
        out[axis] = 127_i8.cast_unsigned();
        out
    }

    fn symbol_entry(name: &str, hash: Option<String>) -> Entry {
        Entry {
            kind: Kind::Symbol,
            package: "pkg".to_owned(),
            name: name.to_owned(),
            aliases: Vec::new(),
            defined_in: None,
            callable: Some(CallableKind::Function),
            parameters: vec!["items".to_owned()],
            parameters_written: vec!["items".to_owned()],
            summary: String::new(),
            keywords: Vec::new(),
            calls: Vec::new(),
            return_expression: None,
            recursions: Vec::new(),
            code_hash: hash,
            members: Vec::new(),
            rules: Vec::new(),
            recipe: None,
            categories: BTreeSet::new(),
            workflow_role: None,
            installed: None,
            installed_version: None,
        }
    }

    #[test]
    fn read_sidecar_code_vectors_rejects_mismatched_code_hash() {
        let dir = TempDir::new().unwrap();
        let json_path = dir.path().join("pkg.json");
        let old_pivot = "def pivot(items):\n    return sorted(items, reverse=True)";
        let new_pivot = "def pivot(items):\n    return sum(items) / len(items)";
        let order_src = "def order(items):\n    return sorted(items, reverse=True)";
        let avg_src = "def average(items):\n    return sum(items) / len(items)";

        let doc = Index {
            schema_version: INDEX_SCHEMA,
            package: "pkg".to_owned(),
            version: "local".to_owned(),
            entries: vec![
                symbol_entry("pkg.average", Some(code_hash("pkg.average", avg_src))),
                symbol_entry("pkg.order", Some(code_hash("pkg.order", order_src))),
                symbol_entry("pkg.pivot", Some(code_hash("pkg.pivot", new_pivot))),
            ],
            recipes: None,
            categories: IndexCategories::default(),
        };
        std::fs::write(&json_path, serde_json::to_string_pretty(&doc).unwrap()).unwrap();
        write_synthetic_code_vectors(
            &sidecar_code_vectors_path(&json_path),
            128,
            &[
                (
                    "pkg.average",
                    text_hash("pkg.average", avg_src),
                    unit_vec(128, 1),
                ),
                (
                    "pkg.order",
                    text_hash("pkg.order", order_src),
                    unit_vec(128, 0),
                ),
                (
                    "pkg.pivot",
                    text_hash("pkg.pivot", old_pivot),
                    unit_vec(128, 0),
                ),
            ],
        );

        let library = load(std::slice::from_ref(&json_path))
            .unwrap()
            .keywords_only();
        assert!(
            find_similar_symbol(&library, "pkg.pivot", None, None).is_err(),
            "stale code vector must not load when code_hash mismatches"
        );
        let matches = find_similar_symbol(&library, "pkg.order", None, None).unwrap();
        let names: Vec<&str> = matches.symbols.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["pkg.average"]);
    }

    #[test]
    fn read_sidecar_code_vectors_preserves_legacy_v2_sidecar_without_code_hash() {
        let dir = TempDir::new().unwrap();
        let json_path = dir.path().join("pkg.json");
        let doc = Index {
            schema_version: INDEX_SCHEMA,
            package: "pkg".to_owned(),
            version: "local".to_owned(),
            entries: vec![
                symbol_entry("pkg.average", None),
                symbol_entry("pkg.order", None),
                symbol_entry("pkg.pivot", None),
            ],
            recipes: None,
            categories: IndexCategories::default(),
        };
        let raw = serde_json::to_string_pretty(&doc).unwrap();
        assert!(!raw.contains("code_hash"));
        std::fs::write(&json_path, raw).unwrap();
        write_synthetic_code_vectors(
            &sidecar_code_vectors_path(&json_path),
            128,
            &[
                ("pkg.average", 1, unit_vec(128, 1)),
                ("pkg.order", 2, unit_vec(128, 0)),
                ("pkg.pivot", 3, unit_vec(128, 1)),
            ],
        );

        let library = load(std::slice::from_ref(&json_path))
            .unwrap()
            .keywords_only();
        let matches = find_similar_symbol(&library, "pkg.pivot", None, None).unwrap();
        let names: Vec<&str> = matches.symbols.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names.first().copied(), Some("pkg.average"));
    }

    #[test]
    fn index_refuses_a_package_name_that_is_a_path() {
        let dir = TempDir::new().unwrap();
        let root = dir.path().join("project");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("mod.py"), "def total(items): ...\n").unwrap();
        let absolute = dir.path().join("escape").display().to_string();
        for package in [
            "../../../escape",
            absolute.as_str(),
            "..",
            "",
            "a/b",
            "a\\b",
        ] {
            let opts = IndexOptions {
                target: "mod.py".to_owned(),
                package: Some(package.to_owned()),
                version: None,
                out: None,
                write_vectors: false,
                visibility: Visibility::Auto,
                confine_to: None,
            };
            let error = opts.run_in(&root).unwrap_err().to_string();
            assert!(error.contains("must not be a path"), "{package}: {error}");
        }
        assert!(!root.join(".xpd").exists());
        assert!(!dir.path().join("escape.json").exists());
    }

    #[cfg(unix)]
    #[test]
    fn confined_index_refuses_links_that_leave_the_folder() {
        use std::os::unix::fs::symlink;

        for linked in [".xpd/indexes", ".xpd/indexes/mod.json"] {
            for target in ["outside", "missing"] {
                let dir = TempDir::new().unwrap();
                let root = dir.path().join("project");
                let outside = dir.path().join("outside");
                std::fs::create_dir_all(&outside).unwrap();
                let link = root.join(linked);
                std::fs::create_dir_all(link.parent().unwrap()).unwrap();
                std::fs::write(root.join("mod.py"), "def total(items): ...\n").unwrap();
                symlink(dir.path().join(target), &link).unwrap();
                let opts = IndexOptions {
                    target: "mod.py".to_owned(),
                    package: None,
                    version: None,
                    out: None,
                    write_vectors: false,
                    visibility: Visibility::Auto,
                    confine_to: Some(root.clone()),
                };
                assert!(opts.run_in(&root).is_err(), "{linked} -> {target}");
                assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);
                assert!(!dir.path().join("missing").exists());
            }
        }
    }

    #[test]
    fn reindex_without_write_vectors_prunes_stale_code_vectors_and_keeps_fresh() {
        let dir = TempDir::new().unwrap();
        let pkg_dir = dir.path().join("pkg");
        std::fs::create_dir_all(&pkg_dir).unwrap();
        let init_py = pkg_dir.join("__init__.py");
        let old_pivot = "def pivot(items):\n    return sorted(items, reverse=True)";
        let order_src = "def order(items):\n    return sorted(items, reverse=True)";
        let avg_src = "def average(items):\n    return sum(items) / len(items)";
        std::fs::write(
            &init_py,
            format!("{old_pivot}\n\n{order_src}\n\n{avg_src}\n"),
        )
        .unwrap();

        let out_dir = dir.path().join("trial");
        let opts = IndexOptions {
            target: "pkg".to_owned(),
            package: None,
            version: None,
            out: Some(out_dir.clone()),
            write_vectors: false,
            visibility: Visibility::Auto,
            confine_to: None,
        };
        opts.run_in(dir.path()).unwrap();
        let json_path = out_dir.join("pkg.json");
        let code_vec_path = sidecar_code_vectors_path(&json_path);
        write_synthetic_code_vectors(
            &code_vec_path,
            128,
            &[
                (
                    "pkg.average",
                    text_hash("pkg.average", avg_src),
                    unit_vec(128, 1),
                ),
                (
                    "pkg.order",
                    text_hash("pkg.order", order_src),
                    unit_vec(128, 0),
                ),
                (
                    "pkg.pivot",
                    text_hash("pkg.pivot", old_pivot),
                    unit_vec(128, 0),
                ),
            ],
        );

        opts.run_in(dir.path()).unwrap();
        let lib_unchanged = load(std::slice::from_ref(&json_path))
            .unwrap()
            .keywords_only();
        let unchanged = find_similar_symbol(&lib_unchanged, "pkg.pivot", None, None).unwrap();
        assert_eq!(
            unchanged.symbols.first().map(|e| e.name.as_str()),
            Some("pkg.order")
        );

        let new_pivot = "def pivot(items):\n    return sum(items) / len(items)";
        std::fs::write(
            &init_py,
            format!("{new_pivot}\n\n{order_src}\n\n{avg_src}\n"),
        )
        .unwrap();
        opts.run_in(dir.path()).unwrap();
        assert!(code_vec_path.is_file());
        let raw_after = std::fs::read(&code_vec_path).unwrap();
        let (_, map_after) = parse_code_vectors_map(&raw_after, "trial").unwrap();
        assert!(!map_after.contains_key("pkg.pivot"));
        assert!(map_after.contains_key("pkg.order"));
        assert!(map_after.contains_key("pkg.average"));

        let lib_reindexed = load(std::slice::from_ref(&json_path))
            .unwrap()
            .keywords_only();
        assert!(find_similar_symbol(&lib_reindexed, "pkg.pivot", None, None).is_err());
        let order_matches = find_similar_symbol(&lib_reindexed, "pkg.order", None, None).unwrap();
        let order_names: Vec<&str> = order_matches
            .symbols
            .iter()
            .map(|e| e.name.as_str())
            .collect();
        assert_eq!(order_names, vec!["pkg.average"]);

        std::fs::write(
            &init_py,
            "def pivot(items):\n    return 1\n\ndef order(items):\n    return 2\n\ndef average(items):\n    return 3\n",
        )
        .unwrap();
        opts.run_in(dir.path()).unwrap();
        assert!(
            !code_vec_path.is_file(),
            "stale .code.vectors.bin must be removed when no cached vectors remain valid"
        );
    }
}
