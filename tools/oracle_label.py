"""Label `optimize repeated-call` and `repeated-mask` findings with an oracle.

The oracle can prove a finding wrong.

The script checks out each repository of `tools/oracle_corpus.toml` at its `commit` under
`~/.cache/xpd-oracle`, runs `xpd optimize --format json --limit 0` there, and labels every
finding of the two kinds with Python's own `ast`, which shares no code with xpd's parser:

- false when the reported lines hold no matching expression, when control flow keeps the
  expressions apart (two arms of one branch, an earlier one inside a `try` body that the later
  one is outside, or an earlier one in a block that returns, raises, breaks or continues before
  the later one), when a name the expression reads is written, deleted or mutated in place
  between them, or when the expression calls a function whose result changes between calls;
- true otherwise, which means the oracle could not prove the finding wrong.

Each row names its repository by the short commit in the corpus entry's `label`.

`--write` replaces the rows of the two kinds in `.github/blocking-kinds/labels.csv` and keeps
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
ORACLE = "Python ast: matching expression, control flow, writes and impure calls between the lines"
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
    "randint",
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
    if isinstance(sub, ast.Delete):
        return sub.targets
    if isinstance(sub, ast.For | ast.AsyncFor):
        return [sub.target]
    if isinstance(sub, ast.With | ast.AsyncWith):
        return [item.optional_vars for item in sub.items if item.optional_vars]
    return []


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


def impure_call(node: ast.AST) -> str | None:
    for sub in ast.walk(node):
        if isinstance(sub, ast.Call):
            name = (
                sub.func.attr
                if isinstance(sub.func, ast.Attribute)
                else getattr(sub.func, "id", "")
            )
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
            if reason := kept_apart(earlier, later, parents):
                return False, reason
            if reason := written_between(function, names_read(first), earlier, later):
                return False, reason
        if reason := impure_call(first):
            return False, reason
        return True, f"`{ast.unparse(first)[:60]}` matches on lines {', '.join(map(str, lines))}"
    return False, "the reported lines hold no matching expression"


def label_repo(xpd: str, repo: dict) -> list[dict[str, str]]:
    folder = checkout(repo)
    output = run(
        xpd,
        "optimize",
        ".",
        "--format",
        "json",
        "--limit",
        "0",
        "--kind",
        ",".join(KINDS),
        cwd=folder,
    )
    data = json.loads(output)
    rows = []
    for finding in data["findings"] + data.get("advice", []):
        if finding["kind"] not in KINDS:
            continue
        path = finding["places"][0]["path"].removeprefix("./")
        lines = sorted({place["line"] for place in finding["places"]})
        source = (folder / path).read_text(encoding="utf-8", errors="replace")
        right, why = label_finding(source, finding["kind"], lines, finding["evidence"])
        rows.append(
            {
                "workflow": "optimize",
                "kind": finding["kind"],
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
    labelled = [row for repo in corpus for row in label_repo(xpd, repo)]
    labelled.sort(key=lambda row: (row["kind"], row["repo"], row["place"]))
    with LABELS.open(encoding="utf-8", newline="") as file:
        kept = [
            row
            for row in csv.DictReader(file)
            if not (row["workflow"] == "optimize" and row["kind"] in KINDS)
        ]
    new_text = render(kept + labelled)
    for kind in KINDS:
        rows = [row for row in labelled if row["kind"] == kind]
        right = sum(row["label"] == "true" for row in rows)
        repos = len({row["repo"] for row in rows})
        print(f"optimize {kind}: {right} of {len(rows)} true across {repos} repositories")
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
