"""Compare pinned and current upstream wheel source without importing upstream code."""

import argparse
import ast
import hashlib
import io
import importlib.util
import json
import os
import re
import sys
import urllib.request
import zipfile
from collections import defaultdict
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path, PurePosixPath

PREPROCESSING_MODULE = re.compile(
    r"^(preprocess.*|imput.*|encod.*|scal(?:e|er|ing).*|discret.*|"
    r"feature_(?:engineering|extraction|selection)|(?:pre_|column_)?select(?:ion|ors)|"
    r"target_transforms?|lag_transforms?)$"
)


def read_url(url):
    with urllib.request.urlopen(url, timeout=45) as response:
        return response.read()


def wheel_source(url, digest):
    data = read_url(url)
    if hashlib.sha256(data).hexdigest() != digest:
        raise ValueError("upstream wheel SHA-256 mismatch")
    return zipfile.ZipFile(io.BytesIO(data))


def latest_wheel(distribution, pinned_url):
    release = json.loads(read_url(f"https://pypi.org/pypi/{distribution}/json"))
    wheels = [
        file
        for file in release["urls"]
        if file["packagetype"] == "bdist_wheel" and not file["yanked"]
    ]
    if not wheels:
        raise ValueError("latest release has no non-yanked wheel")
    pinned_platform = pinned_url.rsplit("-", 1)[-1]

    def priority(file):
        name = file["filename"]
        return (
            not name.endswith(f"-{pinned_platform}"),
            not name.endswith("-none-any.whl"),
            "manylinux" not in name,
            "x86_64" not in name,
            file["size"],
            name,
        )

    return release["info"]["version"], min(wheels, key=priority)


def declaration_digest(node):
    return hashlib.sha256(ast.dump(node).encode()).hexdigest()


def module_exports(tree, module, initializer):
    declared = None
    bindings = {}
    classes = {}
    imports = {}
    parent = module if initializer else module.rpartition(".")[0]
    for node in tree.body:
        if isinstance(node, (ast.FunctionDef, ast.AsyncFunctionDef, ast.ClassDef)):
            bindings[node.name] = declaration_digest(node)
            if isinstance(node, ast.ClassDef):
                classes[f"{module}.{node.name}"] = {
                    member.name: declaration_digest(member)
                    for member in node.body
                    if isinstance(member, (ast.FunctionDef, ast.AsyncFunctionDef))
                    and not member.name.startswith("_")
                }
        elif isinstance(node, ast.ImportFrom):
            origin = importlib.util.resolve_name("." * node.level + (node.module or ""), parent)
            for alias in node.names:
                name = alias.asname or alias.name
                target = f"{origin}.{alias.name}"
                imports[f"{module}.{name}"] = target
                if initializer or alias.asname == alias.name:
                    bindings[name] = target
        elif isinstance(node, ast.Assign) and any(
            isinstance(target, ast.Name) and target.id == "__all__" for target in node.targets
        ):
            try:
                names = ast.literal_eval(node.value)
            except (ValueError, SyntaxError):
                continue
            if isinstance(names, (list, tuple)) and all(isinstance(name, str) for name in names):
                declared = names
    names = declared if declared is not None else bindings.keys()
    exports = {
        f"{module}.{name}": bindings.get(name, imports.get(f"{module}.{name}"))
        for name in names
        if declared is not None or not name.startswith("_")
    }
    return exports, classes, imports


def declared_methods(owner, classes, imports):
    seen = set()
    current = owner
    while current in imports and current not in classes and current not in seen:
        seen.add(current)
        current = imports[current]
    return classes.get(current, {})


def wheel_exports(wheel, package, reviewed):
    modules = {symbol.rpartition(".")[0] for symbol in reviewed}
    owners = {name for name, row in reviewed.items() if row["callable"] == "class"}
    owners.update(
        name.rpartition(".")[0]
        for name, row in reviewed.items()
        if row["callable"] in {"method", "property"}
    )
    public = {}
    classes = {}
    imports = {}
    for member in wheel.namelist():
        relative = PurePosixPath(member)
        if (
            not relative.parts
            or relative.parts[0] != package
            or relative.suffix not in {".py", ".pyi"}
            or any(part in {"tests", "conftest.py"} for part in relative.parts)
        ):
            continue
        parts = relative.with_suffix("").parts
        initializer = parts[-1] == "__init__"
        if initializer:
            parts = parts[:-1]
        module = ".".join(parts)
        named = module in modules or any(PREPROCESSING_MODULE.fullmatch(part) for part in parts)
        private = any(part.startswith("_") for part in parts)
        try:
            tree = ast.parse(wheel.read(member), filename=member)
        except SyntaxError as error:
            raise ValueError(f"cannot parse wheel source {member}: {error}") from error
        exports, local_classes, local_imports = module_exports(tree, module, initializer)
        classes.update(local_classes)
        imports.update(local_imports)
        if not private or named:
            for path, origin in exports.items():
                if named or path in reviewed or origin is not None:
                    public[path] = (origin, named or path in reviewed)

    for owner, (_, tracked) in tuple(public.items()):
        public.update(
            (f"{owner}.{name}", (digest, owner in owners or tracked))
            for name, digest in declared_methods(owner, classes, imports).items()
        )
    return public


def compare_exports(before, after):
    removed = set(before) - set(after)
    added = set(after) - set(before)
    messages = []
    additions_by_name = defaultdict(set)
    for new in added:
        additions_by_name[new.rpartition(".")[2]].add(new)
    for old in sorted(removed):
        origin, tracked = before[old]
        if not tracked:
            continue
        matches = additions_by_name[old.rpartition(".")[2]]
        identical = {new for new in matches if origin is not None and origin == after[new][0]}
        choices = identical or matches
        if len(choices) == 1:
            new = next(iter(choices))
            certain = origin is not None and origin == after[new][0]
            description = "moved" if certain else "possible move"
            messages.append(f"{description} {old} -> {new}")
            added.remove(new)
            matches.remove(new)
        else:
            messages.append(f"removed {old}")
    messages.extend(f"added {new}" for new in sorted(added) if after[new][1])
    return messages


def report_library(item):
    package, library = item
    try:
        pinned = library["version"]
        latest, release = latest_wheel(library["distribution"], library["wheel"])
        if pinned == latest:
            return package, f"{pinned} is current", [], False
        reviewed = library.get("symbols", {})
        with (
            wheel_source(library["wheel"], library["wheel_sha256"]) as before,
            wheel_source(release["url"], release["digests"]["sha256"]) as after,
        ):
            changes = compare_exports(
                wheel_exports(before, package, reviewed), wheel_exports(after, package, reviewed)
            )
        return package, f"{pinned} -> {latest}", changes, False
    except (OSError, ValueError, zipfile.BadZipFile) as error:
        return package, f"unavailable: {error}", [], True


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--inventory", type=Path, default=Path("indexes/coverage/preprocessing.json")
    )
    parser.add_argument("--package", action="append", help="Report only this import name")
    args = parser.parse_args()
    inventory = json.loads(args.inventory.read_text())
    packages = args.package or sorted(inventory)
    if unknown := set(packages) - set(inventory):
        parser.error(f"unknown package: {', '.join(sorted(unknown))}")
    lines = ["## Upstream preprocessing source changes", ""]
    lines.append(
        "Changes are wheel-source candidates for review. The report reads explicit class members and infers moves from bindings."
    )
    with ThreadPoolExecutor(max_workers=6) as pool:
        results = list(pool.map(report_library, ((name, inventory[name]) for name in packages)))
    for name, versions, changes, failed in results:
        status = "source comparison failed" if failed else f"{len(changes)} candidates"
        lines.extend([f"- **{name}** {versions} · {status}", *[f"  - {line}" for line in changes]])
    report = "\n".join(lines) + "\n"
    print(report, end="")
    if summary := os.environ.get("GITHUB_STEP_SUMMARY"):
        with Path(summary).open("a") as target:
            target.write(report)
    return any(failed for _, _, _, failed in results)


if __name__ == "__main__":
    sys.exit(main())
