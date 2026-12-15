//! What a Python call does besides return its value, read from the syntax of one file.
//!
//! The `optimize` finder, its native fixer and `python/import-side-effect` all ask this module,
//! so a call that xpd reports as safe to compute once is judged by the same rules as the call
//! that it rewrites. A call is [`Effect::Pure`] only when every part of it is known to have no
//! effect, [`Effect::Effectful`] when some part of it is known to change state, and
//! [`Effect::Unknown`] in between. A function of the same file is summarized from its body,
//! including the names that it reads from the scope around it, so a closure over a loop
//! variable is not taken for a loop-invariant call.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;

use crate::python_ast::{called_method_name, imports_of, root_name};
use crate::syntax::{Node, Root};

/// Calls whose result differs from one call to the next, or that are made for their effect.
pub(crate) const IMPURE: &[&str] = &[
    "acquire",
    "add",
    "append",
    "betavariate",
    "binomialvariate",
    "call",
    "check_call",
    "check_output",
    "chisquare",
    "chmod",
    "choice",
    "clear",
    "close",
    "commit",
    "connect",
    "copy",
    "copy2",
    "copyfile",
    "copytree",
    "critical",
    "debug",
    "deepcopy",
    "delete",
    "dirichlet",
    "draw",
    "draws",
    "emit",
    "error",
    "exception",
    "exec",
    "execute",
    "executemany",
    "exponential",
    "expovariate",
    "extend",
    "fetch",
    "flush",
    "gammavariate",
    "gauss",
    "geometric",
    "get_event_loop",
    "getrandbits",
    "gumbel",
    "hardlink_to",
    "hypergeometric",
    "info",
    "input",
    "insert",
    "integers",
    "iter",
    "laplace",
    "log",
    "logistic",
    "lognormal",
    "lognormvariate",
    "logseries",
    "makedirs",
    "mkdir",
    "monotonic",
    "move",
    "multinomial",
    "multivariate_hypergeometric",
    "multivariate_normal",
    "negative_binomial",
    "next",
    "next_event",
    "next_sample",
    "noncentral_chisquare",
    "noncentral_f",
    "normal",
    "normalvariate",
    "now",
    "open",
    "pareto",
    "paretovariate",
    "perf_counter",
    "permutation",
    "permuted",
    "poisson",
    "pop",
    "popleft",
    "post",
    "print",
    "put",
    "rand",
    "randbytes",
    "randint",
    "randn",
    "random",
    "random_integers",
    "random_sample",
    "randrange",
    "rayleigh",
    "read",
    "readline",
    "recv",
    "release",
    "remove",
    "removedirs",
    "rename",
    "request",
    "rmdir",
    "rmtree",
    "run",
    "rvs",
    "sample",
    "seed",
    "send",
    "setattr",
    "setdefault",
    "shuffle",
    "sleep",
    "sort",
    "standard_cauchy",
    "standard_exponential",
    "standard_gamma",
    "standard_normal",
    "standard_t",
    "start",
    "submit",
    "symlink_to",
    "system",
    "time",
    "today",
    "touch",
    "triangular",
    "truncate",
    "uniform",
    "unlink",
    "update",
    "urlopen",
    "uuid4",
    "vonmises",
    "vonmisesvariate",
    "wait",
    "wald",
    "warn",
    "warning",
    "weibull",
    "weibullvariate",
    "write",
    "write_bytes",
    "write_text",
    "writelines",
    "zipf",
];

/// Words that, in the written callee, say that the call talks to state outside the program or
/// draws from a random stream.
const IMPURE_WORDS: &[&str] = &[
    "bit_generator",
    "itertools",
    "prng",
    "random",
    "rng",
    "sampler",
    "uuid",
    "mock",
    "logger",
    "logging",
    "subprocess",
    "requests",
    "httpx",
    "socket",
    "cursor",
    "session",
    "client",
];

/// Constructors or factories whose return value is a stateful random generator.
pub(crate) const RNG_FACTORIES: &[&str] = &[
    "Generator",
    "MT19937",
    "PCG64",
    "PCG64DXSM",
    "Philox",
    "Random",
    "RandomState",
    "SFC64",
    "SeedSequence",
    "SystemRandom",
    "default_rng",
];

/// Built-in functions that read their arguments and return a value no caller can change.
const PURE_BUILTINS: &[&str] = &[
    "abs",
    "all",
    "any",
    "bool",
    "bytes",
    "chr",
    "complex",
    "divmod",
    "float",
    "frozenset",
    "hash",
    "int",
    "isinstance",
    "issubclass",
    "len",
    "max",
    "min",
    "ord",
    "pow",
    "range",
    "repr",
    "round",
    "slice",
    "str",
    "sum",
    "tuple",
];

/// Methods that read their receiver and return a new value, as `NumPy` arrays, strings and regex
/// matches define them.
pub(crate) const PURE_METHODS: &[&str] = &[
    "all",
    "any",
    "argmax",
    "argmin",
    "astype",
    "conj",
    "conjugate",
    "count",
    "cumprod",
    "cumsum",
    "decode",
    "dot",
    "encode",
    "endswith",
    "find",
    "flatten",
    "format",
    "group",
    "item",
    "join",
    "lower",
    "lstrip",
    "max",
    "mean",
    "min",
    "prod",
    "ravel",
    "replace",
    "reshape",
    "round",
    "rstrip",
    "split",
    "startswith",
    "std",
    "strip",
    "sum",
    "transpose",
    "upper",
    "var",
];

/// `NumPy` functions with no effect that return a value computed only from their arguments.
const PURE_NUMPY_FUNCS: &[&str] = &[
    "abs",
    "arccos",
    "arcsin",
    "arctan",
    "arctan2",
    "argmax",
    "argmin",
    "ceil",
    "clip",
    "cos",
    "dot",
    "exp",
    "expm1",
    "fabs",
    "floor",
    "isfinite",
    "isinf",
    "isnan",
    "linalg.norm",
    "log",
    "log10",
    "log1p",
    "log2",
    "matmul",
    "max",
    "mean",
    "median",
    "min",
    "percentile",
    "prod",
    "quantile",
    "round",
    "sin",
    "sinh",
    "sqrt",
    "std",
    "sum",
    "tan",
    "tanh",
    "unique",
    "var",
    "where",
];

/// `SciPy` special functions and normal-distribution methods with no effect.
const PURE_SCIPY: &[&str] = &[
    "scipy.special.erf",
    "scipy.special.erfc",
    "scipy.special.expit",
    "scipy.special.gamma",
    "scipy.special.gammaln",
    "scipy.special.logit",
    "scipy.stats.norm.cdf",
    "scipy.stats.norm.isf",
    "scipy.stats.norm.logcdf",
    "scipy.stats.norm.logpdf",
    "scipy.stats.norm.pdf",
    "scipy.stats.norm.ppf",
    "scipy.stats.norm.sf",
];

/// How much a call does besides return its value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Effect {
    /// Nothing: computing it once and reusing the value gives the same program.
    Pure,
    /// The file does not say.
    Unknown,
    /// It changes state, draws from a random stream, or is entered for its effect.
    Effectful,
}

impl Effect {
    fn and(self, other: Self) -> Self {
        self.max(other)
    }
}

/// Constructors and factories that allocate a fresh mutable object per call.
pub(crate) const FRESH_ALLOCATORS: &[&str] = &[
    "DataFrame",
    "Series",
    "arange",
    "array",
    "ascontiguousarray",
    "asfortranarray",
    "bytearray",
    "clone",
    "concatenate",
    "copy",
    "deepcopy",
    "defaultdict",
    "deque",
    "diag",
    "dict",
    "empty",
    "empty_like",
    "eye",
    "figure",
    "full",
    "full_like",
    "geomspace",
    "hstack",
    "identity",
    "linspace",
    "list",
    "logspace",
    "make_column_transformer",
    "make_pipeline",
    "meshgrid",
    "ones",
    "ones_like",
    "repeat",
    "set",
    "stack",
    "subplots",
    "tile",
    "tri",
    "tril",
    "triu",
    "vstack",
    "zeros",
    "zeros_like",
];

/// What one function of the file does when it is called.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Summary {
    effect: Effect,
    /// The names that its body reads from the scopes around it.
    free_reads: HashSet<String>,
    /// Positional indices of parameters whose referent the body mutates in place.
    mutated_params: HashSet<usize>,
    /// Names of parameters whose referent the body mutates in place.
    mutated_param_names: HashSet<String>,
    /// Whether every return statement yields a newly allocated object (class instance, fresh
    /// container/array, or local factory call) that callers must not alias across calls.
    returns_fresh: bool,
    range: Range<usize>,
}

/// The names that one scope binds, which decide what a called name in it stands for.
#[derive(Debug, Default)]
struct ScopeNames {
    defs: HashMap<String, Vec<usize>>,
    other: HashSet<String>,
}

/// The effects of the calls of one Python file. Scopes, random-generator names and function
/// summaries are read when a call first needs them and kept, so a function that nothing in the
/// file calls, such as a test, is never summarized.
#[derive(Default)]
pub(crate) struct Effects<'t> {
    imports: HashMap<String, String>,
    defs: HashMap<usize, Node<'t>>,
    scopes: RefCell<HashMap<(usize, usize), Rc<ScopeNames>>>,
    rng_names: RefCell<HashMap<usize, Rc<HashSet<String>>>>,
    summaries: RefCell<HashMap<usize, Rc<Summary>>>,
    visiting: RefCell<HashSet<usize>>,
}

impl<'t> Effects<'t> {
    /// Reads the imports and the function definitions of the file whose syntax is `root`.
    pub(crate) fn of(root: &'t Root) -> Self {
        let mut effects = Self::default();
        for node in root.root().dfs() {
            match node.kind().as_ref() {
                "import_statement" | "import_from_statement" => {
                    for (bound, target) in imports_of(&node) {
                        effects.imports.insert(bound, target);
                    }
                }
                "function_definition" => {
                    effects.defs.insert(node.range().start, node);
                }
                _ => {}
            }
        }
        effects
    }

    /// The effect of evaluating `call`, its callee, its receiver and its arguments together.
    pub(crate) fn call(&self, call: &Node<'_>) -> Effect {
        if entered_for_effect(call) {
            return Effect::Effectful;
        }
        self.call_alone(call).and(self.parts(call))
    }

    /// The names that evaluating `call` reads, with those that a function of this file that it
    /// calls reads from the scope around it.
    pub(crate) fn reads(&self, call: &Node<'_>) -> HashSet<String> {
        let mut names = HashSet::new();
        for inner in call.dfs() {
            match inner.kind().as_ref() {
                "identifier" if !is_label(&inner) => {
                    names.insert(inner.text().into_owned());
                }
                "call" => {
                    if let Some(summary) = self.local_summary(&inner) {
                        names.extend(summary.free_reads.iter().cloned());
                    }
                }
                _ => {}
            }
        }
        names
    }

    /// The byte range of the definition of the function of this file that `call` calls.
    pub(crate) fn local_definition(&self, call: &Node<'_>) -> Option<Range<usize>> {
        let start = self.local_def(call)?;
        self.defs.get(&start).map(Node::range)
    }

    /// Whether `call` invokes a same-file factory whose return value is a freshly allocated object
    /// that must not be shared across calls or loop iterations.
    pub(crate) fn returns_fresh(&self, call: &Node<'_>) -> bool {
        self.local_summary(call)
            .is_some_and(|summary| summary.returns_fresh)
    }

    /// Root names of arguments that `call` may mutate in place: either parameters that a
    /// same-file callee mutates, or arguments of a bare statement call that is not known pure.
    pub(crate) fn mutated_arg_names(&self, call: &Node<'_>) -> Vec<String> {
        let Some(arguments) = call.field("arguments") else {
            return Vec::new();
        };
        if let Some(summary) = self.local_summary(call) {
            if summary.mutated_params.is_empty() && summary.mutated_param_names.is_empty() {
                return Vec::new();
            }
            let mut out = Vec::new();
            let mut pos = 0usize;
            for arg in arguments.named_children() {
                if arg.kind() == "keyword_argument" {
                    if arg
                        .field("name")
                        .is_some_and(|n| summary.mutated_param_names.contains(n.text().as_ref()))
                        && let Some(val) = arg.field("value")
                    {
                        out.extend(root_name(&val));
                    }
                } else {
                    if summary.mutated_params.contains(&pos) {
                        out.extend(root_name(&arg));
                    }
                    pos += 1;
                }
            }
            return out;
        }
        let is_statement = call
            .parent()
            .is_some_and(|parent| parent.kind() == "expression_statement");
        if !is_statement || self.call(call) == Effect::Pure {
            return Vec::new();
        }
        let mut out = Vec::new();
        for arg in arguments.named_children() {
            let value = if arg.kind() == "keyword_argument" {
                arg.field("value")
            } else {
                Some(arg)
            };
            if let Some(val) = value
                && matches!(
                    val.kind().as_ref(),
                    "identifier" | "attribute" | "subscript"
                )
            {
                out.extend(root_name(&val));
            }
        }
        out
    }

    fn identifier_effect(&self, call: &Node<'_>, name: &str) -> Effect {
        if self.local_def(call).is_some() {
            return self
                .local_summary(call)
                .map_or(Effect::Unknown, |summary| summary.effect);
        }
        if self.shadowed(call, name) {
            return Effect::Unknown;
        }
        if let Some(target) = self.imports.get(name) {
            return pure_symbol(target);
        }
        if PURE_BUILTINS.contains(&name) {
            Effect::Pure
        } else {
            Effect::Unknown
        }
    }

    fn attribute_effect(&self, function: &Node<'_>, name: &str) -> Effect {
        let text = function.text();
        let dotted = text
            .split('.')
            .all(|part| !part.is_empty() && part.chars().all(|c| c.is_alphanumeric() || c == '_'));
        if dotted
            && let Some(root) = root_name(function)
            && let Some(module) = self.imports.get(&root)
        {
            let rest = text.strip_prefix(root.as_str()).unwrap_or("");
            return pure_symbol(&format!("{module}{rest}"));
        }
        if PURE_METHODS.contains(&name) {
            Effect::Pure
        } else {
            Effect::Unknown
        }
    }

    /// The combined effect of the calls nested in `call`'s receiver and arguments.
    pub(crate) fn parts(&self, call: &Node<'_>) -> Effect {
        let mut effect = Effect::Pure;
        let mut parts = Vec::new();
        if let Some(function) = call.field("function")
            && function.kind() == "attribute"
            && let Some(object) = function.field("object")
        {
            parts.push(object);
        }
        if let Some(arguments) = call.field("arguments") {
            parts.push(arguments);
        }
        for part in parts {
            for inner in part.dfs() {
                match inner.kind().as_ref() {
                    "call" => effect = effect.and(self.call_alone(&inner)),
                    "await" | "yield" | "named_expression" => effect = Effect::Effectful,
                    "lambda" => effect = effect.and(Effect::Unknown),
                    _ => {}
                }
            }
        }
        effect
    }

    /// The effect of `call` without the calls nested in it, which [`Self::parts`] walks.
    fn call_alone(&self, call: &Node<'_>) -> Effect {
        let Some(function) = call.field("function") else {
            return Effect::Unknown;
        };
        let Some(name) = called_method_name(call) else {
            return Effect::Unknown;
        };
        if self.flagged(call, &function, &name) {
            return Effect::Effectful;
        }
        match function.kind().as_ref() {
            "identifier" => self.identifier_effect(call, &name),
            "attribute" => self.attribute_effect(&function, &name),
            _ => Effect::Unknown,
        }
    }

    /// Whether the name or the arguments of `call` alone say that it changes state or draws
    /// from a random stream.
    fn flagged(&self, call: &Node<'_>, function: &Node<'_>, name: &str) -> bool {
        let written = function.text();
        IMPURE.contains(&name)
            || RNG_FACTORIES.contains(&name)
            || IMPURE_WORDS
                .iter()
                .any(|word| contains_ignoring_case(&written, word))
            || self.draws_from_rng(call)
    }

    /// Whether `call` passes a random generator, or calls a method of one, so that each call
    /// advances its stream.
    fn draws_from_rng(&self, call: &Node<'_>) -> bool {
        let local = enclosing_function(call).map(|def| self.rng_names_of(&def));
        let is_rng =
            |name: &str| local.as_ref().is_some_and(|names| names.contains(name)) || rng_word(name);
        if let Some(function) = call.field("function")
            && function.kind() == "attribute"
            && root_name(&function).is_some_and(|root| is_rng(&root))
        {
            return true;
        }
        call.field("arguments").is_some_and(|arguments| {
            arguments
                .dfs()
                .filter(|inner| inner.kind() == "identifier" && !is_label(inner))
                .any(|inner| is_rng(&inner.text()))
        })
    }

    fn rng_names_of(&self, def: &Node<'_>) -> Rc<HashSet<String>> {
        let start = def.range().start;
        if let Some(names) = self.rng_names.borrow().get(&start) {
            return Rc::clone(names);
        }
        let names = Rc::new(rng_names(def));
        self.rng_names.borrow_mut().insert(start, Rc::clone(&names));
        names
    }

    fn scope(&self, node: &Node<'_>) -> Rc<ScopeNames> {
        let range = node.range();
        let key = (range.start, range.end);
        if let Some(names) = self.scopes.borrow().get(&key) {
            return Rc::clone(names);
        }
        let names = Rc::new(scope_names(node));
        self.scopes.borrow_mut().insert(key, Rc::clone(&names));
        names
    }

    /// The summary of the function of this file that the plain name `call` calls stands for.
    fn local_summary(&self, call: &Node<'_>) -> Option<Rc<Summary>> {
        self.summary(self.local_def(call)?)
    }

    /// The start of the definition of the function of this file that the plain name `call`
    /// calls stands for, found scope by scope from the inside out.
    fn local_def(&self, call: &Node<'_>) -> Option<usize> {
        let function = call
            .field("function")
            .filter(|f| f.kind() == "identifier")?;
        let name = function.text();
        for scope in call
            .ancestors()
            .filter(|above| matches!(above.kind().as_ref(), "function_definition" | "module"))
        {
            let names = self.scope(&scope);
            match names.defs.get(name.as_ref()) {
                Some(starts) if starts.len() == 1 && !names.other.contains(name.as_ref()) => {
                    return Some(starts[0]);
                }
                Some(_) => return None,
                None if names.other.contains(name.as_ref()) => return None,
                None => {}
            }
        }
        None
    }

    /// Whether a scope around `call` binds `name` to something other than an import.
    fn shadowed(&self, call: &Node<'_>, name: &str) -> bool {
        call.ancestors()
            .filter(|above| above.kind() == "function_definition")
            .any(|scope| {
                let names = self.scope(&scope);
                names.other.contains(name) || names.defs.contains_key(name)
            })
    }

    /// The summary of the function defined at byte `start`, read on first use. A function that
    /// reaches itself through its calls is [`Effect::Unknown`].
    fn summary(&self, start: usize) -> Option<Rc<Summary>> {
        if let Some(summary) = self.summaries.borrow().get(&start) {
            return Some(Rc::clone(summary));
        }
        let def = self.defs.get(&start)?;
        if !self.visiting.borrow_mut().insert(start) {
            return None;
        }
        let own = self.def_facts(def);
        let mut effect = own.effect;
        let mut free_reads = own.free_reads;
        let mut complete = true;
        for callee in own.callees {
            if let Some(summary) = self.summary(callee) {
                effect = effect.and(summary.effect);
                free_reads.extend(
                    (summary.free_reads.iter())
                        .filter(|name| !own.bound.contains(*name))
                        .cloned(),
                );
            } else {
                effect = effect.and(Effect::Unknown);
                complete = false;
            }
        }
        let mut returns_fresh = own.returns_fresh;
        if returns_fresh && !own.return_callees.is_empty() {
            returns_fresh = own.return_callees.iter().all(|&callee| {
                self.summary(callee)
                    .is_some_and(|summary| summary.returns_fresh)
            });
        }
        self.visiting.borrow_mut().remove(&start);
        let summary = Rc::new(Summary {
            effect,
            free_reads,
            mutated_params: own.mutated_params,
            mutated_param_names: own.mutated_param_names,
            returns_fresh,
            range: def.range(),
        });
        if complete {
            self.summaries
                .borrow_mut()
                .insert(start, Rc::clone(&summary));
        }
        Some(summary)
    }

    /// Records `target`'s root parameter in `facts` when `target` mutates a parameter by index.
    fn record_mutated_param(
        target: &Node<'_>,
        param_index: &HashMap<&str, usize>,
        facts: &mut DefFacts,
    ) {
        if let Some(root) = root_name(target)
            && let Some(&idx) = param_index.get(root.as_str())
        {
            facts.mutated_params.insert(idx);
            facts.mutated_param_names.insert(root);
        }
    }

    /// What the body of `def` does on its own, and the functions of this file that it calls.
    fn def_facts(&self, def: &Node<'_>) -> DefFacts {
        let mut facts = DefFacts {
            effect: Effect::Pure,
            free_reads: HashSet::new(),
            callees: Vec::new(),
            bound: HashSet::new(),
            mutated_params: HashSet::new(),
            mutated_param_names: HashSet::new(),
            returns_fresh: false,
            return_callees: Vec::new(),
        };
        let Some(body) = def.field("body") else {
            facts.effect = Effect::Unknown;
            return facts;
        };
        (facts.returns_fresh, facts.return_callees) = self.body_returns_fresh(&body);
        let ordered_params = def
            .field("parameters")
            .map_or_default(|params| ordered_parameter_names(&params));
        let param_index: HashMap<&str, usize> = ordered_params
            .iter()
            .enumerate()
            .map(|(idx, name)| (name.as_str(), idx))
            .collect();
        if let Some(params) = def.field("parameters") {
            facts.bound.extend(parameter_names(&params));
        }
        let names = self.scope(def);
        facts
            .bound
            .extend(names.other.iter().chain(names.defs.keys()).cloned());
        let owned = owned_locals(&body);
        for node in own_nodes(&body) {
            match node.kind().as_ref() {
                "global_statement" | "nonlocal_statement" | "yield" | "await" => {
                    facts.effect = Effect::Effectful;
                }
                "assignment" | "augmented_assignment" => {
                    if let Some(left) = node.field("left") {
                        if mutates_shared(&left, &owned) {
                            facts.effect = Effect::Effectful;
                        }
                        if node.kind() == "augmented_assignment"
                            || matches!(left.kind().as_ref(), "attribute" | "subscript")
                        {
                            Self::record_mutated_param(&left, &param_index, &mut facts);
                        }
                    }
                }
                "delete_statement" => {
                    for target in node.named_children() {
                        if mutates_shared(&target, &owned) {
                            facts.effect = Effect::Effectful;
                        }
                        if matches!(target.kind().as_ref(), "attribute" | "subscript") {
                            Self::record_mutated_param(&target, &param_index, &mut facts);
                        }
                    }
                }
                "call" => {
                    if let Some(function) =
                        node.field("function").filter(|f| f.kind() == "attribute")
                        && !called_method_name(&node)
                            .is_some_and(|name| PURE_METHODS.contains(&name.as_str()))
                    {
                        Self::record_mutated_param(&function, &param_index, &mut facts);
                    }
                    match self.local_def(&node) {
                        Some(callee) => {
                            facts.callees.push(callee);
                            if node.field("function").is_some_and(|function| {
                                self.flagged(&node, &function, &function.text())
                            }) {
                                facts.effect = Effect::Effectful;
                            }
                        }
                        None => facts.effect = facts.effect.and(self.call_alone(&node)),
                    }
                }
                "identifier" if !is_label(&node) => {
                    let name = node.text();
                    if !facts.bound.contains(name.as_ref()) {
                        facts.free_reads.insert(name.into_owned());
                    }
                }
                _ => {}
            }
        }
        facts
    }

    /// Whether every `return` statement in `body` yields a freshly allocated object (or a local
    /// callee whose summary must also be fresh, returned in the second tuple element).
    fn body_returns_fresh(&self, body: &Node<'_>) -> (bool, Vec<usize>) {
        let nodes = own_nodes(body);
        let mut fresh_locals = HashSet::new();
        let mut fresh_local_callees: HashMap<String, usize> = HashMap::new();
        let mut non_fresh_locals = HashSet::new();
        for node in &nodes {
            if node.kind() == "assignment"
                && let Some(left) = node.field("left").filter(|l| l.kind() == "identifier")
                && let Some(right) = node.field("right")
            {
                let name = left.text().into_owned();
                if expr_allocates_fresh(&right, &fresh_locals) {
                    fresh_locals.insert(name);
                } else if right.kind() == "call"
                    && let Some(callee) = self.local_def(&right)
                {
                    fresh_local_callees.insert(name, callee);
                } else {
                    non_fresh_locals.insert(name);
                }
            }
        }
        fresh_locals.retain(|name| !non_fresh_locals.contains(name));
        let mut saw_return = false;
        let mut all_fresh = true;
        let mut return_callees = Vec::new();
        for node in &nodes {
            if node.kind() != "return_statement" {
                continue;
            }
            let Some(value) = node.named_children().next() else {
                all_fresh = false;
                continue;
            };
            saw_return = true;
            if expr_allocates_fresh(&value, &fresh_locals) {
                continue;
            }
            if value.kind() == "call"
                && let Some(callee) = self.local_def(&value)
            {
                return_callees.push(callee);
                continue;
            }
            if value.kind() == "identifier"
                && !non_fresh_locals.contains(value.text().as_ref())
                && let Some(&callee) = fresh_local_callees.get(value.text().as_ref())
            {
                return_callees.push(callee);
                continue;
            }
            all_fresh = false;
        }
        (saw_return && all_fresh, return_callees)
    }
}

/// Whether `expr` directly constructs a fresh mutable value or references a fresh local binding.
fn expr_allocates_fresh(expr: &Node<'_>, fresh_locals: &HashSet<String>) -> bool {
    match expr.kind().as_ref() {
        "parenthesized_expression" => expr
            .named_children()
            .next()
            .is_some_and(|inner| expr_allocates_fresh(&inner, fresh_locals)),
        "list"
        | "dictionary"
        | "set"
        | "list_comprehension"
        | "dictionary_comprehension"
        | "set_comprehension" => true,
        "binary_operator"
            if expr
                .field("operator")
                .is_some_and(|op| matches!(op.text().as_ref(), "*" | "+" | "|")) =>
        {
            expr.named_children()
                .any(|operand| expr_allocates_fresh(&operand, fresh_locals))
        }
        "tuple" | "conditional_expression" => expr
            .named_children()
            .any(|part| expr_allocates_fresh(&part, fresh_locals)),
        "identifier" => fresh_locals.contains(expr.text().as_ref()),
        "call" => called_method_name(expr).is_some_and(|name| {
            name.starts_with(char::is_uppercase) || FRESH_ALLOCATORS.contains(&name.as_str())
        }),
        _ => false,
    }
}

/// What one function body does on its own, before the functions it calls are known.
struct DefFacts {
    effect: Effect,
    free_reads: HashSet<String>,
    /// The starts of the definitions of the functions of this file that it calls.
    callees: Vec<usize>,
    /// Its parameters and the names it binds, which a callee's free read does not escape.
    bound: HashSet<String>,
    /// Positional indices of parameters mutated by this body.
    mutated_params: HashSet<usize>,
    /// Names of parameters mutated by this body.
    mutated_param_names: HashSet<String>,
    /// Whether every direct return allocates a fresh value (subject to `return_callees`).
    returns_fresh: bool,
    /// Local callees directly returned that must also return fresh values.
    return_callees: Vec<usize>,
}

/// Whether the function whose plain-name call is `call` fills the module namespace, as a
/// loader that executes code into `globals()` or `sys.modules` does. Moving such a call into a
/// function would take the names it defines away from the module.
pub(crate) fn builds_module_namespace(call: &Node<'_>) -> bool {
    let Some(function) = call.field("function").filter(|f| f.kind() == "identifier") else {
        return false;
    };
    let name = function.text();
    let Some(module) = call.ancestors().find(|above| above.kind() == "module") else {
        return false;
    };
    let mut sys_modules: HashSet<String> = HashSet::new();
    let mut defs = Vec::new();
    for statement in module.children() {
        match statement.kind().as_ref() {
            "import_statement" | "import_from_statement" => {
                for (bound, target) in imports_of(&statement) {
                    if target == "sys.modules" {
                        sys_modules.insert(bound);
                    }
                }
            }
            "function_definition" => defs.push(statement),
            "decorated_definition" => {
                defs.extend(statement.field("definition"));
            }
            _ => {}
        }
    }
    let mut matching = defs
        .into_iter()
        .filter(|def| def.field("name").is_some_and(|n| n.text() == name));
    let (Some(def), None) = (matching.next(), matching.next()) else {
        return false;
    };
    let Some(body) = def.field("body") else {
        return false;
    };
    own_nodes(&body)
        .into_iter()
        .any(|node| writes_namespace(&node, &sys_modules))
}

fn writes_namespace(node: &Node<'_>, sys_modules: &HashSet<String>) -> bool {
    let namespace = |object: &Node<'_>| {
        let text = object.text();
        text == "globals()"
            || text == "sys.modules"
            || (object.kind() == "identifier" && sys_modules.contains(text.as_ref()))
    };
    match node.kind().as_ref() {
        "assignment" | "augmented_assignment" => node
            .field("left")
            .filter(|left| left.kind() == "subscript")
            .and_then(|left| left.field("value"))
            .is_some_and(|object| namespace(&object)),
        "call" => node.field("function").is_some_and(|function| {
            function.kind() == "attribute"
                && function
                    .field("attribute")
                    .is_some_and(|attr| matches!(attr.text().as_ref(), "update" | "setdefault"))
                && function
                    .field("object")
                    .is_some_and(|object| namespace(&object))
        }),
        _ => false,
    }
}

/// Whether `call` is the context manager of a `with` statement, which runs for its effect on
/// entry and exit each time.
fn entered_for_effect(call: &Node<'_>) -> bool {
    call.ancestors()
        .take_while(|above| !matches!(above.kind().as_ref(), "block" | "call"))
        .any(|above| matches!(above.kind().as_ref(), "with_item" | "with_clause"))
}

fn pure_symbol(symbol: &str) -> Effect {
    let pure = symbol == "re.compile"
        || symbol.starts_with("math.")
        || symbol.starts_with("cmath.")
        || symbol
            .strip_prefix("numpy.")
            .is_some_and(|rest| PURE_NUMPY_FUNCS.contains(&rest))
        || PURE_SCIPY.contains(&symbol);
    if pure { Effect::Pure } else { Effect::Unknown }
}

/// Whether a name, by its words, holds a random generator.
fn rng_word(name: &str) -> bool {
    contains_ignoring_case(name, "rng")
        || name.eq_ignore_ascii_case("random_state")
        || name.eq_ignore_ascii_case("generator")
}

/// Whether `text` contains the lowercase ASCII `word`, in any letter case.
fn contains_ignoring_case(text: &str, word: &str) -> bool {
    text.as_bytes()
        .windows(word.len())
        .any(|window| window.eq_ignore_ascii_case(word.as_bytes()))
}

/// Local names of `def` that are bound to a random generator or to a name holding one.
fn rng_names(def: &Node<'_>) -> HashSet<String> {
    let mut names = HashSet::new();
    let Some(body) = def.field("body") else {
        return names;
    };
    for node in own_nodes(&body) {
        if node.kind() == "assignment"
            && let Some(left) = node.field("left").filter(|l| l.kind() == "identifier")
            && let Some(right) = node.field("right")
            && right.dfs().any(|inner| match inner.kind().as_ref() {
                "call" => called_method_name(&inner)
                    .is_some_and(|name| RNG_FACTORIES.contains(&name.as_str())),
                "identifier" => names.contains(inner.text().as_ref()) || rng_word(&inner.text()),
                _ => false,
            })
        {
            names.insert(left.text().into_owned());
        }
    }
    names
}

fn enclosing_function<'t>(node: &Node<'t>) -> Option<Node<'t>> {
    node.ancestors()
        .find(|above| above.kind() == "function_definition")
}

/// The nodes that run in `body`'s own scope: not the bodies of the functions, classes and
/// lambdas inside it.
fn own_nodes<'t>(body: &Node<'t>) -> Vec<Node<'t>> {
    let mut nodes = Vec::new();
    let mut stack = vec![body.clone()];
    while let Some(node) = stack.pop() {
        for child in node.children() {
            if matches!(
                child.kind().as_ref(),
                "function_definition" | "class_definition" | "lambda" | "decorated_definition"
            ) {
                continue;
            }
            nodes.push(child.clone());
            stack.push(child);
        }
    }
    nodes
}

/// The names that the scope of `node`, a module or a function, binds: its functions apart from
/// every other binding.
fn scope_names(node: &Node<'_>) -> ScopeNames {
    let mut names = ScopeNames::default();
    let start = if node.kind() == "module" {
        Some(node.clone())
    } else {
        node.field("body")
    };
    if node.kind() == "function_definition"
        && let Some(params) = node.field("parameters")
    {
        names.other.extend(parameter_names(&params));
    }
    let Some(start) = start else {
        return names;
    };
    let mut stack = vec![start];
    while let Some(current) = stack.pop() {
        for child in current.children() {
            match child.kind().as_ref() {
                "function_definition" => {
                    if let Some(name) = child.field("name") {
                        names
                            .defs
                            .entry(name.text().into_owned())
                            .or_default()
                            .push(child.range().start);
                    }
                }
                "class_definition" => {
                    if let Some(name) = child.field("name") {
                        names.other.insert(name.text().into_owned());
                    }
                }
                "lambda" => {}
                "decorated_definition" => {
                    if let Some(definition) = child.field("definition")
                        && let Some(name) = definition.field("name")
                    {
                        names.other.insert(name.text().into_owned());
                    }
                }
                kind => {
                    match kind {
                        "assignment"
                        | "augmented_assignment"
                        | "for_statement"
                        | "for_in_clause" => {
                            if let Some(left) = child.field("left") {
                                bound_targets(&left, &mut names.other);
                            }
                        }
                        "named_expression" => {
                            if let Some(name) = child.field("name") {
                                names.other.insert(name.text().into_owned());
                            }
                        }
                        "as_pattern" => {
                            if let Some(alias) = child.field("alias") {
                                bound_targets(&alias, &mut names.other);
                            }
                        }
                        "global_statement" | "nonlocal_statement" => {
                            for target in child.named_children() {
                                names.other.insert(target.text().into_owned());
                            }
                        }
                        "import_statement" | "import_from_statement" if node.kind() != "module" => {
                            for (bound, _) in imports_of(&child) {
                                names.other.insert(bound);
                            }
                        }
                        _ => {}
                    }
                    stack.push(child);
                }
            }
        }
    }
    names
}

fn bound_targets(target: &Node<'_>, names: &mut HashSet<String>) {
    match target.kind().as_ref() {
        "identifier" => {
            names.insert(target.text().into_owned());
        }
        "attribute" | "subscript" => {}
        _ => {
            for child in target.named_children() {
                bound_targets(&child, names);
            }
        }
    }
}

/// Positional parameter names of a `parameters` node in declaration order.
fn ordered_parameter_names(params: &Node<'_>) -> Vec<String> {
    let mut names = Vec::new();
    for child in params.children() {
        match child.kind().as_ref() {
            "identifier" => names.push(child.text().into_owned()),
            "default_parameter" | "typed_default_parameter" => {
                if let Some(name) = child.field("name") {
                    names.push(name.text().into_owned());
                }
            }
            "typed_parameter" => {
                if let Some(ident) = child.children().find(|n| n.kind() == "identifier") {
                    names.push(ident.text().into_owned());
                }
            }
            _ => {}
        }
    }
    names
}

/// The parameter names of a `parameters` node.
fn parameter_names(params: &Node<'_>) -> HashSet<String> {
    let mut names = HashSet::new();
    for child in params.children() {
        match child.kind().as_ref() {
            "identifier" => {
                names.insert(child.text().into_owned());
            }
            "default_parameter" | "typed_default_parameter" => {
                if let Some(name) = child.field("name") {
                    names.insert(name.text().into_owned());
                }
            }
            "typed_parameter" | "list_splat_pattern" | "dictionary_splat_pattern" => {
                if let Some(ident) = child.children().find(|n| n.kind() == "identifier") {
                    names.insert(ident.text().into_owned());
                }
            }
            _ => {}
        }
    }
    names
}

/// Local names of `body` bound only to values built in it, which no caller can see: a call
/// result, a literal, a comprehension or an arithmetic expression.
fn owned_locals(body: &Node<'_>) -> HashSet<String> {
    let mut owned = HashSet::new();
    let mut aliased = HashSet::new();
    for node in own_nodes(body) {
        if node.kind() == "assignment"
            && let Some(left) = node.field("left").filter(|l| l.kind() == "identifier")
        {
            let built = node.field("right").is_some_and(|right| {
                matches!(
                    right.kind().as_ref(),
                    "call"
                        | "list"
                        | "dictionary"
                        | "set"
                        | "tuple"
                        | "list_comprehension"
                        | "dictionary_comprehension"
                        | "set_comprehension"
                        | "binary_operator"
                        | "unary_operator"
                        | "integer"
                        | "float"
                        | "string"
                        | "true"
                        | "false"
                        | "none"
                )
            });
            let name = left.text().into_owned();
            if built {
                owned.insert(name);
            } else {
                aliased.insert(name);
            }
        }
    }
    owned.retain(|name| !aliased.contains(name));
    owned
}

/// Whether assigning to or deleting `target` changes an object that the caller can see.
fn mutates_shared(target: &Node<'_>, owned: &HashSet<String>) -> bool {
    match target.kind().as_ref() {
        "attribute" | "subscript" => root_name(target).is_none_or(|root| !owned.contains(&root)),
        "identifier" => false,
        _ => target
            .named_children()
            .any(|child| mutates_shared(&child, owned)),
    }
}

/// Whether the identifier `node` names an attribute or a keyword rather than reading a value.
fn is_label(node: &Node<'_>) -> bool {
    let Some(parent) = node.parent() else {
        return false;
    };
    let field = |name: &str| {
        parent
            .field(name)
            .is_some_and(|held| held.range() == node.range())
    };
    match parent.kind().as_ref() {
        "attribute" => field("attribute"),
        "keyword_argument" => field("name"),
        _ => false,
    }
}
