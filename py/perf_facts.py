"""Measure each zero-argument callable returned by a performance adapter."""

from __future__ import annotations

import cProfile
import importlib.util
import inspect
import json
import os
import pstats
import statistics
import sys
import time
import tracemalloc
from contextlib import redirect_stdout, suppress
from pathlib import Path
from typing import TYPE_CHECKING

if TYPE_CHECKING:
    from collections.abc import Callable


def percentile(sorted_samples: list[float], fraction: float) -> float:
    if not sorted_samples:
        return 0.0
    index = min(len(sorted_samples) - 1, max(0, int((len(sorted_samples) - 1) * fraction + 0.9999)))
    return sorted_samples[index]


TIMING_RUNS = 5


def time_callable(fn: Callable[[], object]) -> dict[str, object]:
    fn()
    elapsed: list[float] = []
    for _ in range(TIMING_RUNS):
        started = time.perf_counter()
        fn()
        elapsed.append((time.perf_counter() - started) * 1000.0)
    ordered = sorted(elapsed)
    return {
        "median_ms": statistics.median(ordered),
        "p95_ms": percentile(ordered, 0.95),
        "min_ms": ordered[0],
        "max_ms": ordered[-1],
        "runs": TIMING_RUNS,
        "samples_ms": elapsed,
    }


def loaded_source(fn: Callable[[], object], project: Path) -> str | None:
    try:
        raw = inspect.getsourcefile(fn)
    except TypeError:
        raw = None
    if raw is None:
        mod_name = getattr(fn, "__module__", None)
        mod = sys.modules.get(mod_name) if isinstance(mod_name, str) else None
        raw = getattr(mod, "__file__", None)
    if not isinstance(raw, str) or not raw:
        return None
    resolved = Path(raw).resolve()
    if resolved.is_relative_to(project):
        return str(resolved.relative_to(project))
    return str(resolved)


def read_environment() -> dict[str, object]:
    env: dict[str, object] = {"cpu_count": os.cpu_count() or 1}
    cpu_max = Path("/sys/fs/cgroup/cpu.max")
    if cpu_max.is_file():
        parts = cpu_max.read_text(encoding="utf-8").strip().split()
        quota_fields = 2
        if len(parts) == quota_fields and parts[0] != "max":
            with suppress(ValueError):
                quota = int(parts[0])
                period = int(parts[1])
                if period > 0:
                    env["cgroup_cpu_quota_cores"] = round(quota / period, 3)
    mem_max = Path("/sys/fs/cgroup/memory.max")
    if mem_max.is_file():
        raw = mem_max.read_text(encoding="utf-8").strip()
        if raw != "max":
            with suppress(ValueError):
                env["cgroup_memory_max_bytes"] = int(raw)
    return env


def measure_workload(
    name: str,
    workload: Callable[[], object],
    *,
    target_ms: float | None = None,
    comparators: dict[str, Callable[[], object]] | None = None,
) -> dict[str, object]:
    project = Path.cwd().resolve()
    timing = time_callable(workload)
    median_ms = float(timing["median_ms"])

    profiler = cProfile.Profile(time.process_time)
    profiler.runcall(workload)
    stats = pstats.Stats(profiler)
    functions = []
    for (source_file, line, function), (_, calls, own, cumulative, _) in sorted(
        stats.stats.items(), key=lambda item: (-item[1][2], item[0])
    ):
        file = source_file
        if not file.startswith(("<", "~")):
            resolved = Path(file).resolve()
            file = str(resolved.relative_to(project)) if resolved.is_relative_to(project) else file
        functions.append(
            {
                "file": file,
                "line": line,
                "name": function,
                "cpu_ms": own * 1000,
                "cumulative_cpu_ms": cumulative * 1000,
                "cpu_share": own / stats.total_tt if stats.total_tt else 0.0,
                "calls": calls,
            }
        )

    peak = 0
    for _ in range(5):
        tracemalloc.start()
        try:
            workload()
            peak = max(peak, tracemalloc.get_traced_memory()[1])
        finally:
            tracemalloc.stop()

    comparator_rows = []
    for comp_name, comp_fn in (comparators or {}).items():
        comp_timing = time_callable(comp_fn)
        comp_median = float(comp_timing["median_ms"])
        comparator_rows.append(
            {
                "name": comp_name,
                "median_ms": comp_median,
                "p95_ms": comp_timing["p95_ms"],
                "loaded_from": loaded_source(comp_fn, project),
                "ratio_vs_candidate": (comp_median / median_ms) if median_ms > 0 else None,
            }
        )

    entry: dict[str, object] = {
        "name": name,
        "median_ms": median_ms,
        "p95_ms": timing["p95_ms"],
        "min_ms": timing["min_ms"],
        "max_ms": timing["max_ms"],
        "runs": timing["runs"],
        "peak_bytes": peak,
        "loaded_from": loaded_source(workload, project),
        "functions": functions,
    }
    if target_ms is not None:
        entry["target_ms"] = float(target_ms)
        entry["meets_target"] = median_ms <= float(target_ms)
    if comparator_rows:
        entry["comparators"] = comparator_rows
    return entry


def main(path: Path) -> None:
    sys.path[:0] = [str(path.parent), str(Path.cwd())]
    spec = importlib.util.spec_from_file_location("xpd_perf_adapter", path)
    if spec is None or spec.loader is None:
        msg = f"Cannot load performance adapter {path}"
        raise ValueError(msg)
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    with redirect_stdout(sys.stderr):
        spec.loader.exec_module(module)
        namespace = vars(module)
        targets_fn = namespace.get("targets")
        targets = targets_fn() if callable(targets_fn) else {}
        comparators_fn = namespace.get("comparators")
        all_comparators = comparators_fn() if callable(comparators_fn) else {}
        workloads = [
            measure_workload(
                name,
                workload,
                target_ms=targets.get(name),
                comparators=all_comparators.get(name),
            )
            for name, workload in module.workloads().items()
        ]
    print(
        json.dumps(
            {"workloads": workloads, "environment": read_environment()},
            allow_nan=False,
        )
    )


if __name__ == "__main__":
    try:
        main(Path(sys.argv[1]))
    except Exception as error:  # noqa: BLE001
        print(json.dumps({"error": f"{type(error).__name__}: {error}"}))
        sys.exit(2)
