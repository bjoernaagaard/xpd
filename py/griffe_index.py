"""Write xpd entries from Griffe's static API model.

Griffe resolves the public names and reads the documentation. Each entry names the definitions
whose parameters it lists, by file and line, and xpd reads each parameter there as the source
writes it.
"""

import ast
import importlib.metadata
import json
import logging
import os
import re
import sys
from collections.abc import Iterator
from pathlib import Path
from typing import NotRequired, TypedDict

GRIFFE_VERSION = "2.4.1"


def require_griffe() -> None:
    try:
        installed = importlib.metadata.version("griffe")
    except importlib.metadata.PackageNotFoundError:
        installed = None
    if installed != GRIFFE_VERSION:
        source, package, version = sys.argv[1:4]
        sys.exit(
            f"Index building needs griffe=={GRIFFE_VERSION}. Run "
            f"uv run --with griffe=={GRIFFE_VERSION} cargo xtask index "
            f"{source} --package {package} --version {version}."
        )


if __name__ == "__main__":
    require_griffe()
import griffe  # noqa: E402

Unresolved = (griffe.AliasResolutionError, griffe.CyclicAliasError)


class Source(TypedDict):
    """A function that the source defines, where its definition starts.

    `receiver` says that Python binds the first parameter to the object or the class, so a
    call does not pass it.
    """

    name: str
    file: str
    line: int
    receiver: bool


class Parameter(TypedDict):
    """One part of a parameter list: a parameter, or the `*` before the keyword-only ones."""

    name: str | None
    written: str


class Built(TypedDict):
    """A function that Griffe builds, such as the `__init__` of a dataclass, with its parameters."""

    name: str
    parameters: list[Parameter]
    receiver: bool


Definition = Source | Built


class Member(TypedDict):
    name: str
    definitions: list[Definition]
    summary: str
    property: bool


class Entry(TypedDict):
    kind: str
    package: str
    name: str
    aliases: NotRequired[list[str]]
    defined_in: str
    callable: str
    definitions: list[Definition]
    summary: str
    keywords: list[str]
    members: list[Member]
    rules: list[str]


class NativeUfunc(TypedDict):
    target: str
    annotation: str
    inputs: list[str]
    summary: str


class Callables(griffe.Extension):
    """Keep the callables that Griffe's reading drops. Each case names one that is lost."""

    def __init__(self) -> None:
        self.source_files: dict[griffe.Function, str] = {}
        self.merged: set[griffe.Function] = set()
        self.functions: list[griffe.Function] = []
        self.assignments: list[griffe.Attribute] = []
        self.imports: dict[str, tuple[str, bool]] = {}
        self.imported: dict[str, griffe.Alias] = {}
        self.computed_exports: set[str] = set()
        self.stub_exports: set[str] = set()

    def definitions(self, obj: griffe.Object | griffe.Alias) -> list[Definition]:
        """The definitions whose parameters are the parameters of `obj`.

        A class takes the parameters of its constructor. A function that only stubs declare, as
        overloads, takes the parameters of every overload.
        """
        if obj.is_class:
            obj = constructor(obj)
            if obj is None:
                return []
        function = obj.final_target if obj.is_alias else obj
        overloads = function.overloads if function in self.merged else [function]
        return [self.definition(f) for f in overloads]

    def definition(self, function: griffe.Function) -> Definition:
        """Where xpd reads the parameters of `function`.

        A function of a class takes its object or its class first, unless it is a static method.
        `pandas.compat.set_function_name` is a function of a module with a parameter named `cls`,
        which a call passes.
        """
        receiver = function.parent.is_class and "staticmethod" not in function.labels
        file = self.source_files.get(function)
        if file is None:
            return Built(
                name=function.name, parameters=built_parameters(function), receiver=receiver
            )
        return Source(name=function.name, file=file, line=function.lineno, receiver=receiver)

    def on_alias_instance(self, *, alias: griffe.Alias, **_kwargs: object) -> None:
        """Griffe's dataclass reading raises on a class member imported from another library.

        `hamilton.plugins.polars_post_1_0_0_extensions.PolarsSpreadsheetWriter` imports a
        polars type in its class body.
        """
        parent = alias.parent
        if parent.is_class and alias.target_path.split(".")[0] != parent.package.name:
            parent.del_member(alias.name)
        elif parent.is_module and not alias.wildcard:
            self.imported[alias.path] = alias

    def on_module_members(self, *, mod: griffe.Module, **_kwargs: object) -> None:
        self.add_overloads(mod)
        stub = mod.filepath.suffix == ".pyi"
        for name, member in mod.members.items():
            if not member.is_alias:
                continue
            target = member.wildcard or member.target_path
            leaf = target.rpartition(".")[2] if member.wildcard else name
            bound = f"{target}.{leaf}" if member.wildcard else target
            if stub or f"{mod.path}.{leaf}" not in self.imports:
                self.imports[f"{mod.path}.{leaf}"] = (bound, bool(member.wildcard))

    def on_class_members(self, *, cls: griffe.Class, **_kwargs: object) -> None:
        self.add_overloads(cls)

    def add_overloads(self, obj: griffe.Module | griffe.Class) -> None:
        """`numpy.zeros` exists only as overloads in `_core/multiarray.pyi`."""
        if obj.filepath.suffix != ".pyi":
            return
        for name, overloads in obj.overloads.items():
            if name not in obj.members and overloads:
                first = overloads[0]
                merged = {}
                for overload in overloads:
                    merged.update({p.name: p for p in overload.parameters})
                function = griffe.Function(
                    name,
                    parameters=griffe.Parameters(*merged.values()),
                    returns=first.returns,
                    lineno=first.lineno,
                    endlineno=first.endlineno,
                    docstring=first.docstring,
                )
                function.overloads = overloads
                self.merged.add(function)
                obj.set_member(name, function)

    def on_attribute_instance(
        self, *, node: ast.AST, attr: griffe.Attribute, **_kwargs: object
    ) -> None:
        if not attr.parent.is_module:
            return
        if attr.name == "__all__":
            try:
                griffe.get__all__(node, attr.parent)
            except Exception:  # noqa: BLE001
                self.computed_exports.add(attr.parent.path)
            else:
                if attr.parent.filepath.suffix == ".pyi":
                    self.stub_exports.add(attr.parent.path)
        elif str(attr.annotation or "TypeAlias").endswith("TypeAlias") and isinstance(
            attr.value, (griffe.ExprName, griffe.ExprAttribute, griffe.ExprSubscript)
        ):
            self.assignments.append(attr)

    def on_function_instance(self, *, func: griffe.Function, **_kwargs: object) -> None:
        """Keep the import when a module also defines a stand-in that takes anything.

        `plotly.figure_factory.create_hexbin_map` is imported when pandas is installed, and
        is otherwise `def create_hexbin_map(*args, **kwargs)`, which raises.

        Record the file being read, because Griffe moves a function of a stub into the module
        that the stub describes.
        """
        self.source_files[func] = str(func.module.filepath)
        if not func.parent.is_module:
            return
        imported = self.imported.get(func.path)
        if imported is not None and [p.name for p in func.parameters] == ["args", "kwargs"]:
            func.parent.set_member(func.name, imported)
        elif func.parent.filepath.suffix == ".py":
            self.functions.append(func)

    def on_package(self, *, pkg: griffe.Module, **_kwargs: object) -> None:
        for function in self.functions:
            self.restore_function(pkg, function)
        for attribute in self.assignments:
            self.follow_assignment(pkg, attribute)

    @staticmethod
    def module(pkg: griffe.Module, path: str) -> griffe.Module | None:
        """The module at `path` after Griffe merged the stubs, without following an import."""
        module = pkg
        for part in path.split(".")[1:]:
            module = module.members.get(part)
            if module is None or module.is_alias or not module.is_module:
                return None
        return module

    def restore_function(self, pkg: griffe.Module, function: griffe.Function) -> None:
        """`numpy.polynomial.hermite.hermadd` is a function that its stub types as an attribute."""
        module = self.module(pkg, function.parent.path)
        current = module.members.get(function.name) if module else None
        if current is not None and not current.is_alias and current.is_attribute:
            module.set_member(function.name, function)

    def follow_assignment(self, pkg: griffe.Module, assigned: griffe.Attribute) -> None:
        """`numpy.concat` is `concat = numeric.concatenate` in `_core/__init__.py`.

        `pandas.io.pytables.Term` is `Term: TypeAlias = PyTablesExpr`.
        `hamilton.function_modifiers.configuration` is assigned over a submodule of that name.
        `numpy.int64` is `int64 = signedinteger[_64Bit]` in `__init__.pyi`.
        """
        module = self.module(pkg, assigned.parent.path)
        current = module.members.get(assigned.name) if module else None
        value = assigned.value
        if isinstance(value, griffe.ExprSubscript):
            value = value.left
        if not isinstance(value, (griffe.ExprName, griffe.ExprAttribute)):
            return
        target = value.canonical_path
        if current is None or current.is_alias or target.split(".")[0] != pkg.name:
            return
        if current.is_module:
            self.imports[current.path] = (target, False)
            return
        if not current.is_attribute or target == current.path:
            return
        alias = griffe.Alias(assigned.name, target, parent=module)
        try:
            is_callable = alias.final_target.is_class or alias.final_target.is_function
        except Unresolved:
            return
        if is_callable:
            module.set_member(assigned.name, alias)


class Loader(griffe.GriffeLoader):
    """Read an `__all__` that Griffe cannot evaluate as unknown. Griffe reads it as empty.

    `scipy.signal.butter` reaches `scipy.signal` through `from ._signal_api import *`, and
    `_signal_api` computes `__all__` from `dir()`. An empty `__all__` exports nothing.
    """

    def __init__(self, callables: Callables, **options: object) -> None:
        super().__init__(extensions=griffe.load_extensions(callables), **options)
        self.computed = callables.computed_exports
        self.stub_exports = callables.stub_exports

    def expand_exports(self, module: griffe.Module, seen: set | None = None) -> None:
        references = [e for e in module.exports or [] if isinstance(e, griffe.ExprName)]
        sources = {e.canonical_path.rsplit(".", 1)[0] for e in references}
        super().expand_exports(module, seen)
        if module.path not in self.stub_exports and (
            module.path in self.computed
            or sources & self.computed
            or any(e.name != "__all__" for e in references)
        ):
            self.computed.add(module.path)
            module.exports = None


def documentation(obj: griffe.Object | griffe.Alias) -> str:
    return obj.docstring.value.strip() if obj.docstring else ""


def constructor(obj: griffe.Class) -> griffe.Function | None:
    """The nearest `__init__` that is a function, or else the nearest `__new__`."""
    for name in ("__init__", "__new__"):
        for owned in (obj.members, obj.inherited_members):
            member = owned.get(name)
            if member is not None and member.is_function:
                return member
    return None


def summary(obj: griffe.Object | griffe.Alias) -> str:
    """The first paragraph, after the signature that compiled functions put before it.

    A class without documentation takes the summary of its constructor.
    """
    text = documentation(obj)
    if not text and obj.is_class and (init := constructor(obj)):
        text = documentation(init)
    paragraphs = [part for part in text.lstrip().split("\n\n") if part.strip() != "|"]
    if not paragraphs:
        return ""
    if len(paragraphs) > 1 and paragraphs[0].startswith(f"{obj.name}("):
        paragraphs = paragraphs[1:]
    lines = paragraphs[0].split("\n")
    if len(lines) > 1 and set(lines[1].strip()) == {"-"}:
        return ""
    return " ".join(paragraphs[0].split())


def built_parameters(function: griffe.Function) -> list[Parameter]:
    """The parameters of a function that no source defines, each as a `def` would write it."""
    result = []
    keyword_only = False
    for parameter in function.parameters:
        if parameter.kind is griffe.ParameterKind.keyword_only and not keyword_only:
            keyword_only = True
            result.append(Parameter(name=None, written="*"))
        written = parameter.name
        if parameter.annotation is not None:
            written += f": {parameter.annotation}"
        if parameter.default is not None:
            equals = " = " if parameter.annotation is not None else "="
            written += f"{equals}{parameter.default}"
        result.append(Parameter(name=parameter.name, written=written))
    return result


def members(obj: griffe.Class, callables: Callables) -> list[Member]:
    """The public methods and properties, with the inherited ones."""
    result = []
    for name, member in sorted(obj.all_members.items()):
        try:
            if name.startswith("_") or not member.is_public:
                continue
            if member.is_function:
                definitions = callables.definitions(member)
                function = Member(
                    name=name, definitions=definitions, summary=summary(member), property=False
                )
                result.append(function)
            elif member.is_attribute and member.has_labels("property"):
                result.append(
                    Member(name=name, definitions=[], summary=summary(member), property=True)
                )
        except Unresolved:
            continue
    return result


def package_of(module: griffe.Module) -> str:
    return module.path if module.is_init_module else module.path.rsplit(".", 1)[0]


def below(target: griffe.Object, module: griffe.Module) -> bool:
    """Whether `target` is defined in the package of `module` or below it."""
    return f"{package_of(target.module)}.".startswith(f"{package_of(module)}.")


def from_wildcard(member: griffe.Alias, target: griffe.Object) -> bool:
    """Whether the module that a wildcard import reads gives `member` to its importers.

    A readable `__all__` decides. Without one, the module gives what it defines and what it
    imports from its own package. `scipy.stats._discrete_distns` computes `__all__` and
    imports `interp1d` from `scipy.interpolate` for its own use, so `scipy.stats.interp1d`
    is not a name.
    """
    source = member.target
    module = source.parent
    if module.exports:
        return member.name in module.exports
    if not source.is_alias:
        return True
    if source.wildcard_imported:
        return from_wildcard(source, target)
    return below(target, module)


def is_public(member: griffe.Object | griffe.Alias, target: griffe.Object) -> bool:
    """Apply Griffe's rules, with four exceptions that named symbols prove.

    `pandas.tests.frame.test_api.TestDataFrameMisc` is in a test folder that the wheel ships,
    which Griffe treats as public. `sklearn.conftest.fetch_species_distributions` is in a
    pytest file that the wheel ships, which Griffe treats as public too.

    `pandas.tseries.holiday.USFederalHolidayCalendar` is defined in its module, has a public
    name and is in the pandas user guide, but `__all__` leaves it out, which Griffe treats
    as private. A module's own class or function with a public name is public.

    `pandas.api.types.is_numeric_dtype` comes from a wildcard import and is not in `__all__`,
    which Griffe treats as private. Griffe names this convention public wildcard imports.
    """
    if target.is_module:
        return member.name not in {"tests", "conftest"} and (
            member.is_exported or not member.is_alias
        )
    if not member.is_alias:
        return True
    if member.wildcard_imported:
        return member.is_exported or from_wildcard(member, target)
    return member.is_public


def is_reexport(
    module: griffe.Module, member: griffe.Object | griffe.Alias, target: griffe.Object
) -> bool:
    """Whether an import that Griffe treats as private gives the target a public name.

    The module must have no `__all__` that Griffe can read, and the target must be defined in
    the module's package or below it. `scipy.io.loadmat` is such an import, and
    `pymoo.vendor.vendor_scipy.LocalSearch` is an import from another package.
    """
    return member.is_alias and not module.exports and below(target, module)


def shadowing(
    imports: dict[str, tuple[str, bool]], package: griffe.Module, path: str, target: griffe.Module
) -> griffe.Object:
    """The class or function that a statement binds over a submodule of the same name.

    `scipy.optimize.least_squares` is a function, imported over the submodule that defines
    it. Griffe keeps the submodule. `numpy.memmap` is the same, and its stub names the class.
    """
    seen = set()
    keys = [path, target.path]
    while keys:
        key = keys.pop(0)
        if key in seen or key not in imports:
            continue
        seen.add(key)
        bound, wildcard = imports[key]
        try:
            imported = package.get_member(bound.split(".", 1)[1])
            imported = imported.final_target if imported.is_alias else imported
        except (KeyError, IndexError, *Unresolved):
            continue
        if imported.is_module:
            keys += [bound, imported.path]
        elif (imported.is_class or imported.is_function) and (
            not wildcard or not imported.parent.exports or imported.name in imported.parent.exports
        ):
            return imported
    return target


def public_paths(
    module: griffe.Module,
    path: str,
    imports: dict[str, tuple[str, bool]],
    ancestors: frozenset[str],
) -> Iterator[tuple[str, griffe.Object]]:
    package = module.package
    for name, member in sorted(module.members.items()):
        try:
            if name.startswith("_"):
                continue
            target = member.final_target if member.is_alias else member
            if target.is_module:
                target = shadowing(imports, package, f"{module.path}.{name}", target)
            if not is_public(member, target) and (
                target.is_module or not is_reexport(module, member, target)
            ):
                continue
            if target.path in ancestors or target.path.split(".")[0] != package.name:
                continue
            if target.is_module:
                yield from public_paths(
                    target, f"{path}.{name}", imports, ancestors | {target.path}
                )
            elif target.is_class or target.is_function or target.is_attribute:
                yield f"{path}.{name}", target
        except Unresolved:
            continue


def path_rank(path: str) -> tuple[int, int, str]:
    return (path.count("."), len(path), path)


PUBLIC_CALLABLE_PATHS = {
    "category_encoders": {"category_encoders.GLMMEncoder": "glmm.GLMMEncoder"},
    "optuna_integration": {
        "optuna_integration.lightgbm.train": "lightgbm._lightgbm_tuner._train.train",
    },
    "sklearn": {
        "sklearn.feature_extraction.image.grid_to_graph": "feature_extraction.image.grid_to_graph",
        "sklearn.feature_extraction.image.img_to_graph": "feature_extraction.image.img_to_graph",
        "sklearn.impute.IterativeImputer": "impute._iterative.IterativeImputer",
        "sklearn.model_selection.LeaveOneOut": "model_selection._split.LeaveOneOut",
        "sklearn.model_selection.check_cv": "model_selection._split.check_cv",
        "sklearn.model_selection.cross_val_predict": (
            "model_selection._validation.cross_val_predict"
        ),
        "sklearn.preprocessing.LabelEncoder": "preprocessing._label.LabelEncoder",
        "sklearn.preprocessing.label_binarize": "preprocessing._label.label_binarize",
    },
    "sklego": {
        "sklego.meta._decay_utils.exponential_decay": "meta._decay_utils.exponential_decay",
        "sklego.meta._decay_utils.linear_decay": "meta._decay_utils.linear_decay",
        "sklego.meta._decay_utils.sigmoid_decay": "meta._decay_utils.sigmoid_decay",
        "sklego.meta._decay_utils.stepwise_decay": "meta._decay_utils.stepwise_decay",
        "sklego.meta._shrinkage_utils.ShrinkageMixin": "meta._shrinkage_utils.ShrinkageMixin",
        "sklego.meta._shrinkage_utils.constant_shrinkage": (
            "meta._shrinkage_utils.constant_shrinkage"
        ),
        "sklego.meta._shrinkage_utils.equal_shrinkage": "meta._shrinkage_utils.equal_shrinkage",
        "sklego.meta._shrinkage_utils.min_n_obs_shrinkage": (
            "meta._shrinkage_utils.min_n_obs_shrinkage"
        ),
        "sklego.meta._shrinkage_utils.relative_shrinkage": (
            "meta._shrinkage_utils.relative_shrinkage"
        ),
    },
    "skrub": {
        "skrub.DataOp.skb.make_grid_search": (
            "_data_ops._skrub_namespace.SkrubNamespace.make_grid_search"
        ),
        "skrub.DataOp.skb.make_randomized_search": (
            "_data_ops._skrub_namespace.SkrubNamespace.make_randomized_search"
        ),
    },
    "tslearn": {
        "tslearn.metrics.soft_dtw_normalized": "metrics._soft_dtw.soft_dtw_normalized",
    },
}


DISCOVERY_SUMMARIES = {
    "scipy.stats.zmap": "Standardize holdout using mean and variance of reference sample.",
    "sklearn.model_selection.TimeSeriesSplit": (
        "Time Series cross-validator. Provides train/test indices to split time-ordered data."
    ),
    "statsmodels.api.tsa.lagmat": "Build a lag matrix for time series regressors.",
    "statsmodels.api.MICEData": "Impute missing values in a dataset with chained equations.",
    "feature_engine.selection.MRMR": (
        "Select minimally redundant relevant features using minimum redundancy "
        "and maximum relevance."
    ),
}


STUB_UFUNC = re.compile(r"_UFunc_Nin(\d+)_Nout(\d+)\b")
GENERIC_UFUNC = frozenset({"ufunc", "np.ufunc", "numpy.ufunc"})


def stub_ufunc_arity(target: griffe.Object) -> tuple[int | None, int | None] | None:
    """Read `(inputs, outputs)` from a stub annotation such as `_UFunc_Nin1_Nout1[...]`.

    NumPy's stubs state both counts. A plain `np.ufunc` annotation, as in SciPy's
    `special/_ufuncs.pyi`, states neither, so both are `None`. Other attributes are not ufuncs.
    """
    if not isinstance(target, griffe.Attribute):
        return None
    annotation = str(target.annotation)
    if match := STUB_UFUNC.match(annotation):
        return int(match[1]), int(match[2])
    return (None, None) if annotation in GENERIC_UFUNC else None


def ufunc_definition(
    name: str, arity: tuple[int | None, int | None], reviewed: NativeUfunc | None
) -> Built:
    """Record the NumPy ufunc call contract: positional inputs, `out`, and the ufunc keywords.

    Input names follow NumPy's docs (`x` for one input, `x1`, `x2` for more). A reviewed entry
    in `indexes/coverage/native-callables.json` names them instead. An annotation without counts
    takes any number of positional inputs.
    """
    inputs, outputs = arity
    if reviewed is not None:
        positional = [Parameter(name=arg, written=arg) for arg in reviewed["inputs"]]
    elif inputs is None:
        positional = [Parameter(name="args", written="*args")]
    elif inputs == 1:
        positional = [Parameter(name="x", written="x")]
    else:
        positional = [Parameter(name=f"x{i}", written=f"x{i}") for i in range(1, inputs + 1)]
    out = "out=None" if outputs in (None, 1) else f"out=({', '.join(['None'] * outputs)})"
    parameters = [
        *positional,
        *([Parameter(name=None, written="/")] if inputs is not None or reviewed else []),
        Parameter(name="out", written=out),
        *([Parameter(name=None, written="*")] if inputs is not None or reviewed else []),
        Parameter(name="where", written="where=True"),
        Parameter(name="casting", written="casting='same_kind'"),
        Parameter(name="order", written="order='K'"),
        Parameter(name="dtype", written="dtype=None"),
        Parameter(name="subok", written="subok=True"),
        Parameter(name="signature", written="signature=None"),
    ]
    return Built(name=name, parameters=parameters, receiver=False)


def matches_native_ufunc(target: griffe.Attribute, ufunc: NativeUfunc | None) -> bool:
    return (
        ufunc is not None
        and target.path == ufunc["target"]
        and str(target.annotation) == ufunc["annotation"]
    )


def symbol_entry(
    package: str,
    path: str,
    target: griffe.Object,
    callables: Callables,
    reviewed: NativeUfunc | None,
) -> Entry:
    """Describe one public callable: a ufunc from its stub arity, or a class or function."""
    arity = stub_ufunc_arity(target)
    if not matches_native_ufunc(target, reviewed):
        reviewed = None
    return Entry(
        kind="symbol",
        package=package,
        name=path,
        defined_in=target.module.path,
        callable="ufunc" if arity else ("class" if target.is_class else "function"),
        definitions=(
            [ufunc_definition(target.name, arity, reviewed)]
            if arity
            else callables.definitions(target)
        ),
        summary=(
            reviewed["summary"]
            if reviewed
            else DISCOVERY_SUMMARIES.get(path) or ("" if arity else summary(target))
        ),
        keywords=(
            [] if arity else [" ".join(documentation(target).split("\nExamples\n", 1)[0].split())]
        ),
        members=members(target, callables) if target.is_class else [],
        rules=[],
    )


def entries(
    module: griffe.Module, callables: Callables, native_ufuncs: dict[str, NativeUfunc]
) -> list[Entry]:
    """Name each callable once, with overrides for documented public paths discovery misses."""
    names: dict[tuple[str, str], tuple[str, griffe.Object]] = {}
    aliases: dict[str, str] = {}
    package = module.name
    for path, target in public_paths(module, package, callables.imports, frozenset({module.path})):
        if target.is_attribute and stub_ufunc_arity(target) is None:
            continue
        key = (target.path, path.rsplit(".", 1)[1])
        best = names.get(key)
        if best is None or path_rank(path) < path_rank(best[0]):
            names[key] = (path, target)
    for path, source in PUBLIC_CALLABLE_PATHS.get(package, {}).items():
        try:
            target = module.get_member(source)
        except (KeyError, *Unresolved):
            continue
        key = (target.path, path.rsplit(".", 1)[1])
        if (previous := names.get(key)) and previous[0] != path:
            aliases[path] = previous[0]
        names[key] = (path, target)
    found = []
    for path, target in sorted(names.values(), key=lambda item: item[0]):
        entry = symbol_entry(package, path, target, callables, native_ufuncs.get(path))
        lookup_paths = {aliases[path]} if path in aliases else set()
        defined_path = target.path
        if (
            defined_path != path
            and defined_path.rsplit(".", 1)[-1] == path.rsplit(".", 1)[-1]
            and all(not part.startswith("_") for part in defined_path.split("."))
        ):
            lookup_paths.add(defined_path)
        if lookup_paths:
            entry["aliases"] = sorted(lookup_paths)
        found.append(entry)
    return found


def looping_link(root: Path) -> Path | None:
    """Find a directory link that would make Griffe visit the same folders again.

    Griffe 2.4.1 walks the tree with `followlinks=True`. A link loops when it resolves to a
    folder that is the same as, or above, a folder the walk passed through to reach it. Every
    other link is followed once, as Griffe follows it.
    """
    passed = {root: frozenset({root.resolve()})}
    for folder, names, _files in os.walk(root, followlinks=True):
        chain = passed[Path(folder)]
        for name in names:
            child = Path(folder) / name
            real = child.resolve()
            if child.is_symlink() and any(seen.is_relative_to(real) for seen in chain):
                return child
            passed[child] = chain | {real}
    return None


def main() -> None:
    source, package, version, native_inventory = sys.argv[1:]
    logging.getLogger("griffe").setLevel(logging.ERROR)
    root = Path(source).resolve()
    if (root / package).is_dir():
        root /= package
    elif (root / "src" / package).is_dir():
        root /= f"src/{package}"
    if link := looping_link(root):
        sys.exit(
            f"Index building does not follow the directory link {link}, "
            "because it leads back to a folder above it."
        )
    callables = Callables()
    loader = Loader(callables, search_paths=[root.parent], allow_inspection=False)
    module = loader.load(root)
    loader.resolve_aliases(external=False)
    native = json.loads(native_inventory).get(package, {})
    json.dump(
        {
            "package": package,
            "version": version,
            "entries": entries(
                module, callables, native["symbols"] if native.get("version") == version else {}
            ),
        },
        sys.stdout,
    )


if __name__ == "__main__":
    main()
