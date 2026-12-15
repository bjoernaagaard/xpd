//! Intra-file static proofs of `NumPy` array facts (`ndarray`, `dtype`, `ndim`, finiteness,
//! expression purity, and dominating length guards) so vectorization rules fire only when
//! their rewrite is provably `safe`.

use std::cell::RefCell;
use std::collections::HashMap;

use ast_grep_core::meta_var::MetaVarEnv;
use ast_grep_core::tree_sitter::StrDoc;
use ast_grep_language::SupportLang;
use serde::Deserialize;

use crate::names::{self, Binders, Binding, LibraryNames};
use crate::syntax::{self, Node, Root};

/// The module name `NumPy` is imported under.
const NUMPY: &str = "numpy";

/// Maximum chain depth when resolving variable origins and intra-file returns.
const MAX_PROOF_DEPTH: usize = 16;

/// Pure elementwise `NumPy` functions whose outputs depend only on their arguments and never
/// allocate shared mutable state or perform I/O.
const PURE_ELEMENTWISE_NUMPY: &[&str] = &[
    "abs",
    "absolute",
    "arccos",
    "arccosh",
    "arcsin",
    "arcsinh",
    "arctan",
    "arctan2",
    "arctanh",
    "cbrt",
    "ceil",
    "clip",
    "cos",
    "cosh",
    "deg2rad",
    "degrees",
    "exp",
    "exp2",
    "expm1",
    "fabs",
    "floor",
    "fmax",
    "fmin",
    "fmod",
    "hypot",
    "log",
    "log10",
    "log1p",
    "log2",
    "logaddexp",
    "maximum",
    "minimum",
    "mod",
    "negative",
    "positive",
    "power",
    "rad2deg",
    "radians",
    "reciprocal",
    "remainder",
    "rint",
    "round",
    "sign",
    "sin",
    "sinh",
    "sqrt",
    "square",
    "tan",
    "tanh",
    "trunc",
];

/// Pure boolean-returning `NumPy` predicates.
const BOOL_NUMPY_UFUNCS: &[&str] = &[
    "isclose",
    "isfinite",
    "isinf",
    "isnan",
    "isneginf",
    "isposinf",
    "logical_and",
    "logical_not",
    "logical_or",
    "logical_xor",
];

/// Elementwise dtype category proven statically for a Python expression.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Dtype {
    Bool,
    Int,
    /// A real float of any width, such as `float32`.
    RealFloat,
    /// A 64-bit float: a Python `float`, `np.float64`, or `NumPy`'s default float dtype.
    Float64,
    Real,
}

impl Dtype {
    /// Whether `self` satisfies the required dtype `req`.
    pub(crate) fn satisfies(self, req: Self) -> bool {
        match req {
            Self::Real => matches!(
                self,
                Self::Int | Self::RealFloat | Self::Float64 | Self::Real
            ),
            Self::RealFloat => matches!(self, Self::RealFloat | Self::Float64),
            other => self == other,
        }
    }
}

/// Static facts proven about one expression at a single program point.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct ArrayFact {
    pub(crate) is_array: bool,
    pub(crate) is_sequence: bool,
    pub(crate) dtype: Option<Dtype>,
    pub(crate) ndim: Option<u8>,
    pub(crate) finite: bool,
}

/// Per-capture array proof requirements declared in YAML `metadata.array.<VAR>`.
#[expect(
    clippy::struct_excessive_bools,
    reason = "Mirrors flat YAML metadata.array boolean predicate flags."
)]
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ArrayReq {
    #[serde(default)]
    pub(crate) array: bool,
    #[serde(default)]
    pub(crate) sequence: bool,
    pub(crate) dtype: Option<Dtype>,
    /// The value must have one of these dtypes, as `[bool, int, float64]` for an input whose
    /// mean is always an `np.float64`.
    #[serde(default)]
    pub(crate) any_dtype: Vec<Dtype>,
    /// The value must be a scalar, not an array: `float()` of a one-element array is no no-op.
    #[serde(default)]
    pub(crate) scalar: bool,
    pub(crate) ndim: Option<u8>,
    #[serde(default)]
    pub(crate) finite: bool,
    #[serde(default)]
    pub(crate) pure: bool,
    pub(crate) guarded_index: Option<String>,
}

/// Intra-file `NumPy` array proof cache for one parsed Python file.
pub(crate) struct Arrays<'t> {
    numpy: LibraryNames<'t>,
    binders: Binders<'t>,
    type_aliases: HashMap<String, ArrayFact>,
    int_consts: HashMap<String, i64>,
    class_fields: HashMap<String, HashMap<String, ArrayFact>>,
    func_returns: HashMap<String, Vec<Node<'t>>>,
    known_vars: RefCell<HashMap<(usize, String), ArrayFact>>,
}

impl<'t> Arrays<'t> {
    /// Indexes top-level type aliases, integer constants, class field annotations, and
    /// same-file return expressions for `root`.
    pub(crate) fn new(root: &'t Root) -> Self {
        let mut arrays = Self {
            numpy: LibraryNames::new(NUMPY),
            binders: Binders::default(),
            type_aliases: HashMap::new(),
            int_consts: HashMap::new(),
            class_fields: HashMap::new(),
            func_returns: HashMap::new(),
            known_vars: RefCell::new(HashMap::new()),
        };
        arrays.index_module(&root.root());
        arrays
    }

    /// Checks whether `usage` satisfies every constraint in `req`.
    pub(crate) fn holds(
        &self,
        usage: &Node<'t>,
        req: &ArrayReq,
        env: &MetaVarEnv<'t, StrDoc<SupportLang>>,
    ) -> bool {
        if req.pure && !self.is_pure(usage) {
            return false;
        }
        let Some(statement) = names::statement_around(usage.clone()) else {
            return false;
        };
        let fact = self.fact_of(usage, &statement, 0);
        if req.array && !fact.is_array {
            return false;
        }
        if req.sequence && !(fact.is_sequence || fact.is_array) {
            return false;
        }
        if let Some(dtype) = req.dtype
            && !fact.dtype.is_some_and(|got| got.satisfies(dtype))
        {
            return false;
        }
        if !req.any_dtype.is_empty()
            && !fact
                .dtype
                .is_some_and(|got| req.any_dtype.iter().any(|want| got.satisfies(*want)))
        {
            return false;
        }
        if req.scalar && (fact.is_array || fact.ndim != Some(0)) {
            return false;
        }
        if let Some(ndim) = req.ndim
            && fact.ndim != Some(ndim)
        {
            return false;
        }
        if req.finite && !fact.finite {
            return false;
        }
        if let Some(index_spec) = req.guarded_index.as_deref()
            && !self.has_guarded_index(usage, &statement, index_spec, env)
        {
            return false;
        }
        true
    }

    fn index_module(&mut self, module: &Node<'t>) {
        for stmt in module.named_children() {
            match stmt.kind().as_ref() {
                "type_alias_statement" => self.index_type_alias(&stmt),
                "expression_statement" => {
                    if let Some(assign) = stmt.named_children().next()
                        && assign.kind() == "assignment"
                    {
                        self.index_top_assignment(&assign);
                    }
                }
                "function_definition" => self.index_function(&stmt),
                "decorated_definition" => {
                    for child in stmt.named_children() {
                        match child.kind().as_ref() {
                            "function_definition" => self.index_function(&child),
                            "class_definition" => self.index_class(&child),
                            _ => {}
                        }
                    }
                }
                "class_definition" => self.index_class(&stmt),
                _ => {}
            }
        }
    }

    fn index_type_alias(&mut self, stmt: &Node<'t>) {
        let mut types = stmt.named_children();
        let Some(lhs) = types.next() else {
            return;
        };
        let Some(rhs) = types.next() else {
            return;
        };
        let name = lhs.text().into_owned();
        if let Some(fact) = self.fact_from_type_text(&rhs.text()) {
            self.type_aliases.insert(name, fact);
        }
    }

    fn index_top_assignment(&mut self, assign: &Node<'t>) {
        let Some(left) = assign.field("left") else {
            return;
        };
        let Some(right) = assign.field("right") else {
            return;
        };
        if left.kind() != "identifier" {
            return;
        }
        let name = left.text().into_owned();
        if let Some(val) = parse_int_literal(&right) {
            self.int_consts.insert(name, val);
            return;
        }
        if let Some(fact) = self.fact_from_type_text(&right.text()) {
            self.type_aliases.insert(name, fact);
        }
    }

    fn index_function(&mut self, func: &Node<'t>) {
        let Some(name) = func.field("name") else {
            return;
        };
        let Some(body) = func.field("body") else {
            return;
        };
        let mut returns = Vec::new();
        collect_direct_returns(&body, &mut returns);
        if !returns.is_empty() {
            self.func_returns
                .entry(name.text().into_owned())
                .or_default()
                .extend(returns);
        }
    }

    fn index_class(&mut self, class: &Node<'t>) {
        let Some(class_name) = class.field("name") else {
            return;
        };
        let Some(body) = class.field("body") else {
            return;
        };
        let mut fields = HashMap::new();
        for stmt in body.named_children() {
            match stmt.kind().as_ref() {
                "expression_statement" => {
                    if let Some(assign) = stmt.named_children().next()
                        && assign.kind() == "assignment"
                        && let Some(left) = assign.field("left")
                        && left.kind() == "identifier"
                        && let Some(ty) = assign.field("type")
                        && let Some(fact) = self.fact_from_annotation(&ty)
                    {
                        fields.insert(left.text().into_owned(), fact);
                    }
                }
                "function_definition" => self.index_function(&stmt),
                "decorated_definition" => {
                    for child in stmt.named_children() {
                        if child.kind() == "function_definition" {
                            self.index_function(&child);
                        }
                    }
                }
                _ => {}
            }
        }
        if !fields.is_empty() {
            self.class_fields
                .insert(class_name.text().into_owned(), fields);
        }
    }

    fn fact_from_annotation(&self, node: &Node<'t>) -> Option<ArrayFact> {
        let text = node.text();
        let trimmed = text.trim();
        if let Some(fact) = self.type_aliases.get(trimmed) {
            return Some(*fact);
        }
        self.fact_from_type_text(trimmed)
    }

    fn fact_from_type_text(&self, text: &str) -> Option<ArrayFact> {
        let cleaned: String = text.chars().filter(|c| !c.is_whitespace()).collect();
        if let Some(fact) = self.type_aliases.get(cleaned.as_str()) {
            return Some(*fact);
        }
        if let Some(inner) = cleaned
            .strip_prefix("NDArray[")
            .or_else(|| cleaned.strip_prefix("npt.NDArray["))
            .or_else(|| cleaned.strip_prefix("np.typing.NDArray["))
            .or_else(|| cleaned.strip_prefix("numpy.typing.NDArray["))
            .and_then(|s| s.strip_suffix(']'))
        {
            let dtype = dtype_from_token(inner);
            return Some(ArrayFact {
                is_array: true,
                is_sequence: true,
                dtype,
                ndim: None,
                finite: false,
            });
        }
        let seq_inner = cleaned
            .strip_prefix("tuple[")
            .or_else(|| cleaned.strip_prefix("list["))
            .or_else(|| cleaned.strip_prefix("Sequence["))
            .or_else(|| cleaned.strip_prefix("collections.abc.Sequence["))
            .or_else(|| cleaned.strip_prefix("typing.Sequence["))
            .and_then(|s| s.strip_suffix(']'))?;
        let first = seq_inner.split(',').next().unwrap_or("");
        Some(ArrayFact {
            is_array: false,
            is_sequence: true,
            dtype: dtype_from_token(first),
            ndim: None,
            finite: false,
        })
    }

    /// Infers static [`ArrayFact`] for `expr` evaluated at `statement`.
    pub(crate) fn fact_of(&self, expr: &Node<'t>, statement: &Node<'t>, depth: usize) -> ArrayFact {
        if depth >= MAX_PROOF_DEPTH {
            return ArrayFact::default();
        }
        match expr.kind().as_ref() {
            "parenthesized_expression" => expr
                .named_children()
                .next()
                .map_or_else(ArrayFact::default, |inner| {
                    self.fact_of(&inner, statement, depth + 1)
                }),
            "comparison_operator" | "boolean_operator" | "not_operator" => {
                let any_array = expr
                    .named_children()
                    .any(|ch| self.fact_of(&ch, statement, depth + 1).is_array);
                ArrayFact {
                    is_array: any_array,
                    is_sequence: false,
                    dtype: Some(Dtype::Bool),
                    ndim: None,
                    finite: true,
                }
            }
            "true" | "false" => ArrayFact {
                is_array: false,
                is_sequence: false,
                dtype: Some(Dtype::Bool),
                ndim: Some(0),
                finite: true,
            },
            "integer" => ArrayFact {
                is_array: false,
                is_sequence: false,
                dtype: Some(Dtype::Int),
                ndim: Some(0),
                finite: true,
            },
            "float" => ArrayFact {
                is_array: false,
                is_sequence: false,
                dtype: Some(Dtype::Float64),
                ndim: Some(0),
                finite: true,
            },
            "list" | "tuple" | "list_comprehension" => ArrayFact {
                is_sequence: true,
                ..ArrayFact::default()
            },
            "unary_operator" => self.fact_of_unary(expr, statement, depth),
            "binary_operator" => self.fact_of_binary(expr, statement, depth),
            "identifier" => self.fact_of_identifier(statement, &expr.text(), depth),
            "attribute" => self.fact_of_attribute(expr, statement, depth),
            "subscript" => self.fact_of_subscript(expr, statement, depth),
            "call" => self.fact_of_call(expr, statement, depth),
            _ => ArrayFact::default(),
        }
    }

    fn fact_of_unary(&self, expr: &Node<'t>, statement: &Node<'t>, depth: usize) -> ArrayFact {
        let Some(op) = expr.field("operator") else {
            return ArrayFact::default();
        };
        let Some(arg) = expr.field("argument") else {
            return ArrayFact::default();
        };
        let inner = self.fact_of(&arg, statement, depth + 1);
        match op.text().as_ref() {
            "~" if inner.dtype == Some(Dtype::Bool) => inner,
            "+" | "-" if inner.dtype.is_some_and(|d| d.satisfies(Dtype::Real)) => inner,
            _ => ArrayFact::default(),
        }
    }

    fn fact_of_binary(&self, expr: &Node<'t>, statement: &Node<'t>, depth: usize) -> ArrayFact {
        let (Some(left), Some(op), Some(right)) = (
            expr.field("left"),
            expr.field("operator"),
            expr.field("right"),
        ) else {
            return ArrayFact::default();
        };
        let lf = self.fact_of(&left, statement, depth + 1);
        let rf = self.fact_of(&right, statement, depth + 1);
        match op.text().as_ref() {
            "&" | "|" | "^" if lf.dtype == Some(Dtype::Bool) && rf.dtype == Some(Dtype::Bool) => {
                ArrayFact {
                    is_array: lf.is_array || rf.is_array,
                    is_sequence: false,
                    dtype: Some(Dtype::Bool),
                    ndim: combine_broadcast_ndim(lf, rf),
                    finite: true,
                }
            }
            "+" | "-" | "*" | "/" | "**" | "%" | "//" => {
                if op.text() == "*"
                    && ((lf.is_sequence && !lf.is_array && rf.dtype == Some(Dtype::Int))
                        || (rf.is_sequence && !rf.is_array && lf.dtype == Some(Dtype::Int)))
                {
                    return ArrayFact {
                        is_sequence: true,
                        ..ArrayFact::default()
                    };
                }
                let dtype = combine_arith_dtype(lf.dtype, rf.dtype, op.text().as_ref());
                ArrayFact {
                    is_array: lf.is_array || rf.is_array,
                    is_sequence: lf.is_array || rf.is_array,
                    dtype,
                    ndim: combine_broadcast_ndim(lf, rf),
                    finite: lf.finite && rf.finite && matches!(op.text().as_ref(), "+" | "-" | "*"),
                }
            }
            "@" => {
                let dtype = combine_arith_dtype(lf.dtype, rf.dtype, "*");
                let ndim = match (lf.ndim, rf.ndim) {
                    (Some(2), Some(2)) => Some(2),
                    (Some(2), Some(1)) | (Some(1), Some(2)) => Some(1),
                    (Some(1), Some(1)) => Some(0),
                    _ => None,
                };
                ArrayFact {
                    is_array: lf.is_array || rf.is_array,
                    is_sequence: false,
                    dtype,
                    ndim,
                    finite: lf.finite && rf.finite,
                }
            }
            _ => ArrayFact::default(),
        }
    }

    fn fact_of_identifier(&self, statement: &Node<'t>, name: &str, depth: usize) -> ArrayFact {
        let key = (statement.node_id(), name.to_owned());
        if let Some(cached) = self.known_vars.borrow().get(&key) {
            return *cached;
        }
        let mut fact = self.compute_identifier_fact(statement, name, depth);
        if fact.ndim.is_none()
            && let Some(guarded_ndim) = self.dominating_ndim_guard(statement, name)
        {
            fact.ndim = Some(guarded_ndim);
        }
        self.known_vars.borrow_mut().insert(key, fact);
        fact
    }

    fn compute_identifier_fact(&self, statement: &Node<'t>, name: &str, depth: usize) -> ArrayFact {
        if let Some(origin) = self.binders.origin_before(statement, name) {
            let ann = origin
                .annotation
                .and_then(|hint| self.fact_from_annotation(&hint))
                .unwrap_or_default();
            let rhs = match origin.binding {
                Binding::Assigned(Some(value)) => names::statement_around(value.clone())
                    .map_or_default(|binder| self.fact_of(&value, &binder, depth + 1)),
                _ => ArrayFact::default(),
            };
            return merge_facts(ann, rhs);
        }
        if let Some((slot, rhs, binder)) = tuple_binding_before(statement, name) {
            return self.fact_of_tuple_slot(&rhs, slot, &binder, depth + 1);
        }
        ArrayFact::default()
    }

    fn fact_of_tuple_slot(
        &self,
        rhs: &Node<'t>,
        slot: usize,
        binder: &Node<'t>,
        depth: usize,
    ) -> ArrayFact {
        if depth >= MAX_PROOF_DEPTH {
            return ArrayFact::default();
        }
        if rhs.kind() == "tuple" {
            return rhs
                .named_children()
                .nth(slot)
                .map_or_else(ArrayFact::default, |elem| {
                    self.fact_of(&elem, binder, depth + 1)
                });
        }
        if rhs.kind() != "call" {
            return ArrayFact::default();
        }
        if let Some(np_name) = self.numpy_call_path(rhs) {
            return self.fact_of_numpy_tuple_call(&np_name, rhs, slot, binder, depth);
        }
        if let Some(callee) = rhs.field("function") {
            let func_name = match callee.kind().as_ref() {
                "identifier" => Some(callee.text().into_owned()),
                "attribute" if callee.field("object").is_some_and(|o| o.text() == "self") => {
                    callee.field("attribute").map(|a| a.text().into_owned())
                }
                _ => None,
            };
            if func_name.as_deref() == Some("validate_data") {
                let explicit_dtype =
                    syntax::keyword_arg(rhs, "dtype").and_then(|d| dtype_from_token(&d.text()));
                if let Some(dt) = explicit_dtype {
                    return match slot {
                        0 => ArrayFact {
                            is_array: true,
                            is_sequence: false,
                            dtype: Some(dt),
                            ndim: Some(2),
                            finite: false,
                        },
                        1 => ArrayFact {
                            is_array: true,
                            is_sequence: false,
                            dtype: Some(dt),
                            ndim: Some(1),
                            finite: false,
                        },
                        _ => ArrayFact::default(),
                    };
                }
            }
            if let Some(fname) = func_name
                && let Some(returns) = self.func_returns.get(&fname)
            {
                return self.fact_from_returned_slot(returns, slot, depth);
            }
        }
        ArrayFact::default()
    }

    fn fact_of_numpy_tuple_call(
        &self,
        np_name: &str,
        call: &Node<'t>,
        slot: usize,
        binder: &Node<'t>,
        depth: usize,
    ) -> ArrayFact {
        if np_name == "linalg.lstsq" {
            let a_fact =
                first_positional_arg(call).map_or_default(|a| self.fact_of(&a, binder, depth + 1));
            let b_fact =
                nth_positional_arg(call, 1).map_or_default(|b| self.fact_of(&b, binder, depth + 1));
            let dtype = combine_arith_dtype(a_fact.dtype, b_fact.dtype, "*");
            return match slot {
                0 => ArrayFact {
                    is_array: true,
                    is_sequence: false,
                    dtype,
                    ndim: b_fact.ndim,
                    finite: false,
                },
                2 => ArrayFact {
                    is_array: false,
                    is_sequence: false,
                    dtype: Some(Dtype::Int),
                    ndim: Some(0),
                    finite: true,
                },
                _ => ArrayFact::default(),
            };
        }
        if np_name == "linalg.eigh" {
            let arg0 = first_positional_arg(call);
            let arg_fact = arg0.map_or_default(|a| self.fact_of(&a, binder, depth + 1));
            if arg_fact.ndim == Some(2) {
                return match slot {
                    0 => ArrayFact {
                        is_array: true,
                        is_sequence: false,
                        dtype: Some(Dtype::RealFloat),
                        ndim: Some(1),
                        finite: false,
                    },
                    1 => ArrayFact {
                        is_array: true,
                        is_sequence: false,
                        dtype: Some(Dtype::RealFloat),
                        ndim: Some(2),
                        finite: false,
                    },
                    _ => ArrayFact::default(),
                };
            }
        }
        ArrayFact::default()
    }

    fn fact_from_returned_slot(
        &self,
        returns: &[Node<'t>],
        slot: usize,
        depth: usize,
    ) -> ArrayFact {
        let mut combined: Option<ArrayFact> = None;
        for ret in returns {
            let Some(ret_stmt) = names::statement_around(ret.clone()) else {
                return ArrayFact::default();
            };
            let elem = match ret.kind().as_ref() {
                "tuple" | "expression_list" => ret.named_children().nth(slot),
                _ => None,
            };
            let Some(elem) = elem else {
                return ArrayFact::default();
            };
            let f = self.fact_of(&elem, &ret_stmt, depth + 1);
            combined = Some(match combined {
                None => f,
                Some(prev) => intersect_facts(prev, f),
            });
        }
        combined.unwrap_or_default()
    }

    fn fact_of_attribute(&self, expr: &Node<'t>, statement: &Node<'t>, depth: usize) -> ArrayFact {
        let Some(obj) = expr.field("object") else {
            return ArrayFact::default();
        };
        let Some(attr) = expr.field("attribute") else {
            return ArrayFact::default();
        };
        let attr_name = attr.text();
        if attr_name == "T" {
            let base = self.fact_of(&obj, statement, depth + 1);
            if base.is_array {
                return base;
            }
        }
        if attr_name == "size" || attr_name == "ndim" {
            return ArrayFact {
                is_array: false,
                is_sequence: false,
                dtype: Some(Dtype::Int),
                ndim: Some(0),
                finite: true,
            };
        }
        if obj.kind() == "identifier"
            && let Some(origin) = self.binders.origin_before(statement, &obj.text())
            && let Some(ann) = origin.annotation
        {
            let type_name = ann.text();
            if let Some(fields) = self.class_fields.get(type_name.trim())
                && let Some(fact) = fields.get(attr_name.as_ref())
            {
                return *fact;
            }
        }
        ArrayFact::default()
    }

    fn fact_of_subscript(&self, expr: &Node<'t>, statement: &Node<'t>, depth: usize) -> ArrayFact {
        let Some(value) = expr.field("value") else {
            return ArrayFact::default();
        };
        if value.kind() == "attribute"
            && value
                .field("attribute")
                .is_some_and(|a| a.text() == "shape")
        {
            return ArrayFact {
                is_array: false,
                is_sequence: false,
                dtype: Some(Dtype::Int),
                ndim: Some(0),
                finite: true,
            };
        }
        let base = self.fact_of(&value, statement, depth + 1);
        if base.is_array
            && base.ndim == Some(1)
            && let Some(index) = expr.field("subscript")
            && index.kind() != "slice"
            && matches!(
                self.fact_of(&index, statement, depth + 1),
                ArrayFact {
                    is_array: false,
                    dtype: Some(Dtype::Int),
                    ndim: Some(0),
                    ..
                }
            )
        {
            return ArrayFact {
                is_array: false,
                is_sequence: false,
                dtype: base.dtype,
                ndim: Some(0),
                finite: base.finite,
            };
        }
        if base.is_array {
            return ArrayFact {
                is_array: true,
                is_sequence: false,
                dtype: base.dtype,
                ndim: None,
                finite: base.finite,
            };
        }
        ArrayFact::default()
    }

    fn fact_of_call(&self, call: &Node<'t>, statement: &Node<'t>, depth: usize) -> ArrayFact {
        if let Some(np_name) = self.numpy_call_path(call) {
            return self.fact_of_numpy_call(&np_name, call, statement, depth);
        }
        let Some(callee) = call.field("function") else {
            return ArrayFact::default();
        };
        if callee.kind() == "attribute"
            && let Some(obj) = callee.field("object")
            && let Some(method) = callee.field("attribute")
        {
            let m = self.fact_of_method_call(&obj, &method.text(), call, statement, depth);
            if m.is_array || m.dtype.is_some() {
                return m;
            }
            if obj.text() == "self"
                && let Some(returns) = self.func_returns.get(method.text().as_ref())
            {
                return self.fact_from_returns(returns, depth);
            }
        }
        if callee.kind() == "identifier" {
            let fname = callee.text();
            match fname.as_ref() {
                "tuple" | "list" => {
                    return ArrayFact {
                        is_sequence: true,
                        ..ArrayFact::default()
                    };
                }
                "int" | "len" => {
                    return ArrayFact {
                        is_array: false,
                        is_sequence: false,
                        dtype: Some(Dtype::Int),
                        ndim: Some(0),
                        finite: true,
                    };
                }
                "float" => {
                    return ArrayFact {
                        is_array: false,
                        is_sequence: false,
                        dtype: Some(Dtype::Float64),
                        ndim: Some(0),
                        finite: false,
                    };
                }
                "min" | "max" => {
                    if let Some(args) = call.field("arguments") {
                        let mut acc: Option<Dtype> = None;
                        let mut all_scalar_real = false;
                        for arg in args.named_children() {
                            let f = self.fact_of(&arg, statement, depth + 1);
                            if f.ndim != Some(0) {
                                all_scalar_real = false;
                                break;
                            }
                            let Some(dt) = f.dtype else {
                                all_scalar_real = false;
                                break;
                            };
                            if !dt.satisfies(Dtype::Real) {
                                all_scalar_real = false;
                                break;
                            }
                            acc = Some(match acc {
                                None => dt,
                                Some(prev) => combine_arith_dtype(Some(prev), Some(dt), "+")
                                    .unwrap_or(Dtype::Real),
                            });
                            all_scalar_real = true;
                        }
                        if all_scalar_real {
                            return ArrayFact {
                                is_array: false,
                                is_sequence: false,
                                dtype: acc,
                                ndim: Some(0),
                                finite: false,
                            };
                        }
                    }
                }
                _ => {}
            }
            if let Some(returns) = self.func_returns.get(fname.as_ref()) {
                return self.fact_from_returns(returns, depth);
            }
        }
        ArrayFact::default()
    }

    fn fact_of_numpy_call(
        &self,
        name: &str,
        call: &Node<'t>,
        statement: &Node<'t>,
        depth: usize,
    ) -> ArrayFact {
        if BOOL_NUMPY_UFUNCS.contains(&name) {
            return ArrayFact {
                is_array: true,
                is_sequence: false,
                dtype: Some(Dtype::Bool),
                ndim: first_positional_arg(call)
                    .and_then(|a| self.fact_of(&a, statement, depth + 1).ndim),
                finite: true,
            };
        }
        if PURE_ELEMENTWISE_NUMPY.contains(&name) {
            let arg0 = first_positional_arg(call)
                .map_or_default(|a| self.fact_of(&a, statement, depth + 1));
            let dtype = match arg0.dtype {
                Some(Dtype::Float64) => Some(Dtype::Float64),
                Some(Dtype::RealFloat | Dtype::Int | Dtype::Real) => Some(Dtype::RealFloat),
                _ => None,
            };
            return ArrayFact {
                is_array: arg0.is_array,
                is_sequence: false,
                dtype,
                ndim: arg0.ndim,
                finite: false,
            };
        }
        self.fact_of_numpy_constructor(name, call, statement, depth)
    }

    fn fact_of_numpy_constructor(
        &self,
        name: &str,
        call: &Node<'t>,
        statement: &Node<'t>,
        depth: usize,
    ) -> ArrayFact {
        let explicit_dtype =
            syntax::keyword_arg(call, "dtype").and_then(|d| dtype_from_token(&d.text()));
        match name {
            "zeros" | "ones" | "empty" => {
                let ndim = first_positional_arg(call)
                    .as_ref()
                    .and_then(ndim_from_shape_arg);
                ArrayFact {
                    is_array: true,
                    is_sequence: false,
                    dtype: explicit_dtype.or(Some(Dtype::Float64)),
                    ndim,
                    finite: matches!(name, "zeros" | "ones"),
                }
            }
            "full" => {
                let ndim = first_positional_arg(call)
                    .as_ref()
                    .and_then(ndim_from_shape_arg);
                let fill_dtype = nth_positional_arg(call, 1)
                    .and_then(|v| self.fact_of(&v, statement, depth + 1).dtype);
                ArrayFact {
                    is_array: true,
                    is_sequence: false,
                    dtype: explicit_dtype.or(fill_dtype),
                    ndim,
                    finite: false,
                }
            }
            "eye" | "identity" => ArrayFact {
                is_array: true,
                is_sequence: false,
                dtype: explicit_dtype.or(Some(Dtype::Float64)),
                ndim: Some(2),
                finite: true,
            },
            "triu" | "tril" => {
                let base = first_positional_arg(call)
                    .map_or_default(|a| self.fact_of(&a, statement, depth + 1));
                ArrayFact {
                    is_array: true,
                    is_sequence: false,
                    dtype: base.dtype,
                    ndim: base.ndim.or(Some(2)),
                    finite: base.finite,
                }
            }
            "arange" | "linspace" => ArrayFact {
                is_array: true,
                is_sequence: false,
                dtype: explicit_dtype.or(Some(if name == "linspace" {
                    Dtype::Float64
                } else {
                    Dtype::Real
                })),
                ndim: Some(1),
                finite: true,
            },
            "append" => {
                let axis = syntax::keyword_arg(call, "axis");
                let base = first_positional_arg(call)
                    .map_or_default(|a| self.fact_of(&a, statement, depth + 1));
                ArrayFact {
                    is_array: true,
                    is_sequence: false,
                    dtype: base.dtype,
                    ndim: if axis.is_none() { Some(1) } else { base.ndim },
                    finite: false,
                }
            }
            "column_stack" | "linalg.inv" | "linalg.pinv" => ArrayFact {
                is_array: true,
                is_sequence: false,
                dtype: Some(Dtype::RealFloat),
                ndim: Some(2),
                finite: false,
            },
            "array" | "asarray" | "atleast_1d" => {
                let arg0 = first_positional_arg(call);
                let lit_ndim = arg0.as_ref().and_then(ndim_from_list_literal);
                let base_fact = arg0
                    .as_ref()
                    .map_or_default(|a| self.fact_of(a, statement, depth + 1));
                ArrayFact {
                    is_array: true,
                    is_sequence: false,
                    dtype: explicit_dtype.or(base_fact.dtype),
                    ndim: lit_ndim.or(base_fact.ndim),
                    finite: false,
                }
            }
            _ => ArrayFact::default(),
        }
    }

    fn fact_of_method_call(
        &self,
        obj: &Node<'t>,
        method: &str,
        call: &Node<'t>,
        statement: &Node<'t>,
        depth: usize,
    ) -> ArrayFact {
        match method {
            "toarray" | "todense" => ArrayFact {
                is_array: true,
                is_sequence: false,
                dtype: Some(Dtype::RealFloat),
                ndim: Some(2),
                finite: false,
            },
            "astype" => {
                let base = self.fact_of(obj, statement, depth + 1);
                let dt = first_positional_arg(call).and_then(|a| dtype_from_token(&a.text()));
                ArrayFact {
                    is_array: base.is_array,
                    is_sequence: false,
                    dtype: dt,
                    ndim: base.ndim,
                    finite: false,
                }
            }
            "copy" => self.fact_of(obj, statement, depth + 1),
            "ravel" | "flatten" => {
                let base = self.fact_of(obj, statement, depth + 1);
                ArrayFact {
                    is_array: base.is_array,
                    is_sequence: false,
                    dtype: base.dtype,
                    ndim: Some(1),
                    finite: base.finite,
                }
            }
            "standard_normal" | "normal" | "uniform" | "random" => {
                let ndim = first_positional_arg(call)
                    .as_ref()
                    .and_then(ndim_from_shape_arg);
                ArrayFact {
                    is_array: ndim.is_some(),
                    is_sequence: false,
                    dtype: Some(Dtype::RealFloat),
                    ndim,
                    finite: false,
                }
            }
            _ => ArrayFact::default(),
        }
    }

    /// Returns the `NumPy` attribute path (e.g. `"where"`, `"linalg.eigh"`) when `call` calls a
    /// function bound to an import of `numpy`.
    fn numpy_call_path(&self, call: &Node<'t>) -> Option<String> {
        let func = call.field("function")?;
        let mut parts = Vec::new();
        let mut cursor = func;
        while cursor.kind() == "attribute" {
            parts.push(cursor.field("attribute")?.text().into_owned());
            cursor = cursor.field("object")?;
        }
        if cursor.kind() != "identifier" || !self.numpy.binds(&cursor) {
            return None;
        }
        if parts.is_empty() {
            return Some(cursor.text().into_owned());
        }
        parts.reverse();
        Some(parts.join("."))
    }

    /// Whitelist purity check: true only when evaluating `node` has no side effects and
    /// produces the same value if evaluated once or twice.
    pub(crate) fn is_pure(&self, node: &Node<'t>) -> bool {
        match node.kind().as_ref() {
            "identifier" | "integer" | "float" | "true" | "false" | "none" | "string" => true,
            "parenthesized_expression"
            | "unary_operator"
            | "binary_operator"
            | "comparison_operator"
            | "boolean_operator"
            | "not_operator"
            | "tuple"
            | "list"
            | "slice" => node.named_children().all(|child| self.is_pure(&child)),
            "attribute" => node.field("object").is_some_and(|obj| self.is_pure(&obj)),
            "subscript" => {
                node.field("value").is_some_and(|v| self.is_pure(&v))
                    && node.field_children("subscript").all(|s| self.is_pure(&s))
            }
            "call" => {
                let Some(np_name) = self.numpy_call_path(node) else {
                    return false;
                };
                let allowed = PURE_ELEMENTWISE_NUMPY.contains(&np_name.as_str())
                    || BOOL_NUMPY_UFUNCS.contains(&np_name.as_str())
                    || np_name == "where";
                allowed
                    && node.field("arguments").is_some_and(|args| {
                        args.named_children().all(|arg| {
                            if arg.kind() == "keyword_argument" {
                                arg.field("value").is_some_and(|v| self.is_pure(&v))
                            } else {
                                self.is_pure(&arg)
                            }
                        })
                    })
            }
            _ => false,
        }
    }

    /// Checks whether a dominating early-exit guard proves `usage` has enough elements for
    /// `index_spec` (such as `-$K` or `$K`).
    fn has_guarded_index(
        &self,
        usage: &Node<'t>,
        statement: &Node<'t>,
        index_spec: &str,
        env: &MetaVarEnv<'t, StrDoc<SupportLang>>,
    ) -> bool {
        if usage.kind() != "identifier" {
            return false;
        }
        let Some(index_val) = resolve_index_spec(index_spec, env) else {
            return false;
        };
        let required = if index_val < 0 {
            index_val.unsigned_abs()
        } else {
            index_val.unsigned_abs().saturating_add(1)
        };
        let target_name = usage.text();
        let mut cursor = statement.clone();
        loop {
            for prev in cursor.prev_all() {
                if prev.kind() == "if_statement"
                    && if_body_always_exits(&prev)
                    && let Some(cond) = prev.field("condition")
                    && self.condition_guards_min_len(&cond, &target_name, required)
                {
                    return true;
                }
            }
            let Some(parent_block) = cursor.parent() else {
                break;
            };
            let Some(owner) = parent_block.parent() else {
                break;
            };
            if owner.kind() == "function_definition" || owner.kind() == "module" {
                break;
            }
            let Some(outer) = names::statement_around(owner) else {
                break;
            };
            cursor = outer;
        }
        false
    }

    fn condition_guards_min_len(&self, cond: &Node<'t>, name: &str, required: u64) -> bool {
        match cond.kind().as_ref() {
            "parenthesized_expression" => cond
                .named_children()
                .next()
                .is_some_and(|inner| self.condition_guards_min_len(&inner, name, required)),
            "boolean_operator" => {
                cond.field("operator").is_some_and(|op| op.text() == "or")
                    && (cond
                        .field("left")
                        .is_some_and(|l| self.condition_guards_min_len(&l, name, required))
                        || cond
                            .field("right")
                            .is_some_and(|r| self.condition_guards_min_len(&r, name, required)))
            }
            "comparison_operator" => {
                let mut named = cond.named_children();
                let (Some(lhs), Some(rhs)) = (named.next(), named.next()) else {
                    return false;
                };
                if named.next().is_some() {
                    return false;
                }
                let op = cond
                    .children()
                    .find(|ch| !ch.is_named())
                    .map(|ch| ch.text().into_owned());
                let Some(op) = op else {
                    return false;
                };
                if is_len_of(&lhs, name)
                    && let Some(bound) = self.eval_const_int(&rhs)
                    && bound >= 0
                {
                    let b = bound.unsigned_abs();
                    return match op.as_str() {
                        "<" => b >= required,
                        "<=" => b.saturating_add(1) >= required,
                        _ => false,
                    };
                }
                if is_len_of(&rhs, name)
                    && let Some(bound) = self.eval_const_int(&lhs)
                    && bound >= 0
                {
                    let b = bound.unsigned_abs();
                    return match op.as_str() {
                        ">" => b >= required,
                        ">=" => b.saturating_add(1) >= required,
                        _ => false,
                    };
                }
                false
            }
            _ => false,
        }
    }

    fn fact_from_returns(&self, returns: &[Node<'t>], depth: usize) -> ArrayFact {
        let mut combined: Option<ArrayFact> = None;
        for ret in returns {
            let Some(ret_stmt) = names::statement_around(ret.clone()) else {
                return ArrayFact::default();
            };
            let f = self.fact_of(ret, &ret_stmt, depth + 1);
            combined = Some(match combined {
                None => f,
                Some(prev) => intersect_facts(prev, f),
            });
        }
        combined.unwrap_or_default()
    }

    fn dominating_ndim_guard(&self, statement: &Node<'t>, name: &str) -> Option<u8> {
        let mut cursor = statement.clone();
        loop {
            for prev in cursor.prev_all() {
                if prev.kind() == "if_statement"
                    && if_body_always_exits(&prev)
                    && let Some(cond) = prev.field("condition")
                    && let Some(ndim) = self.condition_guards_ndim(&cond, name)
                {
                    return Some(ndim);
                }
            }
            let parent_block = cursor.parent()?;
            let owner = parent_block.parent()?;
            if owner.kind() == "function_definition" || owner.kind() == "module" {
                return None;
            }
            cursor = names::statement_around(owner)?;
        }
    }

    fn condition_guards_ndim(&self, cond: &Node<'t>, name: &str) -> Option<u8> {
        match cond.kind().as_ref() {
            "parenthesized_expression" => cond
                .named_children()
                .next()
                .and_then(|inner| self.condition_guards_ndim(&inner, name)),
            "boolean_operator" if cond.field("operator").is_some_and(|op| op.text() == "or") => {
                cond.field("left")
                    .and_then(|l| self.condition_guards_ndim(&l, name))
                    .or_else(|| {
                        cond.field("right")
                            .and_then(|r| self.condition_guards_ndim(&r, name))
                    })
            }
            "comparison_operator" => {
                let mut named = cond.named_children();
                let (lhs, rhs) = (named.next()?, named.next()?);
                if named.next().is_some() {
                    return None;
                }
                let op = cond.children().find(|ch| !ch.is_named())?.text();
                if op != "!=" {
                    return None;
                }
                if is_ndim_of(&lhs, name) {
                    return self.eval_const_int(&rhs).and_then(|v| u8::try_from(v).ok());
                }
                if is_ndim_of(&rhs, name) {
                    return self.eval_const_int(&lhs).and_then(|v| u8::try_from(v).ok());
                }
                None
            }
            _ => None,
        }
    }

    fn eval_const_int(&self, node: &Node<'t>) -> Option<i64> {
        if let Some(v) = parse_int_literal(node) {
            return Some(v);
        }
        if node.kind() == "identifier" {
            return self.int_consts.get(node.text().as_ref()).copied();
        }
        None
    }
}

fn is_ndim_of(node: &Node<'_>, name: &str) -> bool {
    node.kind() == "attribute"
        && node
            .field("object")
            .is_some_and(|o| o.kind() == "identifier" && o.text() == name)
        && node.field("attribute").is_some_and(|a| a.text() == "ndim")
}

fn is_len_of(node: &Node<'_>, name: &str) -> bool {
    match node.kind().as_ref() {
        "attribute" => {
            node.field("object")
                .is_some_and(|o| o.kind() == "identifier" && o.text() == name)
                && node.field("attribute").is_some_and(|a| a.text() == "size")
        }
        "call" => {
            node.field("function").is_some_and(|f| f.text() == "len")
                && first_positional_arg(node)
                    .is_some_and(|a| a.kind() == "identifier" && a.text() == name)
        }
        "subscript" => {
            node.field("value").is_some_and(|v| {
                v.kind() == "attribute"
                    && v.field("object")
                        .is_some_and(|o| o.kind() == "identifier" && o.text() == name)
                    && v.field("attribute").is_some_and(|a| a.text() == "shape")
            }) && node.field("subscript").is_some_and(|s| s.text() == "0")
        }
        _ => false,
    }
}

fn if_body_always_exits(if_stmt: &Node<'_>) -> bool {
    let Some(body) = if_stmt.field("consequence") else {
        return false;
    };
    body.named_children().any(|stmt| {
        matches!(
            stmt.kind().as_ref(),
            "return_statement" | "raise_statement" | "break_statement" | "continue_statement"
        )
    })
}

fn resolve_index_spec(spec: &str, env: &MetaVarEnv<'_, StrDoc<SupportLang>>) -> Option<i64> {
    if let Some(var) = spec.strip_prefix("-$") {
        let matched = env.get_match(var)?;
        let val = parse_int_literal(matched)?;
        return val.checked_neg();
    }
    if let Some(var) = spec.strip_prefix('$') {
        let matched = env.get_match(var)?;
        return parse_int_literal(matched);
    }
    spec.parse::<i64>().ok()
}

fn parse_int_literal(node: &Node<'_>) -> Option<i64> {
    match node.kind().as_ref() {
        "integer" => node.text().replace('_', "").parse::<i64>().ok(),
        "unary_operator" => {
            let op = node.field("operator")?;
            let arg = node.field("argument")?;
            let val = parse_int_literal(&arg)?;
            match op.text().as_ref() {
                "-" => val.checked_neg(),
                "+" => Some(val),
                _ => None,
            }
        }
        _ => None,
    }
}

fn dtype_from_token(raw: &str) -> Option<Dtype> {
    let cleaned = raw.trim().trim_matches(|c| c == '"' || c == '\'');
    let tail = cleaned.rsplit('.').next().unwrap_or(cleaned);
    match tail {
        "bool" | "bool_" => Some(Dtype::Bool),
        "int" | "int8" | "int16" | "int32" | "int64" | "uint8" | "uint16" | "uint32" | "uint64"
        | "intp" | "uintp" | "integer" | "i1" | "i2" | "i4" | "i8" | "u1" | "u2" | "u4" | "u8" => {
            Some(Dtype::Int)
        }
        "float" | "float64" | "double" | "f8" => Some(Dtype::Float64),
        "float16" | "float32" | "single" | "floating" | "f2" | "f4" => Some(Dtype::RealFloat),
        _ => None,
    }
}

fn combine_arith_dtype(left: Option<Dtype>, right: Option<Dtype>, op: &str) -> Option<Dtype> {
    match (left, right) {
        (Some(Dtype::Float64), Some(Dtype::Float64 | Dtype::Int))
        | (Some(Dtype::Int), Some(Dtype::Float64)) => Some(Dtype::Float64),
        (
            Some(Dtype::RealFloat | Dtype::Float64),
            Some(Dtype::RealFloat | Dtype::Float64 | Dtype::Int | Dtype::Real),
        )
        | (Some(Dtype::Int | Dtype::Real), Some(Dtype::RealFloat | Dtype::Float64)) => {
            Some(Dtype::RealFloat)
        }
        (Some(Dtype::Int), Some(Dtype::Int)) => {
            if op == "/" {
                Some(Dtype::Float64)
            } else {
                Some(Dtype::Int)
            }
        }
        (Some(Dtype::Real), Some(Dtype::Int | Dtype::Real))
        | (Some(Dtype::Int), Some(Dtype::Real)) => Some(Dtype::Real),
        _ => None,
    }
}

fn combine_broadcast_ndim(left: ArrayFact, right: ArrayFact) -> Option<u8> {
    match (left.ndim, right.ndim) {
        (Some(a), Some(0)) => Some(a),
        (Some(0), Some(b)) => Some(b),
        (Some(a), Some(b)) if a == b => Some(a),
        _ => None,
    }
}

fn merge_facts(a: ArrayFact, b: ArrayFact) -> ArrayFact {
    ArrayFact {
        is_array: a.is_array || b.is_array,
        is_sequence: a.is_sequence || b.is_sequence,
        dtype: b.dtype.or(a.dtype),
        ndim: b.ndim.or(a.ndim),
        finite: a.finite || b.finite,
    }
}

fn intersect_facts(a: ArrayFact, b: ArrayFact) -> ArrayFact {
    ArrayFact {
        is_array: a.is_array && b.is_array,
        is_sequence: a.is_sequence && b.is_sequence,
        dtype: if a.dtype == b.dtype { a.dtype } else { None },
        ndim: if a.ndim == b.ndim { a.ndim } else { None },
        finite: a.finite && b.finite,
    }
}

fn first_positional_arg<'t>(call: &Node<'t>) -> Option<Node<'t>> {
    nth_positional_arg(call, 0)
}

fn nth_positional_arg<'t>(call: &Node<'t>, idx: usize) -> Option<Node<'t>> {
    call.field("arguments")?
        .named_children()
        .filter(|arg| {
            !matches!(
                arg.kind().as_ref(),
                "keyword_argument" | "list_splat" | "dictionary_splat" | "comment"
            )
        })
        .nth(idx)
}

fn ndim_from_shape_arg(arg: &Node<'_>) -> Option<u8> {
    match arg.kind().as_ref() {
        "tuple" | "list" => u8::try_from(arg.named_children().count()).ok(),
        "integer" | "identifier" | "binary_operator" | "attribute" | "call" => Some(1),
        _ => None,
    }
}

fn ndim_from_list_literal(arg: &Node<'_>) -> Option<u8> {
    if arg.kind() != "list" && arg.kind() != "tuple" {
        return None;
    }
    let first = arg.named_children().next()?;
    if first.kind() == "list" || first.kind() == "tuple" {
        let inner = first.named_children().next();
        if inner.is_some_and(|n| n.kind() == "list" || n.kind() == "tuple") {
            Some(3)
        } else {
            Some(2)
        }
    } else {
        Some(1)
    }
}

fn collect_direct_returns<'t>(block: &Node<'t>, out: &mut Vec<Node<'t>>) {
    for child in block.named_children() {
        match child.kind().as_ref() {
            "function_definition" | "class_definition" => {}
            "return_statement" => {
                if let Some(expr) = child.named_children().next() {
                    out.push(expr);
                }
            }
            _ => collect_direct_returns(&child, out),
        }
    }
}

fn tuple_binding_before<'t>(
    statement: &Node<'t>,
    name: &str,
) -> Option<(usize, Node<'t>, Node<'t>)> {
    let mut cursor = statement.clone();
    loop {
        for earlier in cursor.prev_all() {
            if let Some(found) = unpack_slot(&earlier, name) {
                return Some((found.0, found.1, earlier));
            }
        }
        let parent = cursor.parent()?;
        let owner = parent.parent()?;
        if owner.kind() == "function_definition" || owner.kind() == "module" {
            return None;
        }
        cursor = names::statement_around(owner)?;
    }
}

fn unpack_slot<'t>(stmt: &Node<'t>, name: &str) -> Option<(usize, Node<'t>)> {
    if stmt.kind() != "expression_statement" {
        return None;
    }
    let assign = stmt.named_children().next()?;
    if assign.kind() != "assignment" {
        return None;
    }
    let left = assign.field("left")?;
    let right = assign.field("right")?;
    if !matches!(left.kind().as_ref(), "pattern_list" | "tuple_pattern") {
        return None;
    }
    for (idx, target) in left.named_children().enumerate() {
        if target.kind() == "identifier" && target.text() == name {
            return Some((idx, right));
        }
    }
    None
}
