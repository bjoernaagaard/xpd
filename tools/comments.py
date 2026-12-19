# /// script
# requires-python = ">=3.11,<3.15"
# dependencies = [
#   "packaging==26.3",
#   "tree-sitter==0.25.2", "tree-sitter-rust==0.24.2", "tree-sitter-python==0.25.0",
#   "tree-sitter-javascript==0.25.0", "tree-sitter-typescript==0.23.2",
#   "tree-sitter-toml==0.7.0", "tree-sitter-yaml==0.7.2", "tree-sitter-xml==0.7.0",
# ]
# ///
# Gap: enforces a cross-language tree-sitter comment policy across 12 file types; ruff and ast-grep lack multi-language comment AST linting.
# Upstream: https://github.com/ast-grep/ast-grep
import argparse
import json
import os
import re
import subprocess
import threading
import tokenize
import tomllib
from bisect import bisect_left
from collections.abc import Iterator
from concurrent.futures import ThreadPoolExecutor
from functools import cache
from importlib import import_module
from io import BytesIO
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


_THREAD_PARSERS = threading.local()


@cache
def language_grammar(language: str) -> Language:
    module = import_module("tree_sitter_" + ("typescript" if language == "tsx" else language))
    factory = {
        "tsx": "language_tsx",
        "typescript": "language_typescript",
        "xml": "language_xml",
    }.get(language, "language")
    return Language(getattr(module, factory)())


def parser(language: str) -> Parser:
    cache_map: dict[str, Parser] | None = getattr(_THREAD_PARSERS, "parsers", None)
    if cache_map is None:
        cache_map = {}
        _THREAD_PARSERS.parsers = cache_map
    existing = cache_map.get(language)
    if existing is None:
        existing = Parser(language_grammar(language))
        cache_map[language] = existing
    return existing


def has_comment_marker(path: Path, data: bytes) -> bool:
    if data.startswith((b"\xff\xfe", b"\xfe\xff")):
        return True
    if path.name == ".gitignore" or path.suffix in {".py", ".toml", ".yaml", ".yml"}:
        return b"#" in data
    if path.suffix == ".svg":
        return b"<!--" in data
    return b"//" in data or b"/*" in data or data.startswith(b"#!")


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
    if path.parts[0] == ".github" and re.fullmatch(r"# v[0-9]+(?:\.[0-9]+)*", text):
        line = source.split(b"\n")[row - 1]
        if re.search(rb"uses: [\w./-]+@[a-f0-9]{40} +#", line):
            return "version of a pinned action that Renovate reads"
    if path.name == ".pre-commit-config.yaml" and re.fullmatch(
        r"# frozen: v?[0-9]+(?:\.[0-9]+)*", text
    ):
        line = source.split(b"\n")[row - 1]
        if re.search(rb"rev: [a-f0-9]{40} +#", line):
            return "frozen hook version that prek auto-update and Renovate read"
    if path.suffix == ".toml" and re.fullmatch(r"#:schema https?://\S+", text):
        return "TOML schema directive"
    if re.fullmatch(r"(?:#|//) (?:Gap: .+|Upstream: https?://\S+)", text):
        return "ADR 0008 bespoke script exception header"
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
    if not has_comment_marker(path, data):
        return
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
        if (ROOT / path).is_file() and (path.name == ".gitignore" or path.suffix in LANGUAGES):
            yield path


def resolve_targets(paths: list[Path]) -> list[Path]:
    if not paths:
        return list(sources())
    selected: list[Path] = []
    seen: set[Path] = set()
    for raw in paths:
        candidate = (raw if raw.is_absolute() else ROOT / raw).resolve()
        try:
            rel = candidate.relative_to(ROOT)
        except ValueError:
            continue
        if (
            rel not in seen
            and candidate.is_file()
            and (rel.name == ".gitignore" or rel.suffix in LANGUAGES)
        ):
            seen.add(rel)
            selected.append(rel)
    selected.sort()
    return selected


def _audit_one(path: Path) -> tuple[list[str], int]:
    data = (ROOT / path).read_bytes()
    if not has_comment_marker(path, data):
        return [], 0
    errors: list[str] = []
    total = 0
    for row in inventory(path, data):
        total += 1
        if row["protected"]:
            continue
        fix = (
            f"keep {row['directive']} and remove or migrate its rationale"
            if "directive" in row
            else "remove it or document its required consumer"
        )
        errors.append(f"{path}:{row['line']}: ordinary comment: {fix}")
    return errors, total


def audit(paths: list[Path] | None = None) -> tuple[list[str], int]:
    targets = resolve_targets(paths or [])
    if len(targets) <= 4:
        results = [_audit_one(path) for path in targets]
    else:
        workers = min(8, os.cpu_count() or 4)
        with ThreadPoolExecutor(max_workers=workers) as pool:
            results = list(pool.map(_audit_one, targets))
    errors: list[str] = []
    total = 0
    for file_errors, file_total in results:
        errors.extend(file_errors)
        total += file_total
    return errors, total


def strip_comments(path: Path, data: bytes) -> tuple[bytes, list[dict[str, Any]]]:
    rows = [row for row in inventory(path, data) if not row["protected"]]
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


def strip(paths: list[Path]) -> None:
    for path in paths:
        stripped, removed = strip_comments(path, (ROOT / path).read_bytes())
        (ROOT / path).write_bytes(stripped)
        for row in removed:
            print(json.dumps({k: row[k] for k in ("path", "line", "text")}, ensure_ascii=False))


def main() -> int:
    args = argparse.ArgumentParser(
        description=(
            "Audit repository comments: scan emits JSON lines, files lists checked paths, "
            "lint rejects every ordinary comment, queue lists each file that holds an ordinary "
            "comment with its count, and strip deletes every ordinary comment in the named "
            "files and prints each one as a JSON line."
        )
    )
    args.add_argument("command", choices=["scan", "files", "lint", "queue", "strip"])
    args.add_argument("paths", nargs="*", type=Path, help="files for lint or strip")
    parsed = args.parse_args()
    command = parsed.command
    if command == "queue":
        for count, path in queue():
            print(f"{count}\t{path}")
        return 0
    if command == "strip":
        strip(parsed.paths)
        return 0
    if command == "lint":
        errors, total = audit(parsed.paths)
        if errors:
            print("\n".join(errors))
            return 1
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
