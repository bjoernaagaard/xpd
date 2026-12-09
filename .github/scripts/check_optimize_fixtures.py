"""Fail when `xpd check --rule optimize` repeats a call that control flow keeps apart, or misses a true one.

The check writes a throwaway Git project and reads `xpd check . --rule optimize --format json`:

- Not `repeated-call`: a retry loop whose `try` body returns the call and whose last line
  calls it again (pudl `helpers.retry`), a call in a `try` body repeated after the `try`,
  calls on the two arms of an `if`, a nested closure mutating `nonlocal` state, a NumPy
  `Generator` PRNG draw, and consecutive `if` guards testing the same variable against
  disjoint literals.
- `repeated-call` and `repeated-mask`: the same call or mask computed twice in a row.
- No finding of `optimize`, `harden`, or `untangle` points into a `.pyi` stub that declares
  the same functions.

Usage: check_optimize_fixtures.py XPD
"""

import ast
import json
import subprocess
import sys
import tempfile
from pathlib import Path

from _gate_lib import drop_git_environment

FILES = {
    "retry.py": """\
import time


def retry(func, retry_on, max_retries=5, **kwargs):
    for try_count in range(max_retries):
        try:
            return func(**kwargs)
        except retry_on:
            time.sleep(2**try_count)
    return func(**kwargs)
""",
    "fallback.py": """\
def load(read, path):
    try:
        text = read(path)
    except OSError:
        text = ""
    return text or read(path)
""",
    "branches.py": """\
def pick(compute, flag, value):
    if flag:
        result = compute(value)
    else:
        result = compute(value) * 2
    return result
""",
    "nonlocal_closure.py": """\
def allocate(size):
    offset = 0

    def alloc(width):
        nonlocal offset
        start = offset
        offset += width
        return start

    first = alloc(size)
    second = alloc(size)
    return first, second
""",
    "rng_generator.py": """\
import numpy as np


def draw_pair(shape, rng=None):
    gen = np.random.default_rng(0) if rng is None else rng
    z1 = gen.standard_normal(shape)
    z2 = gen.standard_normal(shape)
    return z1, z2
""",
    "disjoint_if.py": """\
def resolve(compute, kind, value):
    bound = None
    radius = None
    if kind == "ridge" and bound is None:
        bound = compute(value)
    elif kind != "ols" and bound is None:
        bound = 1.0
    if kind == "l1_l2" and radius is None and bound is not None:
        radius = compute(value)
    return bound, radius
""",
    "repeat.py": """\
def twice(compute, value):
    first = compute(value)
    second = compute(value)
    return first + second


def masked(frame):
    low = frame[frame["a"] > 1]["b"].sum()
    high = frame[frame["a"] > 1]["c"].sum()
    return low + high
""",
    "rng_loop.py": """\
def paths(simulate, rng, n):
    out = []
    for _ in range(n):
        out.append(simulate(n, rng))
    return out
""",
    "with_loop.py": """\
def run(context, steps):
    for step in steps:
        with context(mode="xml"):
            step()
""",
    "closure_loop.py": """\
def recurse(z, eps, phi, n):
    for t in range(1, n):

        def lag(k):
            return z[t - k] if t - k >= 0 else 0.0

        z[t] = phi * lag(1) + eps[t]
    return z


def recurse_outer(z, phi, n):
    t = 0

    def lag(k):
        return z[t - k]

    for t in range(1, n):
        z[t] = phi * lag(1)
    return z
""",
    "effectful_helper.py": """\
def push(seen, value):
    seen.append(value)
    return len(seen)


def twice(seen, value):
    return push(seen, value) + push(seen, value)
""",
    "pure_helper.py": """\
def cov(x, y):
    return (x * y) - (x + y)


def spread(a, b):
    return cov(a, b) / (1.0 + cov(a, b))
""",
    "pure_helper_loop.py": """\
def cov(x, y):
    return (x * y) - (x + y)


def scale(xs, a):
    out = []
    for x in xs:
        out.append(x * cov(a, a))
    return out
""",
    "loader.py": """\
from sys import modules as _modules
from types import ModuleType as _ModuleType


def _load_section(stem, source):
    module = _ModuleType(f"{__name__}.{stem}")
    _modules[module.__name__] = module
    exec(source, module.__dict__)
    globals().update(vars(module))


_load_section("one", "VALUE = 1")
""",
    "announce.py": """\
def announce():
    print("loaded")


announce()
""",
    "stubbed.py": """\
def area(width, height):
    return width * height


def perimeter(width, height):
    return 2 * (width + height)
""",
    "stubbed.pyi": """\
def area(width: float, height: float) -> float: ...
def perimeter(width: float, height: float) -> float: ...
""",
    "bagging.py": """\
import numpy as np
from sklearn.base import BaseEstimator, clone


def bootstrap_models(
    base: BaseEstimator, X: np.ndarray, y: np.ndarray, draws: np.ndarray
) -> list[BaseEstimator]:
    return [clone(base).fit(X[draw], y[draw]) for draw in draws]


def fresh_clones(base: BaseEstimator, n: int) -> list[BaseEstimator]:
    return [clone(base) for _ in range(n)]
""",
    "mutated_factory_loop.py": """\
import copy


def chained_fit(make_estimator, cfg, xs, ys, draws):
    return [make_estimator(cfg).fit(xs[draw], ys[draw]) for draw in draws]


def assigned_fit(make_estimator, cfg, xs, ys, draws):
    fitted = []
    for draw in draws:
        est = make_estimator(cfg)
        est.fit(xs[draw], ys[draw])
        fitted.append(est)
    return fitted


def assigned_index_write(alloc_buffer, n, vals):
    out = []
    for val in vals:
        buf = alloc_buffer(n)
        buf[0] = val
        out.append(buf)
    return out


def copied_templates(template, n):
    return [copy.deepcopy(template) for _ in range(n)]
""",
    "loop_writes_soundness.py": """\
import math

import numpy as np
from scipy.integrate import quad


def weighted_integrals(rates: list[float], end: float) -> float:
    total = 0.0
    for rate in rates:

        def integrand(s: float, r: float = rate) -> float:
            return math.exp(-r * s)

        value, _ = quad(integrand, 0.0, end)
        total += value
    return total


def deactivate(active: np.ndarray, done: np.ndarray) -> None:
    active[done] = False


def run(n: int, steps: int) -> int:
    active = np.ones(n, dtype=bool)
    total = 0
    for step in range(steps):
        idx = np.flatnonzero(active)
        total += idx.size
        deactivate(active, idx[: step % 2])
    return total


def drop_one_alias(costs: np.ndarray) -> list[float]:
    kept_all = np.ones(costs.size, dtype=bool)
    order = costs.argsort().tolist()
    out = []
    for kept in (kept_all,):
        for drop in order:
            kept[drop] = False
            out.append(np.where(kept_all, costs, 0.0).sum().item())
    return out


def drop_tuple_alias(up_costs: np.ndarray, down_costs: np.ndarray) -> list[float]:
    kept_up = np.ones(up_costs.size, dtype=bool)
    kept_down = np.ones(down_costs.size, dtype=bool)
    up_order = up_costs.argsort().tolist()
    down_order = down_costs.argsort().tolist()
    out = []
    for kept, order, upward in ((kept_up, up_order, True), (kept_down, down_order, False)):
        for drop in order:
            kept[drop] = False
            arr = np.where(kept_up, up_costs, 0.0) if upward else np.where(kept_down, down_costs, 0.0)
            out.append(arr.sum().item())
    return out
""",
    "factory_loop.py": """\
import numpy as np


class Prior:
    def __init__(self, n: int) -> None:
        self.scale = np.ones(n)


def new_prior(n: int) -> Prior:
    return Prior(n)


def new_prior_via_local(n: int) -> Prior:
    state = Prior(n)
    return state


def priors(periods: list[int], n: int) -> list[Prior]:
    return [new_prior(n) for _ in periods]


def priors_local(periods: list[int], n: int) -> list[Prior]:
    return [new_prior_via_local(n) for _ in periods]
""",
}

NOT_REPEATED = [
    "retry.py",
    "fallback.py",
    "branches.py",
    "nonlocal_closure.py",
    "rng_generator.py",
    "disjoint_if.py",
    "effectful_helper.py",
]
NOT_INVARIANT = [
    "rng_loop.py",
    "with_loop.py",
    "closure_loop.py",
    "bagging.py",
    "mutated_factory_loop.py",
    "loop_writes_soundness.py",
    "factory_loop.py",
]
REPEATED = [("repeated-call", "repeat.py"), ("repeated-mask", "repeat.py")]
DIRECT_FIX = [
    ("repeated-call", "pure_helper.py", "spread(3.0, 4.0)"),
    ("loop-invariant-call", "pure_helper_loop.py", "scale([1.0, 2.0], 3.0)"),
]
NAMESPACE_LOADER = "loader.py"
IMPORT_SIDE_EFFECT = "announce.py"
PACKS = ["optimize", "untangle", "harden"]


def check_issues(xpd: str, project: Path, pack: str) -> list[dict]:
    result = subprocess.run(
        [xpd, "check", ".", "--rule", pack, "--format", "json"],
        cwd=project,
        check=False,
        capture_output=True,
        text=True,
    )
    return json.loads(result.stdout).get("issues", [])


def commit_all(project: Path) -> None:
    for args in [["init", "-q"], ["add", "-A"], ["commit", "-q", "--no-gpg-sign", "-m", "x"]]:
        subprocess.run(
            ["git", "-c", "user.name=check", "-c", "user.email=check@example.invalid", *args],
            cwd=project,
            check=True,
            capture_output=True,
        )


def evaluate(source: str, expression: str) -> str:
    """What `expression` prints after `source` runs, in a separate Python process."""
    result = subprocess.run(
        [sys.executable, "-"],
        input=f"{source}\nprint(repr({expression}))\n",
        check=False,
        capture_output=True,
        text=True,
    )
    return result.stdout + result.stderr


def check_direct_fixes(xpd: str, tmp: Path, optimize: list[dict]) -> list[str]:
    errors = []
    fixes = {
        (issue["rule"], issue["file"].removeprefix("./")): issue.get("fix") for issue in optimize
    }
    project = tmp / "fixed"
    project.mkdir()
    for rule, name, expression in DIRECT_FIX:
        if fixes.get((rule, name)) != "unsafe":
            errors.append(
                f"{name}: {rule} has no direct unsafe fix (fix={fixes.get((rule, name))!r})"
            )
            continue
        before = FILES[name]
        target = project / name
        target.write_text(before, encoding="utf-8")
        subprocess.run(
            [xpd, "check", name, "--rule", rule, "--fix", "--unsafe-fixes", "--format", "json"],
            cwd=project,
            check=False,
            capture_output=True,
            text=True,
        )
        after = target.read_text(encoding="utf-8")
        if after == before:
            errors.append(f"{name}: the {rule} fix left the file unchanged")
            continue
        try:
            ast.parse(after)
        except SyntaxError as exc:
            errors.append(f"{name}: the {rule} fix broke the syntax: {exc}")
            continue
        left = {
            issue["rule"]
            for issue in check_issues(xpd, project, rule)
            if issue["file"].removeprefix("./") == name
        }
        if rule in left:
            errors.append(f"{name}: {rule} still fires after its fix")
        if evaluate(before, expression) != evaluate(after, expression):
            errors.append(f"{name}: the {rule} fix changed what {expression} returns")
    return errors


def main() -> int:
    drop_git_environment()
    xpd = str(Path(sys.argv[1]).resolve())
    errors = []
    with tempfile.TemporaryDirectory(prefix="xpd-optimize-fixtures-") as tmp:
        project = Path(tmp) / "fixtures"
        project.mkdir()
        for name, text in FILES.items():
            (project / name).write_text(text, encoding="utf-8")
        commit_all(project)
        optimize = check_issues(xpd, project, "optimize")
        places = {(issue["rule"], issue["file"].removeprefix("./")) for issue in optimize}
        errors.extend(
            f"{name}: reported as repeated-call, though it is not a redundant pure call"
            for name in NOT_REPEATED
            if ("repeated-call", name) in places
        )
        errors.extend(
            f"{name}: reported as loop-invariant-call, though the call reads what the loop"
            " changes or runs for its effect"
            for name in NOT_INVARIANT
            if ("loop-invariant-call", name) in places
        )
        errors.extend(check_direct_fixes(xpd, Path(tmp), optimize))
        side_effects = {
            issue["file"].removeprefix("./")
            for issue in check_issues(xpd, project, "python/import-side-effect")
        }
        if NAMESPACE_LOADER in side_effects:
            errors.append(
                f"{NAMESPACE_LOADER}: a call that builds the module namespace is reported"
                " as import-side-effect"
            )
        if IMPORT_SIDE_EFFECT not in side_effects:
            errors.append(f"{IMPORT_SIDE_EFFECT}: import-side-effect was not reported")
        errors.extend(
            f"{name}: {kind} was not reported"
            for kind, name in REPEATED
            if (kind, name) not in places
        )
        for pack in PACKS:
            issues = optimize if pack == "optimize" else check_issues(xpd, project, pack)
            errors.extend(
                f"{pack}: {issue['rule']} points into the stub {issue['file']}"
                for issue in issues
                if issue["file"].endswith(".pyi")
            )
    for error in errors:
        print(f"optimize fixtures: {error}", file=sys.stderr)
    print(f"optimize fixtures: {len(errors)} failures")
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
