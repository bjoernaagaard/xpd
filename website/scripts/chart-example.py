# ruff: noqa: INP001

import ast
import csv
import json
import os
import runpy
import sys
import zlib
from collections.abc import Callable
from hashlib import sha256
from importlib.metadata import PackageNotFoundError, version
from pathlib import Path
from tempfile import TemporaryDirectory
from typing import Any
from zipfile import BadZipFile, ZipFile

MAX_TABLE_ROWS = 50
METADATA_ASSIGNMENT_ERROR = "The metadata section must assign one literal EXAMPLE"
SPLIT_ERROR = "An example needs one top-level make_before, make_after and EXAMPLE, and a preamble"
VARIANTS = ("before", "after")
CHART_RENDER_LIBRARIES = (
    "great-tables",
    "matplotlib",
    "narwhals",
    "numpy",
    "pandas",
    "plotly",
    "pyarrow",
    "seaborn",
)
CHART_WORK_FILES = (
    "preamble.py",
    "metadata.py",
    *(f"{variant}.{ext}" for variant in VARIANTS for ext in ("py", "json", "adapter.json")),
)


def _section_name(node: ast.stmt) -> str:
    match node:
        case ast.FunctionDef(name="make_before" | "make_after" as name):
            return name.removeprefix("make_")
        case ast.Assign(targets=[ast.Name(id="EXAMPLE")]):
            return "metadata"
        case _:
            return "preamble"


def split_sections(source: Path) -> list[str]:
    lines = source.read_text(encoding="utf-8").splitlines(keepends=True)
    sections: dict[str, list[str]] = {"preamble": [], "before": [], "after": [], "metadata": []}
    counts = dict.fromkeys(sections, 0)
    for node in ast.parse("".join(lines)).body:
        name = _section_name(node)
        counts[name] += 1
        first = min([node.lineno, *(item.lineno for item in getattr(node, "decorator_list", []))])
        sections[name].append("".join(lines[first - 1 : node.end_lineno]))
    if counts["preamble"] == 0 or any(
        counts[name] != 1 for name in ("before", "after", "metadata")
    ):
        raise ValueError(SPLIT_ERROR)
    order = ("preamble", "before", "after", "metadata")
    return ["\n\n".join(sections[name]) for name in order]


def split_example(source: Path) -> None:
    sys.stdout.write(json.dumps(split_sections(source)))


def _build_metadata(
    preamble: Path,
    metadata: Path,
    folder: Path,
) -> tuple[dict[str, Any], dict[str, Any]]:
    statements = ast.parse(metadata.read_text(encoding="utf-8").strip()).body
    match statements:
        case [ast.Assign(targets=[ast.Name(id="EXAMPLE")], value=value)]:
            example = ast.literal_eval(value)
        case _:
            raise ValueError(METADATA_ASSIGNMENT_ERROR)
    functions = runpy.run_path(str(preamble))
    table = (
        functions["value_table"](functions["load_data"]()) if "value_table" in functions else None
    )
    if table is not None:
        columns, rows = table["columns"], table["rows"]
        if (
            not isinstance(columns, list)
            or not columns
            or not all(isinstance(column, str) and column.strip() for column in columns)
        ):
            msg = "Value table needs a list of nonempty column headers"
            raise ValueError(msg)
        if (
            not isinstance(rows, list)
            or not rows
            or any(
                not isinstance(row, list)
                or len(row) != len(columns)
                or any(cell is not None and type(cell) not in (str, int, float) for cell in row)
                for row in rows
            )
        ):
            msg = "Value table needs rows with one text, numeric or null cell per column"
            raise ValueError(msg)
        if len(rows) > MAX_TABLE_ROWS:
            with (folder / "values.csv").open("w", encoding="utf-8", newline="") as file:
                writer = csv.writer(file)
                writer.writerow(columns)
                writer.writerows(rows)
            table = None
    return {"example": example, "table": table}, functions


def inspect_example(preamble: Path, metadata: Path, folder: Path) -> None:
    payload, _ = _build_metadata(preamble, metadata, folder)
    sys.stdout.write(json.dumps(payload, allow_nan=False))


def _make_adapter_payload(
    decode_bdata: Callable[[dict[str, Any]], dict[str, Any]],
    spec_raw: dict[str, Any],
    variant: str,
) -> str:
    spec = decode_bdata(spec_raw)
    if not spec.get("data"):
        msg = "Plotly figure must have at least one trace"
        raise ValueError(msg)
    return json.dumps({"figures": [{"name": variant, "library": "plotly", "spec": spec}]})


def adapter_payload(figure: Path, extractor: Path, variant: str) -> None:
    decode_bdata = runpy.run_path(str(extractor))["decode_bdata"]
    sys.stdout.write(
        _make_adapter_payload(decode_bdata, json.loads(figure.read_text(encoding="utf-8")), variant)
    )


def process_chart(
    decode_bdata: Callable[[dict[str, Any]], dict[str, Any]],
    chart_id: str,
    source: Path,
    work: Path,
    assets: Path,
    color: bool,
) -> dict[str, Any]:
    sections = split_sections(source)
    preamble = work / "preamble.py"
    metadata = work / "metadata.py"
    preamble.write_text(sections[0], encoding="utf-8")
    metadata.write_text(sections[3], encoding="utf-8")
    result, _ = _build_metadata(preamble, metadata, assets)

    for index, variant in enumerate(VARIANTS):
        file = work / f"{variant}.py"
        figure_path = work / f"{variant}.json"
        payload_path = work / f"{variant}.adapter.json"
        section = sections[index + 1]
        body = f"{sections[0].rstrip()}\n\n\n{section.strip()}\n"
        namespace: dict[str, Any] = {
            "__name__": f"_chart_{chart_id}_{variant}",
            "__file__": str(file),
        }
        exec(compile(body, str(file), "exec"), namespace)  # noqa: S102
        figure = namespace[f"make_{variant}"](namespace["load_data"]())
        is_html_table = hasattr(figure, "as_raw_html")
        render = "as_raw_html" if is_html_table else "to_json"
        file.write_text(
            f'{body}\n\nif __name__ == "__main__":\n'
            f"    print(make_{variant}(load_data()).{render}())\n",
            encoding="utf-8",
        )
        if is_html_table:
            html = figure.with_id(f"xpd-{chart_id}-{variant}").as_raw_html()
            raw_spec = {"html": html}
            figure_path.write_text(json.dumps(raw_spec) + "\n", encoding="utf-8")
            payload_path.write_text(
                json.dumps(
                    {"figures": [{"name": variant, "library": "great-tables", "spec": raw_spec}]}
                ),
                encoding="utf-8",
            )
            continue
        figure_json = figure.to_json()
        figure_path.write_text(figure_json + "\n", encoding="utf-8")
        raw_spec = json.loads(figure_json)
        payload_path.write_text(
            _make_adapter_payload(decode_bdata, raw_spec, variant), encoding="utf-8"
        )
        if color and variant == "before":
            for index, trace in enumerate(raw_spec["data"]):
                if trace.get("type") == "scatter" and index:
                    trace.setdefault("line", {})["dash"] = ("solid", "dash", "dot", "dashdot")[
                        index % 4
                    ]
            public_path = assets / "before.json"
            public_path.write_text(json.dumps(raw_spec), encoding="utf-8")
            (work / "public-before.adapter.json").write_text(
                _make_adapter_payload(decode_bdata, raw_spec, variant), encoding="utf-8"
            )
    return result


def chart_render_fingerprint(extractor: Path) -> bytes:
    libraries = {}
    for package in CHART_RENDER_LIBRARIES:
        try:
            libraries[package] = version(package)
        except PackageNotFoundError:
            libraries[package] = None
    return sha256(
        sha256(Path(__file__).read_bytes()).digest()
        + sha256(extractor.read_bytes()).digest()
        + json.dumps([sys.version, libraries]).encode()
    ).digest()


def chart_render_files(color: bool, work: Path, assets: Path) -> dict[str, Path]:
    files = {f"work/{name}": work / name for name in CHART_WORK_FILES}
    if color:
        files["work/public-before.adapter.json"] = work / "public-before.adapter.json"
        files["assets/before.json"] = assets / "before.json"
    return files


def restore_chart_render(
    cache_file: Path, files: dict[str, Path], csv_path: Path
) -> dict[str, Any] | None:
    try:
        with ZipFile(cache_file) as archive:
            result = json.loads(archive.read("result.json"))
            if not isinstance(result, dict) or set(result) != {"example", "table"}:
                return None
            outputs = {path: archive.read(name) for name, path in files.items()}
            if "assets/values.csv" in archive.namelist():
                outputs[csv_path] = archive.read("assets/values.csv")
    except (BadZipFile, KeyError, OSError, RuntimeError, ValueError, zlib.error):
        return None
    for path, content in outputs.items():
        path.write_bytes(content)
    return result


def save_chart_render(
    cache_file: Path, files: dict[str, Path], csv_path: Path, result: dict[str, Any]
) -> None:
    try:
        cache_file.parent.mkdir(parents=True, exist_ok=True)
        with TemporaryDirectory(dir=cache_file.parent) as folder:
            pending = Path(folder) / cache_file.name
            with ZipFile(pending, "w") as archive:
                archive.writestr("result.json", json.dumps(result, allow_nan=False))
                for name, path in files.items():
                    archive.write(path, name)
                if csv_path.exists():
                    archive.write(csv_path, "assets/values.csv")
            pending.replace(cache_file)
    except OSError:
        return


def run_worker(extractor: Path) -> None:
    fingerprint = chart_render_fingerprint(extractor)
    cache_root = Path(os.environ.get("XDG_CACHE_HOME") or Path.home() / ".cache")
    chart_cache = cache_root / "xpd" / "chart-gallery"
    decode_bdata = runpy.run_path(str(extractor))["decode_bdata"]
    for raw_line in sys.stdin:
        text = raw_line.strip()
        if not text:
            continue
        job = json.loads(text)
        try:
            chart_id = job["id"]
            source, work, assets = (Path(job[key]) for key in ("source", "work", "assets"))
            key = sha256(fingerprint + chart_id.encode() + b"\0" + source.read_bytes()).hexdigest()
            cache_file = chart_cache / key
            files = chart_render_files(job["color"], work, assets)
            csv_path = assets / "values.csv"
            result = restore_chart_render(cache_file, files, csv_path)
            cached = result is not None
            if result is None:
                result = process_chart(decode_bdata, chart_id, source, work, assets, job["color"])
                save_chart_render(cache_file, files, csv_path, result)
            response: dict[str, Any] = {"ok": True, "cached": cached, **result}
        except Exception as error:  # noqa: BLE001
            response = {"ok": False, "error": str(error)}
        sys.stdout.write(json.dumps(response, allow_nan=False) + "\n")
        sys.stdout.flush()


def main() -> None:
    mode, *args = sys.argv[1:]
    if mode == "catalog":
        catalog = {}
        for source in sorted(Path(args[0]).glob("*.py")):
            metadata = ast.parse(split_sections(source)[3]).body[0]
            example = ast.literal_eval(metadata.value)
            kind = example.get("kind")
            members = example.get("principles")
            if (
                not isinstance(members, dict)
                or not 1 <= len(members) <= 5
                or not isinstance(kind, str)
                or not kind.strip()
            ):
                msg = f"{source}: EXAMPLE needs kind and one to five principles"
                raise ValueError(msg)
            for node in ast.walk(metadata):
                if isinstance(node, ast.Dict):
                    keys = [ast.literal_eval(key) for key in node.keys]
                    if len(set(keys)) != len(keys):
                        repeated = [key for index, key in enumerate(keys) if key in keys[:index]]
                        msg = f"{source}: duplicate metadata keys {repeated}"
                        raise ValueError(msg)
            catalog[source.name] = list(members)
        sys.stdout.write(json.dumps(catalog))
    elif mode == "split":
        split_example(Path(args[0]))
    elif mode == "metadata":
        inspect_example(*map(Path, args))
    elif mode == "adapter":
        adapter_payload(Path(args[0]), Path(args[1]), args[2])
    elif mode == "worker":
        run_worker(Path(args[0]))
    elif mode == "bundle":
        from plotly.offline import get_plotlyjs, get_plotlyjs_version  # noqa: PLC0415

        version = get_plotlyjs_version()
        (Path(args[0]) / f"plotly-{version}.min.js").write_text(get_plotlyjs(), encoding="utf-8")
        sys.stdout.write(version)
    else:
        msg = f"Unknown Tufte example operation: {mode}"
        raise ValueError(msg)


if __name__ == "__main__":
    main()
