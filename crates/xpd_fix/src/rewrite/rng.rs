//! From the functions of `np.random`, which share one hidden state, to the methods of a
//! `Generator`.

use ruff_diagnostics::Edit;
use ruff_text_size::Ranged;
use serde::Deserialize;
use xpd_python::authoring::fresh_name;
use xpd_python::query::{code_children, imports_of, is_parameter_name, keyword_arg, root_name};
use xpd_python::{PyNode, SynField, SynKind};

use crate::build::add_parameter;
use crate::edit::{insert, overlap, replace};
use crate::scope::{
    accepts_new_names, enclosing_scope, first_statement, in_nested_definition, indent_of,
};

/// The functions that a `Generator` has as methods with the same name and arguments.
const DIRECT_GENERATOR_METHODS: &[&str] = &[
    "beta",
    "binomial",
    "bytes",
    "chisquare",
    "choice",
    "dirichlet",
    "exponential",
    "f",
    "gamma",
    "geometric",
    "gumbel",
    "hypergeometric",
    "laplace",
    "logistic",
    "lognormal",
    "logseries",
    "multinomial",
    "multivariate_normal",
    "negative_binomial",
    "noncentral_chisquare",
    "noncentral_f",
    "normal",
    "pareto",
    "permutation",
    "poisson",
    "power",
    "rayleigh",
    "shuffle",
    "standard_cauchy",
    "standard_exponential",
    "standard_gamma",
    "standard_normal",
    "standard_t",
    "triangular",
    "uniform",
    "vonmises",
    "wald",
    "weibull",
    "zipf",
];

/// A call `np.random.method(...)`.
#[derive(Clone, Copy)]
struct LegacyCall<'t> {
    call: PyNode<'t>,
    numpy: &'t str,
    method: &'t str,
}

impl<'t> LegacyCall<'t> {
    fn of(call: PyNode<'t>) -> Option<Self> {
        if call.kind() != SynKind::Call {
            return None;
        }
        let function = attribute(call.field(SynField::Function)?)?;
        let module = attribute(function.field(SynField::Object)?)?;
        let numpy = module.field(SynField::Object)?.text();
        let is_random = module.field(SynField::Attribute)?.text() == "random";
        (is_random && matches!(numpy, "np" | "numpy")).then_some(Self {
            call,
            numpy,
            method: function.field(SynField::Attribute)?.text(),
        })
    }

    fn arguments(self) -> Option<&'t str> {
        Some(self.call.field(SynField::Arguments)?.text())
    }

    fn has_method(self) -> bool {
        matches!(
            self.method,
            "rand" | "randn" | "randint" | "random" | "random_sample" | "sample" | "ranf"
        ) || DIRECT_GENERATOR_METHODS.contains(&self.method)
    }

    /// The same draw from the `Generator` with the name `rng`.
    fn draw_from(self, rng: &str) -> Option<Edit> {
        let method = match self.method {
            "rand" => return self.draw_shape(rng, "random"),
            "randn" => return self.draw_shape(rng, "standard_normal"),
            "randint" => "integers",
            "random" | "random_sample" | "sample" | "ranf" => "random",
            method if self.has_method() => method,
            _ => return None,
        };
        let text = format!("{rng}.{method}{}", self.arguments()?);
        Some(replace(self.call.range(), text))
    }

    /// A draw whose arguments are the dimensions, which a `Generator` takes as one tuple.
    fn draw_shape(self, rng: &str, method: &str) -> Option<Edit> {
        let sizes: Vec<PyNode<'_>> = code_children(self.call.field(SynField::Arguments)?).collect();
        let is_unpacked = |size: &PyNode<'_>| {
            matches!(
                size.kind(),
                SynKind::KeywordArgument | SynKind::ListSplat | SynKind::DictionarySplat
            )
        };
        if sizes.iter().any(is_unpacked) {
            return None;
        }
        let shape: Vec<&str> = sizes.iter().map(|size| size.text()).collect();
        let shape = match shape.as_slice() {
            [] => String::new(),
            [only] => (*only).to_owned(),
            several => format!("({})", several.join(", ")),
        };
        Some(replace(
            self.call.range(),
            format!("{rng}.{method}({shape})"),
        ))
    }
}

fn attribute(node: PyNode<'_>) -> Option<PyNode<'_>> {
    (node.kind() == SynKind::Attribute).then_some(node)
}

fn in_order(mut edits: Vec<Edit>) -> Option<Vec<Edit>> {
    edits.sort_by_key(|edit| (edit.start(), edit.end()));
    (!overlap(&edits)).then_some(edits)
}

/// Estimators and splitters without a `random_state` can consume the global seed.
fn shares_seed_with_sklearn(node: PyNode<'_>) -> bool {
    let root = node.root();
    let names: Vec<_> = root
        .dfs()
        .flat_map(imports_of)
        .filter(|(_, module)| module == "sklearn" || module.starts_with("sklearn."))
        .map(|(name, _)| name)
        .collect();
    !names.is_empty()
        && root.dfs().any(|call| {
            call.kind() == SynKind::Call
                && call
                    .field(SynField::Function)
                    .and_then(root_name)
                    .is_some_and(|name| names.contains(&name))
                && keyword_arg(call, "random_state").is_none_or(|value| value.text() == "None")
        })
}

/// Turns `np.random.seed(...)` and the draws after it in its scope into a `Generator`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RngMigrateSpec {
    #[serde(default)]
    pub var_name: Option<String>,
}

impl RngMigrateSpec {
    /// `None` when a draw in the scope does not come after the seed, or has no method.
    pub fn edits(&self, matched: PyNode<'_>) -> Option<Vec<Edit>> {
        let seed = LegacyCall::of(matched).filter(|call| call.method == "seed")?;
        let statement = matched.parent()?;
        let scope = enclosing_scope(matched);
        let shares_names = scope.dfs().any(|node| {
            matches!(
                node.kind(),
                SynKind::GlobalStatement | SynKind::NonlocalStatement
            )
        });
        if statement.kind() != SynKind::ExpressionStatement
            || shares_seed_with_sklearn(matched)
            || shares_names
            || !accepts_new_names(scope)
        {
            return None;
        }
        let rng = fresh_name(matched, self.var_name.as_deref().unwrap_or("rng"));
        let generator = format!(
            "{rng} = {}.random.default_rng{}",
            seed.numpy,
            seed.arguments()?
        );
        let mut edits = vec![replace(matched.range(), generator)];
        for draw in scope.dfs().filter_map(LegacyCall::of) {
            if draw.call == matched || in_nested_definition(draw.call, scope) {
                continue;
            }
            let is_seeded = draw.numpy == seed.numpy
                && draw.method != "seed"
                && draw.call.range().start >= statement.range().start;
            if !is_seeded {
                return None;
            }
            edits.push(draw.draw_from(&rng)?);
        }
        in_order(edits)
    }
}

/// The calls of `np.random` in one scope, as evidence for a plan.
#[derive(Debug, PartialEq, Eq)]
pub struct LegacyRandom<'t> {
    pub numpy: &'t str,
    pub draws: usize,
    pub is_seeded: bool,
    pub in_function: bool,
    pub parameters: Vec<&'t str>,
}

impl<'t> LegacyRandom<'t> {
    /// A scope migration cannot preserve a seed that other libraries consume.
    pub fn has_shared_seed(node: PyNode<'_>) -> bool {
        enclosing_scope(node)
            .dfs()
            .filter_map(LegacyCall::of)
            .any(|call| call.method == "seed")
            && shares_seed_with_sklearn(node)
    }

    /// Counts the calls in the function, class or module around `matched`.
    pub fn around(matched: PyNode<'t>) -> Self {
        let scope = enclosing_scope(matched);
        let calls: Vec<LegacyCall<'_>> = scope.dfs().filter_map(LegacyCall::of).collect();
        let seeds = calls.iter().filter(|call| call.method == "seed").count();
        let in_function = scope.kind() == SynKind::FunctionDefinition;
        let parameters = scope
            .field(SynField::Parameters)
            .filter(|_| in_function)
            .map_or_default(|parameters| {
                (parameters.dfs())
                    .filter(|node| node.kind() == SynKind::Identifier && is_parameter_name(*node))
                    .map(PyNode::text)
                    .collect()
            });
        Self {
            numpy: calls.first().map_or("np", |call| call.numpy),
            draws: calls.len() - seeds,
            is_seeded: seeds > 0,
            in_function,
            parameters,
        }
    }
}

/// Where a scope without a seed gets its `Generator` from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RngSource {
    /// A statement at the start of the function, or before the first draw of a module.
    Local,
    /// A new parameter of the function, which is optional.
    Parameter,
}

/// The `Generator` that somebody has chosen for a scope.
#[derive(Debug, Clone, Copy)]
pub struct RngChoice<'a> {
    pub source: RngSource,
    pub seed: &'a str,
    pub name: &'a str,
}

impl RngChoice<'_> {
    /// Draws from the chosen `Generator` in the scope around `matched`. A call that has no method
    /// stays as it is.
    pub fn edits(self, matched: PyNode<'_>) -> Option<Vec<Edit>> {
        let Self { source, seed, name } = self;
        let scope = enclosing_scope(matched);
        if !accepts_new_names(scope) {
            return None;
        }
        let calls: Vec<LegacyCall<'_>> = (scope.dfs().filter_map(LegacyCall::of))
            .filter(|call| !in_nested_definition(call.call, scope))
            .collect();
        let numpy = calls.first()?.numpy;
        if calls.iter().any(|call| call.numpy != numpy) {
            return None;
        }
        let (seeds, draws): (Vec<_>, Vec<_>) =
            calls.into_iter().partition(|call| call.method == "seed");
        if !seeds.is_empty() && shares_seed_with_sklearn(matched) {
            return None;
        }
        let draws: Vec<_> = (draws.into_iter())
            .filter(|draw| draw.has_method())
            .collect();
        let generator = format!("{name} = {numpy}.random.default_rng({seed})");
        let mut edits = match (seeds.as_slice(), source) {
            ([seed], _) => vec![replace(seed.call.range(), generator)],
            ([_, _, ..], _) => return None,
            ([], RngSource::Parameter) if scope.kind() == SynKind::FunctionDefinition => {
                let first = draws.first().and_then(|_| first_statement(scope))?;
                let indent = indent_of(first)?;
                let guard = format!("if {name} is None:\n{indent}    {generator}\n{indent}");
                let parameter = format!("{name}: {numpy}.random.Generator | None = None");
                vec![
                    add_parameter(scope, &parameter)?,
                    insert(first.range().start, guard),
                ]
            }
            ([], _) => {
                let first = draws.first()?;
                let before = if scope.kind() == SynKind::FunctionDefinition {
                    first_statement(scope)?
                } else {
                    first.call.ancestors().find(|around| {
                        (around.parent()).is_some_and(|parent| parent.kind() == SynKind::Module)
                    })?
                };
                let indent = indent_of(before)?;
                vec![insert(
                    before.range().start,
                    format!("{generator}\n{indent}"),
                )]
            }
        };
        edits.extend(draws.iter().filter_map(|draw| draw.draw_from(name)));
        in_order(edits)
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::rewritten;
    use super::*;
    use xpd_python::SyntaxView;

    fn seeded(source: &str) -> Option<String> {
        rewritten(source, SynKind::Call, |call| {
            RngMigrateSpec::default().edits(call)
        })
    }

    fn chosen(source: &str, from: RngSource) -> Option<String> {
        let choice = RngChoice {
            source: from,
            seed: "7",
            name: "rng",
        };
        rewritten(source, SynKind::Call, |call| choice.edits(call))
    }

    #[test]
    fn a_seed_becomes_a_generator() {
        assert_eq!(
            seeded(
                "np.random.seed(0)\nrng = np.random.rand(2, 3)\ny = np.random.randint(0, high=9)\n\
                 z = np.random.randn()\n"
            )
            .unwrap(),
            "rng_2 = np.random.default_rng(0)\nrng = rng_2.random((2, 3))\n\
             y = rng_2.integers(0, high=9)\nz = rng_2.standard_normal()\n"
        );
        for source in [
            "np.random.seed(0)\nx = np.random.rand(*shape)\n",
            "np.random.seed(0)\nx = np.random.get_state()\n",
            "np.random.seed(0)\nnp.random.seed(1)\n",
            "np.random.seed(0)\nx = numpy.random.rand()\n",
            "np.random.seed(0)\nx = np.random.normal(np.random.rand())\n",
            "np.random.seed(0)\nprint(locals())\n",
            "def f():\n    global x\n    np.random.seed(0)\n",
            "x = np.random.rand()\nnp.random.seed(0)\n",
        ] {
            assert_eq!(seeded(source), None, "{source}");
        }
    }

    #[test]
    fn seeded_estimators_keep_their_global_state() {
        let source = "from sklearn.ensemble import RandomForestClassifier\nnp.random.seed(0)\nx = np.random.rand()\nmodel = RandomForestClassifier()\n";
        assert_eq!(seeded(source), None);
        assert_eq!(chosen(source, RngSource::Local), None);
        assert!(seeded(&source.replace("Classifier()", "Classifier(random_state=7)")).is_some());
    }

    #[test]
    fn a_choice_puts_the_generator_where_it_says() {
        let source = "def f(n, **options):\n    \"\"\"Draw.\"\"\"\n    np.random.shuffle(n)\n";
        assert_eq!(
            chosen(source, RngSource::Local).unwrap(),
            "def f(n, **options):\n    \"\"\"Draw.\"\"\"\n    rng = np.random.default_rng(7)\n    \
             rng.shuffle(n)\n"
        );
        assert_eq!(
            chosen(source, RngSource::Parameter).unwrap(),
            "def f(n, rng: np.random.Generator | None = None, **options):\n    \"\"\"Draw.\"\"\"\n    \
             if rng is None:\n        rng = np.random.default_rng(7)\n    rng.shuffle(n)\n"
        );
        assert_eq!(
            chosen("if x:\n    y = np.random.rand(3)\n", RngSource::Parameter).unwrap(),
            "rng = np.random.default_rng(7)\nif x:\n    y = rng.random(3)\n"
        );
        assert_eq!(
            chosen(
                "np.random.seed(0)\nnp.random.set_state(s)\n",
                RngSource::Local
            )
            .unwrap(),
            "rng = np.random.default_rng(7)\nnp.random.set_state(s)\n"
        );
        assert_eq!(chosen("np.random.set_state(s)\n", RngSource::Local), None);
    }

    #[test]
    fn a_summary_counts_the_calls_of_the_scope() {
        let source =
            "def f(a, *b: int, c=d):\n    np.random.seed(a)\n    return np.random.rand()\n";
        let view = SyntaxView::parse(source);
        let call = (view.root(source).dfs()).find(|node| node.kind() == SynKind::Call);
        assert_eq!(
            LegacyRandom::around(call.unwrap()),
            LegacyRandom {
                numpy: "np",
                draws: 1,
                is_seeded: true,
                in_function: true,
                parameters: vec!["a", "b", "c"],
            }
        );
    }
}
