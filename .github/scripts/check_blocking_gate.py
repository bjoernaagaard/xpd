"""Fail when a finding kind may block without oracle proof or remains unclassified.

`src/ledger/blocking_kinds.txt` names the kinds that may stop a recorded run or
`xpd audit --strict-clean` (`<workflow> <kind>`) and explicitly accounts for every other static
finding kind across all 10 non-presentation `ProvenKinds` workflows under `# advice-only:`
(`<workflow> <kind> | <reason>`). Each promoted kind needs rows in
`.github/blocking-kinds/labels.csv` that clear two bars. Overall: at least 30 from at least 2
repositories, at least 90% true, and a Wilson 95% lower bound of at least 75%. Held-out: at least
10 from at least 2 repositories whose `split` in `tools/oracle_corpus.toml` is `heldout`, at least
90% true, and a Wilson 95% lower bound of at least 75%. Each finding counts once. A finding is
`workflow`, `kind`, `repo`, `commit` and `place`, and `why` is free text that never changes it.
The kinds of `EXPRESSION_KINDS` may report several expressions on one line, so a `true` finding
also holds the expression `why` names as `` `<expression>` matches on lines <n>, <n> ``, compared
by its Python syntax tree. A `true` row whose `why` has another shape, or whose expression neither
parses nor is the exact 60-character cut `tools/oracle_label.py` writes, fails the gate. A `false`
row of such a kind is the only finding at its place. Every `label` must be `true` or
`false`, every corpus `name` must appear once, and every labelled repository must be in the corpus
with `split` `dev` or `heldout`.
No kind may decide for itself, so only `src/ledger.rs` may define `fn blocks(self)`.
"""

import ast
import collections
import csv
import math
import pathlib
import re
import sys
import tomllib

ROOT = pathlib.Path(__file__).resolve().parents[2]
TABLE = ROOT / "src/ledger/blocking_kinds.txt"
LABELS = ROOT / ".github/blocking-kinds/labels.csv"
CORPUS = ROOT / "tools/oracle_corpus.toml"
MIN_LABELS, MIN_REPOSITORIES, MIN_PRECISION, MIN_LOWER_BOUND = 30, 2, 0.90, 0.75
MIN_HELDOUT_LABELS, MIN_HELDOUT_REPOSITORIES = 10, 2
SPLITS = ("dev", "heldout")
LABEL_VALUES = ("true", "false")
EXPRESSION_KINDS = frozenset({("optimize", "repeated-call"), ("optimize", "repeated-mask")})

PROVEN_KIND_WORKFLOWS: tuple[tuple[str, str], ...] = (
    ("data-prep", "src/data_prep.rs"),
    ("discover", "src/discover.rs"),
    ("dspy", "src/dspy.rs"),
    ("feature-engineering", "src/feature_engineering.rs"),
    ("harden", "src/harden.rs"),
    ("math-opt", "src/math_opt.rs"),
    ("modeling", "src/modeling.rs"),
    ("optimize", "src/optimize.rs"),
    ("time-series", "src/time_series.rs"),
    ("untangle", "src/untangle.rs"),
)


def to_kebab(name: str) -> str:
    return re.sub(r"(?<!^)(?=[A-Z])", "-", name).lower()


def tokenize_rust(source: str) -> list[tuple[str, str]]:
    tokens: list[tuple[str, str]] = []
    i = 0
    n = len(source)
    while i < n:
        ch = source[i]
        if ch.isspace():
            i += 1
            continue
        if source[i : i + 2] == "//":
            i += 2
            while i < n and source[i] != "\n":
                i += 1
            continue
        if source[i : i + 2] == "/*":
            i += 2
            cdepth = 1
            while i < n and cdepth > 0:
                if source[i : i + 2] == "/*":
                    cdepth += 1
                    i += 2
                elif source[i : i + 2] == "*/":
                    cdepth -= 1
                    i += 2
                else:
                    i += 1
            continue
        raw_match = re.match(r'(?:b|c)?r(#*)"', source[i:])
        if raw_match:
            hashes = raw_match.group(1)
            start = i
            i += len(raw_match.group(0))
            closer = '"' + hashes
            end = source.find(closer, i)
            i = (end + len(closer)) if end != -1 else n
            tokens.append(("lit", source[start:i]))
            continue
        if ch == '"' or (source[i : i + 2] in ('b"', 'c"')):
            start = i
            i += 2 if ch in ("b", "c") else 1
            while i < n:
                if source[i] == "\\":
                    i += 2
                elif source[i] == '"':
                    i += 1
                    break
                else:
                    i += 1
            tokens.append(("lit", source[start:i]))
            continue
        char_match = re.match(
            r"b?'(?:\\(?:x[0-9a-fA-F]{2}|u\{[0-9a-fA-F_]+\}|.)|[^'\\])'", source[i:]
        )
        if char_match:
            tokens.append(("lit", char_match.group(0)))
            i += len(char_match.group(0))
            continue
        if ch == "'":
            life_match = re.match(r"'[A-Za-z_][A-Za-z0-9_]*", source[i:])
            if life_match:
                tokens.append(("life", life_match.group(0)))
                i += len(life_match.group(0))
                continue
        ident_match = re.match(r"[A-Za-z_][A-Za-z0-9_]*", source[i:])
        if ident_match:
            tokens.append(("ident", ident_match.group(0)))
            i += len(ident_match.group(0))
            continue
        if source[i : i + 2] == "::":
            tokens.append(("punct", "::"))
            i += 2
            continue
        tokens.append(("punct", ch))
        i += 1
    return tokens


def extract_kind_variants(source: str, rel_path: str, workflow: str) -> list[str]:
    tokens = tokenize_rust(source)
    body_start = None
    top_depth = 0
    for idx in range(len(tokens) - 2):
        tok = tokens[idx]
        if (
            top_depth == 0
            and tok == ("ident", "enum")
            and tokens[idx + 1][0] == "ident"
            and tokens[idx + 1][1] in ("Kind", "UntangleKind")
            and tokens[idx + 2] == ("punct", "{")
        ):
            body_start = idx + 3
            break
        if tok[0] == "punct" and tok[1] in "([{":
            top_depth += 1
        elif tok[0] == "punct" and tok[1] in ")]}":
            top_depth -= 1
    if body_start is None:
        raise RuntimeError(f"cannot locate Kind enum in {rel_path} for workflow `{workflow}`")

    body: list[tuple[str, str]] = []
    brace_depth = 1
    pos = body_start
    while pos < len(tokens) and brace_depth > 0:
        tok = tokens[pos]
        if tok == ("punct", "{"):
            brace_depth += 1
            body.append(tok)
        elif tok == ("punct", "}"):
            brace_depth -= 1
            if brace_depth > 0:
                body.append(tok)
        else:
            body.append(tok)
        pos += 1

    variants: list[list[tuple[str, str]]] = []
    cur: list[tuple[str, str]] = []
    depth = 0
    angle_depth = 0
    j = 0
    while j < len(body):
        tok = body[j]
        prev = body[j - 1] if j > 0 else ("", "")
        if depth == 0 and angle_depth == 0 and tok == ("punct", ","):
            variants.append(cur)
            cur = []
            j += 1
            continue
        if depth == 0 and tok == ("punct", "<"):
            starts_angle = angle_depth > 0 or prev in (("punct", "::"), ("punct", "="))
            if starts_angle:
                angle_depth += 1
                cur.append(tok)
                j += 1
                continue
        if depth == 0 and angle_depth > 0 and tok == ("punct", ">"):
            angle_depth -= 1
            cur.append(tok)
            j += 1
            continue
        if tok[0] == "punct" and tok[1] in "([{":
            depth += 1
        elif tok[0] == "punct" and tok[1] in ")]}":
            depth -= 1
        cur.append(tok)
        j += 1
    if depth != 0 or angle_depth != 0:
        raise RuntimeError(
            f"unbalanced delimiters while parsing Kind enum in {rel_path} for `{workflow}` "
            f"(depth={depth}, angle_depth={angle_depth})"
        )
    if cur:
        variants.append(cur)

    names: list[str] = []
    for item in variants:
        k = 0
        while k + 1 < len(item) and item[k] == ("punct", "#") and item[k + 1] == ("punct", "["):
            k += 2
            adepth = 1
            while k < len(item) and adepth > 0:
                if item[k] == ("punct", "["):
                    adepth += 1
                elif item[k] == ("punct", "]"):
                    adepth -= 1
                k += 1
        if k >= len(item):
            continue
        head = item[k]
        if head[0] != "ident" or not re.match(r"^[A-Z][A-Za-z0-9_]*$", head[1]):
            rendered = " ".join(t[1] for t in item[k:])
            raise RuntimeError(
                f"unrecognized Kind enum entry in {rel_path} for `{workflow}`: {rendered!r}"
            )
        names.append(to_kebab(head[1]))
    return names


def enumerate_workflow_kinds() -> set[tuple[str, str]]:
    found: set[tuple[str, str]] = set()
    for workflow, rel_path in PROVEN_KIND_WORKFLOWS:
        text = (ROOT / rel_path).read_text(encoding="utf-8")
        for kind in extract_kind_variants(text, rel_path, workflow):
            found.add((workflow, kind))
    return found


TRUE_EXPRESSION_WHY = re.compile(r"^`([^`]+)` matches on lines \d+(?:, \d+)*$")
TRUNCATED_EXPRESSION_LENGTH = 60


def finding_expression(label: str, why: str) -> str | None:
    """Return the expression an `EXPRESSION_KINDS` row names, or None when its `why` is malformed.

    A `true` row must hold `why` exactly as `tools/oracle_label.py` writes it, one expression in
    backticks followed by `matches on lines` and the line numbers. The expression is normalised
    by its Python syntax tree, or by its whitespace when it is the 60-character cut of
    `ast.unparse(first)[:60]` that no longer parses, a call or subscript cut inside its brackets.
    A `false` row names no expression, so it is the only finding at its place.
    """
    if label == "false":
        return ""
    quoted = TRUE_EXPRESSION_WHY.match(why)
    if quoted is None:
        return None
    raw_code = quoted.group(1)
    try:
        return ast.dump(ast.parse(raw_code, mode="eval"))
    except SyntaxError:
        truncated = (
            len(raw_code) == TRUNCATED_EXPRESSION_LENGTH
            and raw_code == raw_code.lstrip()
            and ("(" in raw_code or "[" in raw_code)
            and re.match(r"^[A-Za-z_]", raw_code) is not None
        )
        return " ".join(raw_code.split()) if truncated else None


def wilson_lower_bound(right: int, total: int, z: float = 1.96) -> float:
    if total == 0:
        return 0.0
    share = right / total
    centre = share + z * z / (2 * total)
    spread = z * math.sqrt(share * (1 - share) / total + z * z / (4 * total * total))
    return (centre - spread) / (1 + z * z / total)


def bar_failures(
    name: str, counts: collections.Counter, repos: set[str], min_labels: int, min_repos: int
) -> list[str]:
    right, wrong = counts["true"], counts["false"]
    total = right + wrong
    precision = right / total if total else 0.0
    lower = wilson_lower_bound(right, total)
    reasons = []
    if total < min_labels:
        reasons.append(f"{name}: {total} labels, needs {min_labels}")
    if len(repos) < min_repos:
        reasons.append(f"{name}: labels from {len(repos)} repositories, needs {min_repos}")
    if precision < MIN_PRECISION:
        reasons.append(f"{name}: precision {precision:.0%}, needs {MIN_PRECISION:.0%}")
    if lower < MIN_LOWER_BOUND:
        reasons.append(f"{name}: Wilson lower bound {lower:.0%}, needs {MIN_LOWER_BOUND:.0%}")
    return reasons


def main() -> int:
    all_kinds = enumerate_workflow_kinds()
    errors: list[str] = []
    split_of: dict[str, str] = {}
    corpus_names: set[str] = set()
    for repo in tomllib.loads(CORPUS.read_text(encoding="utf-8"))["repo"]:
        name, split = repo.get("name"), repo.get("split")
        if not name:
            errors.append(f"oracle_corpus.toml: a [[repo]] has no `name` (url {repo.get('url')!r})")
            continue
        if name in corpus_names:
            errors.append(
                f"oracle_corpus.toml: duplicate repo name `{name}` (split {split!r}, earlier "
                f"split {split_of.get(name)!r}); each repository must appear once"
            )
            split_of.pop(name, None)
            continue
        corpus_names.add(name)
        if split not in SPLITS:
            errors.append(
                f"oracle_corpus.toml: repo `{name}` has split {split!r}, needs {SPLITS}"
            )
            continue
        split_of[name] = split

    labels = collections.defaultdict(collections.Counter)
    repositories = collections.defaultdict(set)
    heldout_labels = collections.defaultdict(collections.Counter)
    heldout_repositories = collections.defaultdict(set)
    unknown_repositories: set[str] = set()
    expressions_at: dict[tuple[str, ...], set[str]] = collections.defaultdict(set)
    duplicate_rows: collections.Counter = collections.Counter()
    with LABELS.open(encoding="utf-8", newline="") as file:
        for line_number, row in enumerate(csv.DictReader(file), start=2):
            key = (row["workflow"], row["kind"])
            if row["label"] not in LABEL_VALUES:
                errors.append(
                    f"labels.csv:{line_number}: label {row['label']!r} is not one of {LABEL_VALUES}"
                )
                continue
            expression = (
                finding_expression(row["label"], row["why"]) if key in EXPRESSION_KINDS else ""
            )
            if expression is None:
                errors.append(
                    f"labels.csv:{line_number}: `{key[0]} {key[1]}` true row why {row['why']!r} "
                    "must be `<expression>` matches on lines <n>, <n>, with one whole expression "
                    "or its exact 60-character cut"
                )
                continue
            seen = expressions_at[(*key, row["repo"], row["commit"], row["place"])]
            if seen and (not expression or "" in seen or expression in seen):
                duplicate_rows[key] += 1
                continue
            seen.add(expression)
            labels[key][row["label"]] += 1
            repositories[key].add(row["repo"])
            split = split_of.get(row["repo"])
            if split is None:
                unknown_repositories.add(row["repo"])
            elif split == "heldout":
                heldout_labels[key][row["label"]] += 1
                heldout_repositories[key].add(row["repo"])
    errors.extend(
        f"labels.csv: repo `{repo}` has no `split` in oracle_corpus.toml"
        for repo in sorted(unknown_repositories)
    )

    promoted: list[tuple[str, str]] = []
    advice: dict[tuple[str, str], str] = {}

    for raw in TABLE.read_text(encoding="utf-8").splitlines():
        line = raw.strip()
        if not line:
            continue
        if line.startswith("# advice-only:"):
            entry = line.removeprefix("# advice-only:").strip()
            if "|" not in entry:
                errors.append(f"blocking_kinds.txt: `{line}` must be `# advice-only: <workflow> <kind> | <reason>`")
                continue
            head, reason = (part.strip() for part in entry.split("|", 1))
            parts = head.split(" ", 1)
            if len(parts) != 2 or " " in parts[1]:
                errors.append(f"blocking_kinds.txt: `{head}` is not `<workflow> <kind>`")
                continue
            if not reason:
                errors.append(f"blocking_kinds.txt: advice-only `{head}` is missing a reason")
                continue
            key = (parts[0], parts[1])
            if key in advice:
                errors.append(f"blocking_kinds.txt: duplicate advice-only entry `{head}`")
                continue
            advice[key] = reason
            continue
        if line.startswith("#"):
            continue
        parts = line.split(" ", 1)
        if len(parts) != 2 or " " in parts[1]:
            errors.append(f"blocking_kinds.txt: `{line}` is not `<workflow> <kind>`")
            continue
        promoted.append((parts[0], parts[1]))

    promoted_set = set(promoted)
    if len(promoted_set) != len(promoted):
        errors.append("blocking_kinds.txt: duplicate promoted blocking kind")

    for key in promoted:
        if key not in all_kinds:
            errors.append(f"blocking_kinds.txt: promoted `{key[0]} {key[1]}` is not a static kind of `{key[0]}`")
        if key in advice:
            errors.append(f"blocking_kinds.txt: `{key[0]} {key[1]}` is listed as both promoted and advice-only")
        if duplicate_rows[key]:
            errors.append(
                f"labels.csv: `{key[0]} {key[1]}` repeats {duplicate_rows[key]} labelled findings "
                "(same repo, commit and place, and for a true row of an expression kind the same "
                "expression); "
                "each finding counts once"
            )
        reasons = bar_failures(
            "overall bar", labels[key], repositories[key], MIN_LABELS, MIN_REPOSITORIES
        ) + bar_failures(
            "held-out bar",
            heldout_labels[key],
            heldout_repositories[key],
            MIN_HELDOUT_LABELS,
            MIN_HELDOUT_REPOSITORIES,
        )
        if reasons:
            errors.append(f"`{key[0]} {key[1]}` blocks without proof: " + "; ".join(reasons))

    for key in sorted(advice):
        if key not in all_kinds:
            errors.append(f"blocking_kinds.txt: advice-only `{key[0]} {key[1]}` is not a static kind of `{key[0]}`")

    unclassified = sorted(all_kinds - promoted_set - set(advice))
    for workflow, kind in unclassified:
        errors.append(f"unclassified static kind `{workflow} {kind}` (promote with oracle proof or record under `# advice-only:`)")

    for path in sorted((ROOT / "src").rglob("*.rs")):
        if path != ROOT / "src/ledger.rs" and re.search(
            r"fn blocks\(self\)", path.read_text(encoding="utf-8")
        ):
            errors.append(f"{path.relative_to(ROOT)}: a kind decides for itself whether it blocks")

    for error in errors:
        print(f"blocking gate: {error}", file=sys.stderr)
    print(
        f"blocking gate: {len(promoted)} blocking kinds, {len(advice)} advice-only kinds, "
        f"{len(unclassified)} unclassified, {len(errors)} failures"
    )
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
