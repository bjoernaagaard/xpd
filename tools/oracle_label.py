"""Label `optimize` and `data-prep` findings with independent Python `ast` oracles.

The oracle can prove a finding wrong.

The script checks out each repository of `tools/oracle_corpus.toml` at its `commit` under
`~/.cache/xpd-oracle`, runs `xpd optimize` and `xpd data-prep` there with `--format json
--limit 0`, and labels every finding of the configured kinds with Python's own `ast`, which
shares no code with xpd's parser:

- `optimize repeated-call` and `optimize repeated-mask`: false when the reported lines hold no
  matching expression, when control flow keeps the expressions apart, when a name the expression
  reads is written, deleted or mutated in place between them, or when the expression calls a
  function whose result changes between calls; true otherwise.
- `data-prep no-inplace`, `data-prep merge-without-validate`, and `data-prep
  silent-dtype-coercion` (including `polars-silent-dtype-coercion`): verified directly from the
  Python `ast` at the reported line with conservative one-row-per-site deduplication.

Each row names its repository by the short commit in the corpus entry's `label`.

`--write` replaces the rows of the managed kinds in `.github/blocking-kinds/labels.csv` and keeps
every other row. `--check` labels again and fails when the rows differ, so the labels stay tied
to what xpd reports today.

Usage: oracle_label.py [--xpd XPD] (--write | --check)
"""

# ruff: noqa: INP001, S603, S607, T201

import argparse
import ast
import csv
import io
import itertools
import json
import os
import re
import subprocess
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
CORPUS = ROOT / "tools/oracle_corpus.toml"
LABELS = ROOT / ".github/blocking-kinds/labels.csv"
CACHE = Path.home() / ".cache/xpd-oracle"
KINDS = ("repeated-call", "repeated-mask")
DATA_PREP_KINDS = ("no-inplace", "merge-without-validate", "silent-dtype-coercion")
ORACLE = "Python ast: matching expression, control flow, writes and impure calls between the lines"
DATA_PREP_ORACLE = (
    "Python ast: call arguments, imports, local class receivers and in-function uniqueness"
)
MAX_EXPR_LEN = 60
INT_DTYPE_RE = re.compile(r"^(?:u?int(?:8|16|32|64)?)$")
FIELDS = ["workflow", "kind", "repo", "commit", "place", "label", "oracle", "why"]

MUTATING_METHODS = {
    "append",
    "extend",
    "insert",
    "pop",
    "popitem",
    "remove",
    "clear",
    "update",
    "setdefault",
    "add",
    "discard",
    "sort",
    "reverse",
    "write",
    "send",
    "seek",
    "truncate",
    "__setitem__",
    "__delitem__",
    "close",
    "flush",
    "step",
    "fit",
    "partial_fit",
}
IMPURE_CALLS = {
    "next",
    "input",
    "open",
    "print",
    "id",
    "time",
    "time_ns",
    "perf_counter",
    "monotonic",
    "now",
    "utcnow",
    "today",
    "random",
    "random_sample",
    "rand",
    "randn",
    "randint",
    "normal",
    "standard_normal",
    "standard_exponential",
    "standard_gamma",
    "standard_t",
    "standard_cauchy",
    "multivariate_normal",
    "multivariate_hypergeometric",
    "chisquare",
    "dirichlet",
    "exponential",
    "geometric",
    "gumbel",
    "hypergeometric",
    "integers",
    "laplace",
    "logistic",
    "lognormal",
    "logseries",
    "multinomial",
    "negative_binomial",
    "noncentral_chisquare",
    "noncentral_f",
    "pareto",
    "permutation",
    "permuted",
    "poisson",
    "rayleigh",
    "triangular",
    "vonmises",
    "wald",
    "weibull",
    "zipf",
    "choice",
    "shuffle",
    "sample",
    "uniform",
    "uuid1",
    "uuid4",
    "urandom",
    "token_hex",
    "token_bytes",
    "read",
    "readline",
    "recv",
    "get_nowait",
    "popleft",
    "pop",
    "sleep",
    "getpid",
    "communicate",
    "poll",
    "acquire",
}
RNG_FACTORIES = {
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
}


def run(*args: str, cwd: Path | None = None) -> str:
    return subprocess.run(args, cwd=cwd, check=True, capture_output=True, text=True).stdout


def checkout(repo: dict) -> Path:
    folder = CACHE / repo["name"]
    if not (folder / ".git").exists():
        CACHE.mkdir(parents=True, exist_ok=True)
        run("git", "clone", "--quiet", "--no-checkout", repo["url"], str(folder))
    has_commit = (
        subprocess.run(
            ["git", "cat-file", "-e", f"{repo['commit']}^{{commit}}"], cwd=folder, check=False
        ).returncode
        == 0
    )
    if not has_commit:
        run("git", "fetch", "--quiet", "origin", repo["commit"], cwd=folder)
    run("git", "checkout", "--quiet", "--force", "--detach", repo["commit"], cwd=folder)
    run("git", "clean", "-fdxq", cwd=folder)
    return folder


def parents_of(tree: ast.AST) -> dict[ast.AST, ast.AST]:
    return {child: node for node in ast.walk(tree) for child in ast.iter_child_nodes(node)}


def ancestors(node: ast.AST, parents: dict[ast.AST, ast.AST]) -> list[ast.AST]:
    chain = []
    while node in parents:
        node = parents[node]
        chain.append(node)
    return chain


def arm_of(node: ast.AST, above: ast.AST) -> tuple[str, int] | None:
    """The arm of compound statement `above` that holds `node`, or None for its header."""
    fields = {
        ast.If: ["body", "orelse"],
        ast.Try: ["body", "handlers", "orelse", "finalbody"],
        ast.TryStar: ["body", "handlers", "orelse", "finalbody"],
        ast.Match: ["cases"],
        ast.IfExp: ["body", "orelse"],
        ast.For: ["body", "orelse"],
        ast.AsyncFor: ["body", "orelse"],
        ast.While: ["body", "orelse"],
    }.get(type(above), [])
    for field in fields:
        value = getattr(above, field)
        items = value if isinstance(value, list) else [value]
        for index, item in enumerate(items):
            if any(sub is node for sub in ast.walk(item)):
                name = field if field in {"body", "orelse", "finalbody"} else f"{field}{index}"
                return (name, index if field in {"handlers", "cases"} else 0)
    return None


LOOPS = (ast.For, ast.AsyncFor, ast.While)


def terminates(
    block: list[ast.stmt],
    above: ast.AST,
    second_chain: list[ast.AST],
    parents: dict[ast.AST, ast.AST],
) -> bool:
    """Whether `block` ends so that the second expression cannot run after it in one pass.

    `return` and `raise` leave the function. `break` and `continue` leave only the nearest
    loop around `above`, so they keep the two apart only while that loop holds the second.
    """
    if not block:
        return False
    last = block[-1]
    if isinstance(last, ast.Return | ast.Raise):
        return True
    if isinstance(last, ast.Break | ast.Continue):
        loop = next((a for a in [above, *ancestors(above, parents)] if isinstance(a, LOOPS)), None)
        return loop is not None and any(node is loop for node in second_chain)
    return False


def kept_apart(first: ast.AST, second: ast.AST, parents: dict[ast.AST, ast.AST]) -> str | None:
    """Why control flow keeps `first` and the later `second` from both running, or None."""
    second_chain = ancestors(second, parents)
    for above in ancestors(first, parents):
        if isinstance(above, ast.FunctionDef | ast.AsyncFunctionDef | ast.Lambda):
            break
        arm = arm_of(first, above)
        if arm is None:
            continue
        holds_second = any(node is above for node in second_chain)
        other = arm_of(second, above) if holds_second else None
        if holds_second and other is not None and other != arm and not isinstance(above, LOOPS):
            kind = type(above).__name__.lower()
            return f"they sit in different arms of the {kind} on line {above.lineno}"
        if isinstance(above, ast.Try | ast.TryStar) and arm[0] == "body" and not holds_second:
            return (
                f"the first sits in the try body on line {above.lineno}, "
                "which may raise before it gives a value"
            )
        block = getattr(above, arm[0], None)
        if arm[0].startswith(("handlers", "cases")):
            block = getattr(above, arm[0].rstrip("0123456789"))[arm[1]].body
        if (
            not isinstance(above, LOOPS)
            and isinstance(block, list)
            and terminates(block, above, second_chain, parents)
            and not (holds_second and other == arm)
        ):
            return (
                f"the first sits in a block that ends on line {block[-1].lineno} "
                "before the second runs"
            )
    return None


def names_read(node: ast.AST) -> set[str]:
    return {sub.id for sub in ast.walk(node) if isinstance(sub, ast.Name)}


def base_name(node: ast.AST) -> str | None:
    while isinstance(node, ast.Attribute | ast.Subscript | ast.Call):
        node = node.func if isinstance(node, ast.Call) else node.value
    return node.id if isinstance(node, ast.Name) else None


def contains(outer: ast.AST, inner: ast.AST) -> bool:
    return any(node is inner for node in ast.walk(outer))


def assignment_targets(sub: ast.AST, *, holds_earlier: bool) -> list[ast.AST]:
    """The targets `sub` binds. Only an assignment binds after a value that holds `earlier`."""
    if isinstance(sub, ast.Assign):
        return sub.targets
    if isinstance(sub, ast.AugAssign | ast.AnnAssign | ast.NamedExpr):
        return [sub.target]
    if holds_earlier:
        return []
    targets: list[ast.AST] = []
    if isinstance(sub, ast.Delete):
        targets = sub.targets
    elif isinstance(sub, ast.For | ast.AsyncFor):
        targets = [sub.target]
    elif isinstance(sub, ast.With | ast.AsyncWith):
        targets = [item.optional_vars for item in sub.items if item.optional_vars]
    return targets


def stored_name(part: ast.AST) -> str | None:
    """The name that storing into `part` changes, or None when `part` is only read."""
    if not isinstance(getattr(part, "ctx", None), ast.Store | ast.Del):
        return None
    if isinstance(part, ast.Attribute | ast.Subscript):
        return base_name(part)
    return part.id if isinstance(part, ast.Name) else None


def mutated_name(sub: ast.AST) -> str | None:
    """The receiver that a call such as `items.append(x)` or `df.drop(inplace=True)` changes."""
    if not (isinstance(sub, ast.Call) and isinstance(sub.func, ast.Attribute)):
        return None
    inplace = any(
        kw.arg == "inplace" and isinstance(kw.value, ast.Constant) and kw.value.value is True
        for kw in sub.keywords
    )
    return base_name(sub.func.value) if sub.func.attr in MUTATING_METHODS or inplace else None


def written_between(
    function: ast.AST, read: set[str], earlier: ast.AST, later: ast.AST
) -> str | None:
    """A write to a name in `read` that runs after `earlier` and before `later`, or None.

    An assignment stores its targets after it evaluates its value, so an assignment whose
    value holds `earlier` writes after it. A statement that holds `later` writes after it.
    """
    for sub in ast.walk(function):
        if not hasattr(sub, "lineno") or contains(sub, later) or sub is earlier:
            continue
        holds_earlier = contains(sub, earlier)
        if not holds_earlier and not (earlier.lineno <= sub.lineno <= later.lineno):
            continue
        for target in assignment_targets(sub, holds_earlier=holds_earlier):
            for part in ast.walk(target):
                if (name := stored_name(part)) in read:
                    return f"`{name}` is written on line {sub.lineno}"
        if not contains(earlier, sub) and (receiver := mutated_name(sub)) in read:
            return f"`{receiver}.{sub.func.attr}` changes `{receiver}` on line {sub.lineno}"
    return None


def guard_var_text(node: ast.AST) -> tuple[str, str] | None:
    """Return `(var_expr, root_name)` when `node` is a plain Name or dotted Attribute chain."""
    if isinstance(node, ast.Name):
        return node.id, node.id
    if isinstance(node, ast.Attribute):
        root = base_name(node)
        cur: ast.AST = node
        while isinstance(cur, ast.Attribute):
            cur = cur.value
        if isinstance(cur, ast.Name) and root is not None:
            return ast.unparse(node), root
    return None


GuardFact = tuple[str, str, int, str, object]


def guard_literal(node: ast.AST) -> tuple[str, object] | None:
    """Parse a constant literal into a tagged value respecting Python's `True == 1`."""
    if (
        isinstance(node, ast.UnaryOp)
        and isinstance(node.op, ast.USub)
        and isinstance(node.operand, ast.Constant)
        and type(node.operand.value) is int
    ):
        return ("int", -node.operand.value)
    if not isinstance(node, ast.Constant):
        return None
    val = node.value
    if val is None:
        return ("none", None)
    if isinstance(val, bool):
        return ("bool", val)
    if isinstance(val, int | str):
        return ("int" if isinstance(val, int) else "str", val)
    return None


def guard_values_disjoint(a: tuple[str, object], b: tuple[str, object]) -> bool:
    ta, va = a
    tb, vb = b
    if ta == tb:
        return va != vb
    if "none" in (ta, tb) or "str" in (ta, tb):
        return True
    if {ta, tb} == {"int", "bool"}:
        iv = va if ta == "int" else vb
        bv = vb if ta == "int" else va
        return iv != int(bool(bv))
    return False


def compare_guard(op: ast.cmpop, lhs: ast.AST, rhs: ast.AST, guard_line: int) -> list[GuardFact]:
    if isinstance(op, ast.Eq | ast.Is | ast.NotEq | ast.IsNot):
        kind = "eq" if isinstance(op, ast.Eq | ast.Is) else "ne"
        if (v := guard_var_text(lhs)) and (lit := guard_literal(rhs)):
            return [(v[0], v[1], guard_line, kind, lit)]
        if (lit := guard_literal(lhs)) and (v := guard_var_text(rhs)):
            return [(v[0], v[1], guard_line, kind, lit)]
    elif (
        isinstance(op, ast.In)
        and isinstance(rhs, ast.Set | ast.Tuple | ast.List)
        and (v := guard_var_text(lhs))
    ):
        lits = [guard_literal(elt) for elt in rhs.elts]
        if lits and all(lit is not None for lit in lits):
            return [(v[0], v[1], guard_line, "in", tuple(lits))]
    return []


def extract_guards(cond: ast.AST, guard_line: int) -> list[GuardFact]:
    """Extract conjunctive equality/membership predicates from an `if` condition."""
    if isinstance(cond, ast.BoolOp) and isinstance(cond.op, ast.And):
        return [fact for value in cond.values for fact in extract_guards(value, guard_line)]
    if isinstance(cond, ast.Compare) and len(cond.ops) == 1 and len(cond.comparators) == 1:
        return compare_guard(cond.ops[0], cond.left, cond.comparators[0], guard_line)
    return []


def guards_around(node: ast.AST, parents: dict[ast.AST, ast.AST]) -> list[GuardFact]:
    out: list[GuardFact] = []
    for above in ancestors(node, parents):
        if isinstance(above, ast.FunctionDef | ast.AsyncFunctionDef | ast.Lambda):
            break
        if isinstance(above, ast.If) and arm_of(node, above) == ("body", 0):
            out.extend(extract_guards(above.test, above.lineno))
    return out


def guard_preds_contradict(kind_a: str, val_a: object, kind_b: str, val_b: object) -> bool:
    if kind_a == "eq" and kind_b == "eq":
        return guard_values_disjoint(val_a, val_b)
    if (kind_a, kind_b) in {("eq", "ne"), ("ne", "eq")}:
        return val_a == val_b
    if kind_a == "eq" and kind_b == "in":
        return all(guard_values_disjoint(val_a, y) for y in val_b)
    if kind_a == "in" and kind_b == "eq":
        return all(guard_values_disjoint(val_b, x) for x in val_a)
    if kind_a == "in" and kind_b == "in":
        return all(guard_values_disjoint(x, y) for x in val_a for y in val_b)
    return False


def root_written_in_span(function: ast.AST, root: str, lo: int, hi: int) -> bool:
    for sub in ast.walk(function):
        if not hasattr(sub, "lineno") or not (lo <= sub.lineno <= hi):
            continue
        if mutated_name(sub) == root:
            return True
        for target in assignment_targets(sub, holds_earlier=False):
            if any(stored_name(part) == root for part in ast.walk(target)):
                return True
    return False


def guards_contradict(
    function: ast.AST,
    earlier: ast.AST,
    later: ast.AST,
    parents: dict[ast.AST, ast.AST],
) -> str | None:
    ga_list = guards_around(earlier, parents)
    gb_list = guards_around(later, parents)
    for var_a, root_a, line_a, kind_a, val_a in ga_list:
        for var_b, _root_b, line_b, kind_b, val_b in gb_list:
            if (
                var_a == var_b
                and guard_preds_contradict(kind_a, val_a, kind_b, val_b)
                and not root_written_in_span(function, root_a, min(line_a, line_b), later.lineno)
            ):
                return (
                    f"disjoint guards on `{var_a}` (lines {line_a} and {line_b}) "
                    "keep the two calls apart"
                )
    return None


def local_bindings(
    node: ast.FunctionDef | ast.AsyncFunctionDef, subnodes: list[ast.AST]
) -> set[str]:
    args = node.args
    bound = {
        arg.arg
        for arg in (
            args.posonlyargs
            + args.args
            + args.kwonlyargs
            + ([args.vararg] if args.vararg else [])
            + ([args.kwarg] if args.kwarg else [])
        )
    }
    for sub in subnodes:
        if isinstance(sub, ast.Assign):
            bound.update(t.id for t in sub.targets if isinstance(t, ast.Name))
        elif isinstance(sub, ast.AnnAssign) and isinstance(sub.target, ast.Name):
            bound.add(sub.target.id)
        elif isinstance(sub, ast.For | ast.AsyncFor):
            bound.update(p.id for p in ast.walk(sub.target) if isinstance(p, ast.Name))
        elif isinstance(sub, ast.With | ast.AsyncWith):
            bound.update(
                p.id
                for item in sub.items
                if item.optional_vars is not None
                for p in ast.walk(item.optional_vars)
                if isinstance(p, ast.Name)
            )
        elif isinstance(sub, ast.Import | ast.ImportFrom):
            bound.update(alias.asname or alias.name.split(".", 1)[0] for alias in sub.names)
    return bound


def nested_def_mutates_outer(node: ast.FunctionDef | ast.AsyncFunctionDef) -> bool:
    subnodes = [sub for sub in ast.walk(node) if sub is not node]
    bound = local_bindings(node, subnodes)
    for sub in subnodes:
        if isinstance(sub, ast.Nonlocal | ast.Global | ast.Yield | ast.YieldFrom):
            return True
        if isinstance(sub, ast.Assign) and any(
            isinstance(t, ast.Attribute | ast.Subscript) and (b := base_name(t)) and b not in bound
            for t in sub.targets
        ):
            return True
        if (
            isinstance(sub, ast.AugAssign)
            and isinstance(sub.target, ast.Attribute | ast.Subscript)
            and (b := base_name(sub.target))
            and b not in bound
        ):
            return True
        if (rec := mutated_name(sub)) and rec not in bound:
            return True
    return False


def impure_nested_defs(function: ast.AST) -> set[str]:
    """Nested functions that mutate outer state (`nonlocal`, `global`, captured writes) or yield."""
    impure: set[str] = set()
    stack = list(getattr(function, "body", []))
    while stack:
        node = stack.pop()
        if isinstance(node, ast.FunctionDef | ast.AsyncFunctionDef):
            if nested_def_mutates_outer(node):
                impure.add(node.name)
        elif not isinstance(node, ast.ClassDef):
            stack.extend(ast.iter_child_nodes(node))
    return impure


def rng_variables(function: ast.AST) -> set[str]:
    """Local variables in `function` bound to stateful random generators."""
    rng_vars: set[str] = set()
    for sub in ast.walk(function):
        if isinstance(sub, ast.Assign):
            is_rng = any(
                (
                    isinstance(inner, ast.Call)
                    and (
                        inner.func.attr
                        if isinstance(inner.func, ast.Attribute)
                        else getattr(inner.func, "id", "")
                    )
                    in RNG_FACTORIES
                )
                or (
                    isinstance(inner, ast.Name)
                    and (
                        inner.id in rng_vars
                        or "rng" in inner.id.lower()
                        or "random" in inner.id.lower()
                    )
                )
                for inner in ast.walk(sub.value)
            )
            if is_rng:
                for target in sub.targets:
                    if isinstance(target, ast.Name):
                        rng_vars.add(target.id)
    return rng_vars


def impure_call(
    node: ast.AST, impure_locals: set[str] | None = None, rng_vars: set[str] | None = None
) -> str | None:
    impure_locals = impure_locals or set()
    rng_vars = rng_vars or set()
    for sub in ast.walk(node):
        if isinstance(sub, ast.Call):
            if isinstance(sub.func, ast.Name) and sub.func.id in impure_locals:
                return f"`{sub.func.id}` is a nested closure that mutates outer state"
            if isinstance(sub.func, ast.Attribute):
                if (rec := base_name(sub.func.value)) and rec in rng_vars:
                    return f"`{rec}.{sub.func.attr}` draws from a stateful random generator"
                name = sub.func.attr
            else:
                name = getattr(sub.func, "id", "")
            if name in IMPURE_CALLS:
                return f"`{name}` gives a new result on each call"
    return None


def quoted_expression(evidence: str) -> ast.AST | None:
    """The expression xpd quotes in the evidence, when it is whole and parses."""
    match = re.search(r"`([^`]+)`", evidence.split(" times,", maxsplit=1)[0])
    if not match or "…" in match.group(1):
        return None
    try:
        return ast.parse(match.group(1), mode="eval").body
    except SyntaxError:
        return None


def candidates(tree: ast.AST, line: int, kind: str, quoted: ast.AST | None) -> list[ast.AST]:
    if quoted is not None:
        shape = (type(quoted),)
    elif kind == "repeated-call":
        shape = (ast.Call,)
    else:
        shape = (ast.Subscript, ast.Compare, ast.BoolOp, ast.BinOp, ast.UnaryOp)
    return [
        node
        for node in ast.walk(tree)
        if isinstance(node, shape)
        and node.lineno <= line <= node.end_lineno
        and (quoted is None or same(node, quoted))
    ]


def same(a: ast.AST, b: ast.AST) -> bool:
    return ast.dump(a, annotate_fields=False) == ast.dump(b, annotate_fields=False)


def label_finding(source: str, kind: str, lines: list[int], evidence: str) -> tuple[bool, str]:
    try:
        tree = ast.parse(source)
    except SyntaxError as error:
        return False, f"the file does not parse: {error.msg}"
    parents = parents_of(tree)
    quoted = quoted_expression(evidence)
    groups = [candidates(tree, line, kind, quoted) for line in lines]
    for first in groups[0]:
        matches = [
            next((node for node in group if same(first, node)), None) for group in groups[1:]
        ]
        if any(match is None for match in matches):
            continue
        chain = [first, *matches]
        function = next(
            (
                a
                for a in ancestors(first, parents)
                if isinstance(a, ast.FunctionDef | ast.AsyncFunctionDef)
            ),
            tree,
        )
        for earlier, later in itertools.pairwise(chain):
            if reason := (
                kept_apart(earlier, later, parents)
                or guards_contradict(function, earlier, later, parents)
                or written_between(function, names_read(first), earlier, later)
            ):
                return False, reason
        if reason := impure_call(first, impure_nested_defs(function), rng_variables(function)):
            return False, reason
        unparsed = ast.unparse(first)
        cut = unparsed[:MAX_EXPR_LEN]
        snippet = cut if len(unparsed) > MAX_EXPR_LEN and "(" in cut else unparsed
        return True, f"`{snippet}` matches on lines {', '.join(map(str, lines))}"
    return False, "the reported lines hold no matching expression"


GROUPBY_AGGS = frozenset(
    {"agg", "aggregate", "sum", "mean", "count", "nunique", "first", "last", "size", "min", "max"}
)


def module_imports(tree: ast.AST, packages: set[str]) -> bool:
    for node in ast.walk(tree):
        if isinstance(node, ast.Import) and any(
            alias.name.split(".", 1)[0] in packages for alias in node.names
        ):
            return True
        if (
            isinstance(node, ast.ImportFrom)
            and node.module
            and node.module.split(".", 1)[0] in packages
        ):
            return True
    return False


def local_non_pandas_classes(tree: ast.AST) -> set[str]:
    names: set[str] = set()
    for node in ast.walk(tree):
        if isinstance(node, ast.ClassDef):
            base_names = {
                base.attr if isinstance(base, ast.Attribute) else getattr(base, "id", "")
                for base in node.bases
            }
            if not (base_names & {"DataFrame", "Series", "Index"}):
                names.add(node.name)
    return names


def is_to_numeric_call(node: ast.AST) -> bool:
    if not isinstance(node, ast.Call):
        return False
    if isinstance(node.func, ast.Name):
        return node.func.id == "to_numeric"
    if isinstance(node.func, ast.Attribute):
        return node.func.attr == "to_numeric"
    return False


def is_int_dtype_arg(node: ast.AST) -> bool:
    if isinstance(node, ast.Name):
        return node.id == "int"
    if isinstance(node, ast.Constant) and isinstance(node.value, str):
        return bool(INT_DTYPE_RE.fullmatch(node.value))
    if isinstance(node, ast.Attribute) and isinstance(node.value, ast.Name):
        return node.value.id in {"np", "numpy"} and bool(
            re.fullmatch(r"u?int(?:8|16|32|64)", node.attr)
        )
    return False


def calls_spanning(tree: ast.AST, line: int) -> list[ast.Call]:
    return [
        node
        for node in ast.walk(tree)
        if isinstance(node, ast.Call) and node.lineno <= line <= (node.end_lineno or node.lineno)
    ]


def non_pandas_receiver_reason(
    call: ast.Call,
    parents: dict[ast.AST, ast.AST],
    local_classes: set[str],
) -> str | None:
    if not isinstance(call.func, ast.Attribute):
        return None
    receiver = call.func.value
    if isinstance(receiver, ast.Name) and receiver.id == "self":
        enclosing = next(
            (a for a in ancestors(call, parents) if isinstance(a, ast.ClassDef)),
            None,
        )
        if enclosing is not None and enclosing.name in local_classes:
            return f"self.{call.func.attr} is on local non-pandas class {enclosing.name}"
    if (
        isinstance(receiver, ast.Call)
        and isinstance(receiver.func, ast.Name)
        and receiver.func.id in local_classes
    ):
        return f"receiver is local non-pandas class {receiver.func.id}"
    return None


def label_no_inplace(tree: ast.AST, line: int) -> tuple[bool, str]:
    if not module_imports(tree, {"pandas"}):
        return False, "module does not import pandas"
    parents = parents_of(tree)
    local_classes = local_non_pandas_classes(tree)
    found_inplace_kw = False
    for call in calls_spanning(tree, line):
        kw = next((k for k in call.keywords if k.arg == "inplace"), None)
        if kw is None:
            continue
        found_inplace_kw = True
        if not (isinstance(kw.value, ast.Constant) and kw.value.value is True):
            continue
        if reason := non_pandas_receiver_reason(call, parents, local_classes):
            return False, reason
        name = f".{call.func.attr}()" if isinstance(call.func, ast.Attribute) else "call"
        return True, f"inplace=True on {name} in pandas module"
    msg = (
        "inplace keyword is not literal True"
        if found_inplace_kw
        else "no call with inplace=True on reported line"
    )
    return False, msg


def expr_proves_uniqueness(expr: ast.AST) -> bool:
    for sub in ast.walk(expr):
        if not (isinstance(sub, ast.Call) and isinstance(sub.func, ast.Attribute)):
            continue
        if sub.func.attr == "drop_duplicates":
            return True
        if (
            sub.func.attr in GROUPBY_AGGS
            and isinstance(sub.func.value, ast.Call)
            and isinstance(sub.func.value.func, ast.Attribute)
            and sub.func.value.func.attr == "groupby"
        ):
            return True
    return False


def has_uniqueness_proof(function: ast.AST, target_names: set[str], before_line: int) -> bool:
    if not target_names:
        return False
    proven: set[str] = set()
    for node in ast.walk(function):
        if (
            isinstance(node, ast.Assign)
            and node.lineno < before_line
            and expr_proves_uniqueness(node.value)
        ):
            proven.update(t.id for t in node.targets if isinstance(t, ast.Name))
    return bool(target_names & proven)


def merge_side_names(call: ast.Call) -> set[str]:
    names: set[str] = set()
    if isinstance(call.func, ast.Attribute) and (base := base_name(call.func.value)):
        names.add(base)
    for arg in call.args[:2]:
        if base := base_name(arg):
            names.add(base)
    for kw in call.keywords:
        if kw.arg in {"left", "right"} and (base := base_name(kw.value)):
            names.add(base)
    return names


def merge_exempt_reason(call: ast.Call) -> str | None:
    if any(kw.arg is None for kw in call.keywords):
        return "merge call forwards **kwargs"
    if any(kw.arg == "validate" for kw in call.keywords):
        return "merge call passes validate="
    how_kw = next((kw for kw in call.keywords if kw.arg == "how"), None)
    exempt = {"cross", "left_anti", "right_anti"}
    if how_kw and isinstance(how_kw.value, ast.Constant) and how_kw.value.value in exempt:
        return f"merge how={how_kw.value.value!r} needs no validate="
    return None


def label_merge_without_validate(tree: ast.AST, line: int) -> tuple[bool, str]:
    if not module_imports(tree, {"pandas"}):
        return False, "module does not import pandas"
    parents = parents_of(tree)
    merge_calls = [
        call
        for call in calls_spanning(tree, line)
        if (isinstance(call.func, ast.Attribute) and call.func.attr == "merge")
        or (isinstance(call.func, ast.Name) and call.func.id == "merge")
    ]
    if not merge_calls:
        return False, "no merge call on reported line"
    call = merge_calls[0]
    if reason := merge_exempt_reason(call):
        return False, reason
    enclosing = next(
        (
            a
            for a in ancestors(call, parents)
            if isinstance(a, ast.FunctionDef | ast.AsyncFunctionDef)
        ),
        tree,
    )
    if has_uniqueness_proof(enclosing, merge_side_names(call), call.lineno):
        return False, "in-function drop_duplicates/groupby uniqueness proof before merge"
    return True, "merge call omits validate= without in-function key uniqueness proof"


def assigned_from_to_numeric(function: ast.AST, var_name: str, before_line: int) -> bool:
    for sub in ast.walk(function):
        if (
            isinstance(sub, ast.Assign)
            and sub.lineno < before_line
            and is_to_numeric_call(sub.value)
            and any(isinstance(t, ast.Name) and t.id == var_name for t in sub.targets)
        ):
            return True
    return False


def astype_coercion_reason(
    call: ast.Call,
    tree: ast.AST,
    parents: dict[ast.AST, ast.AST],
) -> str | None:
    err_kw = next((kw for kw in call.keywords if kw.arg == "errors"), None)
    if err_kw and isinstance(err_kw.value, ast.Constant) and err_kw.value.value == "ignore":
        return "astype(..., errors='ignore') silently suppresses cast failures"
    dtype_arg = (
        call.args[0]
        if call.args
        else next((kw.value for kw in call.keywords if kw.arg == "dtype"), None)
    )
    if (
        dtype_arg is None
        or not is_int_dtype_arg(dtype_arg)
        or not isinstance(call.func, ast.Attribute)
    ):
        return None
    if is_to_numeric_call(call.func.value):
        return "to_numeric(...).astype(<int>) coerces numeric output to integer"
    if isinstance(call.func.value, ast.Name):
        enclosing = next(
            (
                a
                for a in ancestors(call, parents)
                if isinstance(a, ast.FunctionDef | ast.AsyncFunctionDef)
            ),
            tree,
        )
        if assigned_from_to_numeric(enclosing, call.func.value.id, call.lineno):
            return f"{call.func.value.id} from to_numeric cast to integer via astype"
    return None


def coercion_reason(
    call: ast.Call,
    tree: ast.AST,
    parents: dict[ast.AST, ast.AST],
) -> str | None:
    if is_to_numeric_call(call):
        err_kw = next((kw for kw in call.keywords if kw.arg == "errors"), None)
        if err_kw and isinstance(err_kw.value, ast.Constant) and err_kw.value.value == "coerce":
            return "to_numeric(..., errors='coerce') silently turns invalid values to NaN"
    if not isinstance(call.func, ast.Attribute):
        return None
    if call.func.attr == "cast":
        strict_kw = next((kw for kw in call.keywords if kw.arg == "strict"), None)
        is_false = (
            strict_kw is not None
            and isinstance(strict_kw.value, ast.Constant)
            and strict_kw.value.value is False
        )
        msg = "Polars .cast(..., strict=False) replaces invalid values with nulls"
        return msg if is_false else None
    if call.func.attr == "astype":
        return astype_coercion_reason(call, tree, parents)
    return None


def label_silent_dtype_coercion(tree: ast.AST, line: int) -> tuple[bool, str]:
    parents = parents_of(tree)
    for call in calls_spanning(tree, line):
        if reason := coercion_reason(call, tree, parents):
            return True, reason
    return False, "no silent-dtype-coercion call on reported line"


def label_data_prep_finding(source: str, kind: str, line: int) -> tuple[bool, str]:
    try:
        tree = ast.parse(source)
    except SyntaxError as error:
        return False, f"the file does not parse: {error.msg}"
    if kind == "no-inplace":
        return label_no_inplace(tree, line)
    if kind == "merge-without-validate":
        return label_merge_without_validate(tree, line)
    if kind == "silent-dtype-coercion":
        return label_silent_dtype_coercion(tree, line)
    return False, f"unsupported data-prep kind {kind}"


def label_data_prep_repo(xpd: str, repo: dict) -> list[dict[str, str]]:
    folder = checkout(repo)
    output = run(
        xpd,
        "data-prep",
        ".",
        "--format",
        "json",
        "--limit",
        "0",
        "--kind",
        ",".join(DATA_PREP_KINDS),
        cwd=folder,
    )
    data = json.loads(output)
    by_site: dict[tuple[str, str, str, str, str], dict[str, str]] = {}
    for finding in data.get("findings", []) + data.get("advice", []):
        kind = finding["kind"]
        if kind not in DATA_PREP_KINDS:
            continue
        path = finding["places"][0]["path"].removeprefix("./")
        line = min(place["line"] for place in finding["places"])
        source = (folder / path).read_text(encoding="utf-8", errors="replace")
        right, why = label_data_prep_finding(source, kind, line)
        site_key = ("data-prep", kind, repo["name"], repo["label"], f"{path}:{line}")
        row = {
            "workflow": "data-prep",
            "kind": kind,
            "repo": repo["name"],
            "commit": repo["label"],
            "place": f"{path}:{line}",
            "label": "true" if right else "false",
            "oracle": DATA_PREP_ORACLE,
            "why": why,
        }
        prev = by_site.get(site_key)
        if prev is None or (prev["label"] == "true" and row["label"] == "false"):
            by_site[site_key] = row
    return list(by_site.values())


def label_repo(xpd: str, repo: dict) -> list[dict[str, str]]:
    folder = checkout(repo)
    rule_args = [arg for kind in KINDS for arg in ("--rule", f"optimize/{kind}")]
    output = run(
        xpd,
        "check",
        ".",
        *rule_args,
        "--format",
        "json",
        cwd=folder,
    )
    data = json.loads(output)
    rows = []
    for issue in data.get("issues", []):
        kind = issue["rule"]
        if kind not in KINDS:
            continue
        path = issue["file"].removeprefix("./")
        lines = sorted(
            {
                issue["line"],
                *(
                    rel["line"]
                    for rel in issue.get("related", [])
                    if rel.get("line") is not None
                ),
            }
        )
        source = (folder / path).read_text(encoding="utf-8", errors="replace")
        right, why = label_finding(source, kind, lines, issue["message"])
        rows.append(
            {
                "workflow": "optimize",
                "kind": kind,
                "repo": repo["name"],
                "commit": repo["label"],
                "place": f"{path}:{lines[0]}",
                "label": "true" if right else "false",
                "oracle": ORACLE,
                "why": why,
            }
        )
    return rows


def render(rows: list[dict[str, str]]) -> str:
    out = io.StringIO()
    writer = csv.DictWriter(out, fieldnames=FIELDS, lineterminator="\n")
    writer.writeheader()
    writer.writerows(rows)
    return out.getvalue()


def drop_git_environment() -> None:
    """Drop every GIT_ variable, which a hook inside `git commit` or `git push` exports.

    With them set, the `git init`, `git commit` and `xpd` runs in the temporary repositories
    of this check would act on the repository being committed: `git init` writes
    core.bare = true into its shared config, and fixture commits land on its branch.
    """
    for key in [key for key in os.environ if key.startswith("GIT_")]:
        del os.environ[key]


def main() -> int:
    drop_git_environment()
    parser = argparse.ArgumentParser()
    parser.add_argument("--xpd", default="xpd")
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--write", action="store_true")
    mode.add_argument("--check", action="store_true")
    args = parser.parse_args()
    xpd = str(Path(args.xpd).resolve()) if "/" in args.xpd else args.xpd
    corpus = tomllib.loads(CORPUS.read_text(encoding="utf-8"))["repo"]
    labelled = [
        row
        for repo in corpus
        for row in (label_repo(xpd, repo) + label_data_prep_repo(xpd, repo))
    ]
    labelled.sort(key=lambda row: tuple(row[field] for field in FIELDS))
    with LABELS.open(encoding="utf-8", newline="") as file:
        kept = [
            row
            for row in csv.DictReader(file)
            if not (
                (row["workflow"] == "optimize" and row["kind"] in KINDS)
                or (row["workflow"] == "data-prep" and row["kind"] in DATA_PREP_KINDS)
            )
        ]
    new_text = render(kept + labelled)
    for workflow, kinds in (("optimize", KINDS), ("data-prep", DATA_PREP_KINDS)):
        for kind in kinds:
            rows = [
                row
                for row in labelled
                if row["workflow"] == workflow and row["kind"] == kind
            ]
            right = sum(row["label"] == "true" for row in rows)
            repos = len({row["repo"] for row in rows})
            print(f"{workflow} {kind}: {right} of {len(rows)} true across {repos} repositories")
    if args.write:
        LABELS.write_text(new_text, encoding="utf-8")
        return 0
    if LABELS.read_text(encoding="utf-8") != new_text:
        print(
            "oracle labels: labels.csv differs from a fresh labelling; run with --write",
            file=sys.stderr,
        )
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
