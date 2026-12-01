# /// script
# requires-python = ">=3.11,<3.15"
# dependencies = [
#   "packaging==26.3",
#   "tree-sitter==0.25.2", "tree-sitter-rust==0.24.2", "tree-sitter-python==0.25.0",
#   "tree-sitter-javascript==0.25.0", "tree-sitter-typescript==0.23.2",
#   "tree-sitter-toml==0.7.0", "tree-sitter-yaml==0.7.2", "tree-sitter-xml==0.7.0",
# ]
# ///
import argparse
import json
import re
import subprocess
import tokenize
import tomllib
from bisect import bisect_left
from collections.abc import Iterable, Iterator
from difflib import SequenceMatcher
from functools import cache
from importlib import import_module
from io import BytesIO
from itertools import groupby
from pathlib import Path
from typing import Any

from packaging.licenses import InvalidLicenseExpression, canonicalize_license_expression
from tree_sitter import Language, Node, Parser

ROOT = Path(__file__).resolve().parent.parent
LANGUAGES = {
    ".rs": "rust",
    ".py": "python",
    ".mjs": "javascript",
    ".js": "javascript",
    ".jsx": "javascript",
    ".cjs": "javascript",
    ".ts": "typescript",
    ".tsx": "tsx",
    ".toml": "toml",
    ".yaml": "yaml",
    ".yml": "yaml",
    ".svg": "xml",
}
BASELINE = Path(__file__).with_name("legacy.json")
REVISION = "8f1403be577f03c577f03432b3cf15871ffb3b76"


@cache
def parser(language: str) -> Parser:
    module = import_module("tree_sitter_" + ("typescript" if language == "tsx" else language))
    factory = {
        "tsx": "language_tsx",
        "typescript": "language_typescript",
        "xml": "language_xml",
    }.get(language, "language")
    return Parser(Language(getattr(module, factory)()))


def safety_reason(node: Node) -> bool:
    if node.text is None or not re.match(rb"//\s*SAFETY:\s+\S", node.text):
        return False
    statement = node.next_named_sibling
    if statement is None:
        return False
    pending = [statement]
    while pending:
        part = pending.pop()
        if part.type == "unsafe":
            return True
        if part.type not in {"block", "declaration_list"}:
            pending.extend(part.children)
    return False


def tokens(path: Path, data: bytes) -> Iterator[tuple[int, int, str]]:
    if path.name == ".gitignore":
        offset = 0
        for line in data.splitlines(keepends=True):
            if line.startswith(b"#"):
                yield offset, offset + len(line.rstrip(b"\r\n")), "comment"
            offset += len(line)
        return
    tree = parser(LANGUAGES[path.suffix]).parse(data)
    if tree.root_node.has_error:
        msg = f"{path}: invalid syntax; fix the parse error before auditing comments"
        raise ValueError(msg)
    stack = [tree.root_node]
    while stack:
        node = stack.pop()
        if node.type.lower() in {
            "comment",
            "line_comment",
            "block_comment",
            "hash_bang_line",
            "shebang",
        }:
            kind = "rustdoc" if node.child_by_field_name("doc") else node.type.lower()
            text = node.text or b""
            if (
                text.startswith(b"/**")
                and node.next_named_sibling is not None
                and node.next_named_sibling.type == "export_statement"
            ):
                kind = "exported_jsdoc"
            if path.suffix == ".rs" and safety_reason(node):
                kind = "unsafe_justification"
            yield node.start_byte, node.start_byte + len(text.rstrip(b"\r\n")), kind
        else:
            stack.extend(reversed(node.named_children))


def protection(path: Path, text: str, kind: str, row: int, source: bytes) -> str:
    if kind == "unsafe_justification":
        return "Clippy safety justification on an unsafe operation"
    if kind == "exported_jsdoc":
        return "JSDoc on an exported declaration"
    notice = re.fullmatch(r"(?:#|//|/\*|<!--) SPDX-License-Identifier: (.+?)(?: \*/| -->)?", text)
    if notice:
        try:
            canonicalize_license_expression(notice[1])
        except InvalidLicenseExpression:
            return ""
        return "SPDX source license expression"
    if re.fullmatch(
        r"(?:#|//|/\*|<!--) (?:SPDX-FileCopyrightText: |Copyright (?:\(c\) |© )?)"
        r"[0-9]{4}(?:[-, ]+[0-9]{4})* [^\n]+",
        text,
    ):
        return "source copyright notice"
    if kind == "rustdoc":
        return "Rust documentation attribute (rustdoc or derive macro input)"
    if kind in {"hash_bang_line", "shebang"} or (
        path.suffix == ".py" and row == 1 and text.startswith("#!")
    ):
        return "interpreter directive"
    if (
        path.suffix == ".py"
        and path.parts[0] == "samples"
        and re.fullmatch(r"# xpd: [\w-]+(?:, *[\w-]+)*", text)
    ):
        return "expected diagnostic read by the sample validators"
    if path.parts[0] == ".github" and re.fullmatch(
        r"# v[0-9]+(?:\.[0-9]+)*(?: # jactionlint ignore=[\w-]+)?", text
    ):
        line = source.split(b"\n")[row - 1]
        if re.search(rb"uses: [\w./-]+@[a-f0-9]{40} +#", line):
            return (
                "Dependabot version for a pinned action; jactionlint reads an attached suppression"
            )
    if path.parts[0] == ".github" and re.fullmatch(r"# jactionlint ignore=[\w-]+", text):
        return "jactionlint suppression"
    if path.suffix == ".toml" and re.fullmatch(r"#:schema https?://\S+", text):
        return "TOML schema directive"
    return ""


def python_directive(text: str, row: int, source: bytes) -> tuple[str, str]:
    if row <= 2:
        header = source.split(b"\n", 2)
        if header[row - 1].lstrip().startswith(b"#") and (
            row == 1 or re.match(rb"^[ \t\f]*(?:#|\r?$)", header[0])
        ):
            cookie = re.match(r"#.*?coding[:=][ \t]*[-\w.]+(?:[ \t]+-\*-|[ \t]*:)?", text)
            if cookie:
                return cookie[0], "Python source encoding declaration"
    directive = re.match(
        r"# (?:(?:(?:ruff|flake8): )?noqa(?:: [A-Z]+\d+(?:, *[A-Z]+\d+)*)?"
        r"|fmt: (?:off|on|skip)|(?:type|pyright|ty): ignore(?:\[[\w, -]+\])?"
        r"|pragma: no (?:cover|branch)|mypy: ignore-errors)(?=\s|$)",
        text,
    )
    return (directive[0], "Python tool directive") if directive else ("", "")


def metadata_lines(data: bytes, offsets: set[int]) -> set[int]:
    result: set[int] = set()
    for block in re.finditer(rb"(?m)^# /// script\r?\n((?:^#(?: [^\n]*)?\r?\n)*?)^# ///\r?$", data):
        if block.start() not in offsets:
            continue
        lines = block[1].splitlines()
        body = b"\n".join(line[2:] for line in lines)
        try:
            fields = tomllib.loads(body.decode())
        except tomllib.TOMLDecodeError:
            continue
        if fields.keys() - {"dependencies", "requires-python", "tool"}:
            continue
        start = data.count(b"\n", 0, block.start()) + 1
        result.update(range(start, start + len(lines) + 2))
        for a, _, _ in tokens(Path("metadata.toml"), body):
            result.discard(start + 1 + body.count(b"\n", 0, a))
    return result


def inventory(path: Path, data: bytes) -> Iterator[dict[str, Any]]:
    if path.suffix == ".py":
        encoding, _ = tokenize.detect_encoding(BytesIO(data).readline)
        data = data.decode(encoding).encode("utf-8")
    ends = [m.start() for m in re.finditer(b"\n", data)]
    spans = list(tokens(path, data))
    metadata = (
        metadata_lines(data, {a for a, _, _ in spans})
        if path.suffix == ".py" and b"# /// script" in data
        else set()
    )
    code = bytearray(data)
    for start, end, _ in spans:
        code[start:end] = re.sub(b"[^\n]", b" ", data[start:end])
    lines = bytes(code).split(b"\n")
    for start, end, kind in spans:
        first = bisect_left(ends, start)
        last = bisect_left(ends, max(start, end - 1))
        text = data[start:end].decode()
        only = [i + 1 for i in range(first, last + 1) if not lines[i].strip()]
        reason = (
            "PEP 723 script metadata"
            if first + 1 in metadata
            else protection(path, text, kind, first + 1, data)
        )
        directive = consumer = rationale = ""
        if not reason and path.suffix == ".py":
            directive, consumer = python_directive(text, first + 1, data)
            if directive:
                rationale = text[len(directive) :].strip()
                reason = "" if rationale else consumer
        yield {
            "path": str(path),
            "line": first + 1,
            "text": text,
            "only": only,
            "column": start - (ends[first - 1] + 1 if first else 0),
            "protected": reason,
            **(
                {"directive": directive, "rationale": rationale, "consumer": consumer}
                if rationale
                else {}
            ),
        }


def sources() -> Iterator[Path]:
    raw = subprocess.check_output(
        ["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard"],
        cwd=ROOT,
    )
    for name in sorted(set(raw.decode().split("\0")) - {""}):
        path = Path(name)
        if (
            (ROOT / path).is_file()
            and path.parent != Path("rule-tests/__snapshots__")
            and (path.name == ".gitignore" or path.suffix in LANGUAGES)
        ):
            yield path


def unchanged_lines(path: Path, line_count: int) -> dict[int, int]:
    patch = subprocess.check_output(
        [
            "git",
            "diff",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--unified=0",
            REVISION,
            "--",
            str(path),
        ],
        cwd=ROOT,
    )
    mapping: dict[int, int] = {}
    old = new = 1
    for match in re.finditer(rb"^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@", patch, re.M):
        old_line, old_count, new_line, new_count = (
            int(x if x is not None else 1) for x in match.groups()
        )
        old_start = old_line if old_count else old_line + 1
        new_start = new_line if new_count else new_line + 1
        mapping.update(zip(range(new, new_start), range(old, old_start), strict=True))
        old, new = old_start + old_count, new_start + new_count
    mapping.update((i, old + i - new) for i in range(new, line_count + 1))
    return mapping


def code_lines(data: bytes, comments: list[dict[str, Any]]) -> list[tuple[int, bytes]]:
    only = {line for row in comments for line in row["only"]}
    return [
        (n, text) for n, text in enumerate(data.split(b"\n"), 1) if text.strip() and n not in only
    ]


def matched_code(
    before: list[tuple[int, bytes]], after: list[tuple[int, bytes]]
) -> tuple[list[int], list[int]]:
    matcher = SequenceMatcher(None, [text for _, text in before], [text for _, text in after])
    old: list[int] = []
    new: list[int] = []
    for a, b, size in matcher.get_matching_blocks():
        old.extend(n for n, _ in before[a : a + size])
        new.extend(n for n, _ in after[b : b + size])
    return old, new


def ranges(lines: Iterable[int]) -> str:
    parts = []
    for _, run in groupby(enumerate(sorted(lines)), lambda item: item[1] - item[0]):
        group = [n for _, n in run]
        parts.append(str(group[0]) if len(group) == 1 else f"{group[0]}-{group[-1]}")
    return ",".join(parts)


def expand(value: str) -> set[int]:
    result: set[int] = set()
    for part in filter(None, value.split(",")):
        bounds = list(map(int, part.split("-")))
        result.update(range(bounds[0], bounds[-1] + 1))
    return result


def audit(*, retire: bool) -> tuple[list[str], dict[str, str], int]:
    changed = subprocess.run(
        ["git", "diff", "--no-renames", "--name-only", "-z", REVISION],
        capture_output=True,
        check=False,
        cwd=ROOT,
    )
    if changed.returncode:
        return (
            [f"Cannot compare the audit revision. Fetch it with git fetch origin {REVISION}"],
            {},
            0,
        )
    modified = set(changed.stdout.decode().split("\0"))
    baseline: dict[str, str] = json.loads(BASELINE.read_text())
    retained: dict[str, str] = {}
    errors: list[str] = []
    total = 0
    for path in sources():
        name = str(path)
        data = (ROOT / path).read_bytes()
        allowed = expand(baseline[name]) if name in baseline else set()
        kept: set[int] = set()
        matched: set[tuple[int, int, str]] = set()
        rows = list(inventory(path, data))
        mapping: dict[int, int] | None = None
        original: set[tuple[int, int, str]] | None = None
        if name in modified and allowed:
            mapping = unchanged_lines(path, data.count(b"\n") + 1)
            before = subprocess.check_output(["git", "show", f"{REVISION}:{name}"], cwd=ROOT)
            previous = list(inventory(path, before))
            before_code = code_lines(before, previous)
            old_code, new_code = matched_code(before_code, code_lines(data, rows))
            anchor_rows = [n for n, _ in before_code]
            surviving = set(old_code)
            attached = {
                r["line"]
                for r in previous
                if anchor_rows
                and anchor_rows[min(bisect_left(anchor_rows, r["line"]), len(anchor_rows) - 1)]
                in surviving
            }
            mapping = {
                new: old
                for new, old in mapping.items()
                if old in attached and bisect_left(old_code, old) == bisect_left(new_code, new)
            }
            original = {(r["line"], r["column"], r["text"]) for r in previous}
        for row in rows:
            if row["protected"]:
                continue
            line = row["line"]
            old = line if mapping is None else mapping.get(line)
            key = (old, row["column"], row["text"]) if old is not None else None
            if (
                old in allowed
                and key is not None
                and key not in matched
                and (original is None or key in original)
            ):
                matched.add(key)
                kept.add(old)
            else:
                fix = (
                    f"keep {row['directive']} and remove or migrate its rationale"
                    if "directive" in row
                    else "remove it or document its required consumer"
                )
                errors.append(f"{path}:{line}: ordinary comment: {fix}")
        if kept:
            retained[name] = ranges(kept)
            total += len(kept)
    if not retire:
        for name, value in baseline.items():
            if value != retained.get(name):
                errors.append(
                    f"{name}: legacy occurrences disappeared: run uv run tools/comments.py retire"
                )
    return errors, retained, total


def strip_comments(
    path: Path, data: bytes, original_lines: set[int] | None
) -> tuple[bytes, list[dict[str, Any]]]:
    rows = [row for row in inventory(path, data) if not row["protected"]]
    if original_lines is not None:
        mapping = unchanged_lines(path, data.count(b"\n") + 1)
        rows = [row for row in rows if mapping.get(row["line"]) in original_lines]
    starts = [0, *(m.end() for m in re.finditer(b"\n", data))]
    lines = data.split(b"\n")
    touched: set[int] = set()
    for row in sorted(rows, key=lambda row: (row["line"], row["column"]), reverse=True):
        first = row["line"] - 1
        start = starts[first] + row["column"]
        parts = row["text"].encode().split(b"\n")
        keep = row.get("directive", "").encode()
        for offset, part in enumerate(parts):
            index = first + offset
            column = start - starts[index] if offset == 0 else lines[index].find(part)
            lines[index] = (
                lines[index][:column]
                + (keep if offset == 0 else b"")
                + lines[index][column + len(part) :]
            )
            touched.add(index)
    kept: list[bytes] = []
    after_removed = False
    for index, line in enumerate(lines):
        if index in touched and not line.strip():
            after_removed = True
            continue
        blank_after_gap = after_removed and not line.strip() and (not kept or not kept[-1].strip())
        after_removed = False
        if not blank_after_gap:
            kept.append(line.rstrip() if index in touched else line)
    return b"\n".join(kept), rows


def queue() -> Iterator[tuple[int, Path]]:
    for path in sources():
        count = sum(not row["protected"] for row in inventory(path, (ROOT / path).read_bytes()))
        if count:
            yield count, path


def strip(targets: list[str]) -> None:
    for target in targets:
        name, _, original = target.partition(":")
        path = Path(name)
        stripped, removed = strip_comments(
            path, (ROOT / path).read_bytes(), expand(original) if original else None
        )
        (ROOT / path).write_bytes(stripped)
        for row in removed:
            print(json.dumps({k: row[k] for k in ("path", "line", "text")}, ensure_ascii=False))


def main() -> int:
    args = argparse.ArgumentParser(
        description=(
            "Audit repository comments: scan emits JSON lines, files lists checked paths, "
            "lint enforces the comment policy, retire updates tools/legacy.json, queue lists "
            "each file that still holds an ordinary comment with its count, and strip deletes "
            "every ordinary comment in the named files and prints each one as a JSON line. "
            "strip takes FILE for the whole file, or FILE:RANGES for the comments on those "
            f"lines of the file at revision {REVISION[:7]}, such as rules/a.yml:3-5,9."
        )
    )
    args.add_argument("command", choices=["scan", "files", "lint", "retire", "queue", "strip"])
    args.add_argument("paths", nargs="*", help="FILE or FILE:RANGES for strip")
    parsed = args.parse_args()
    command = parsed.command
    if command == "queue":
        for count, path in queue():
            print(f"{count}\t{path}")
        return 0
    if command == "strip":
        strip(parsed.paths)
        return 0
    if command in {"lint", "retire"}:
        retire = command == "retire"
        errors, retained, total = audit(retire=retire)
        if errors:
            print("\n".join(errors))
            return 1
        if retire:
            BASELINE.write_text(json.dumps(retained, indent=2) + "\n")
        print(f"Comment policy passed ({total} reviewed occurrences).")
        return 0
    for path in sources():
        if command == "files":
            print(path)
        else:
            for item in inventory(path, (ROOT / path).read_bytes()):
                print(json.dumps(item, ensure_ascii=False))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
