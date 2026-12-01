"""Run a pinned ManimGX worker in a managed venv and publish verified artifacts."""

from __future__ import annotations

import argparse
import contextlib
import hashlib
import io
import json
import os
import re
import shutil
import signal
import stat
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from typing import Any, NamedTuple, TypedDict
from uuid import uuid4
from zipfile import ZIP_DEFLATED, BadZipFile, ZipFile, ZipInfo

try:
    import fcntl
except ImportError:
    fcntl = None

VERSION = "0.1.1"
PACKAGE = f"manimgx=={VERSION}"
PYTHON_VERSION = "3.14"
STATE = ".xpd-animate"
CACHE_SCHEMA = "6"
INPUT_LIMIT = 32 * 1024 * 1024
INLINE_LIMIT = 1024 * 1024
VIDEO_LIMIT = 64 * 1024 * 1024
PNG_LIMIT = 8 * 1024 * 1024
RESULT_LIMIT = 2 * 1024 * 1024
LOG_LIMIT = 128 * 1024
MAX_FILES = 128
WORKER_TIMEOUT = 300
JOB_ID = re.compile(r"[0-9a-f]{32}")
SNAPSHOT_ID = re.compile(r"[a-f0-9]{64}")
PROFILES = ("draft", "preview", "final", "still")


class AnimationError(Exception):
    """An actionable failure from the animation workflow."""


class MediaStats(TypedDict):
    width: int
    height: int
    fps: int | None
    duration_seconds: float | None


class RenderReport(MediaStats):
    id: str
    scene: str
    entry: str
    files: list[str]
    profile: str
    renderer: str
    video: str | None
    still: str | None
    contact_sheet: str | None
    storyboards: list[str]
    subtitles: str | None
    source: str
    source_dir: str
    manifest: str
    log: str
    elapsed_seconds: float
    cached: bool
    fingerprint: str
    artifact_hashes: dict[str, str]
    layout_problem_count: int
    layout_report: str | None
    telemetry: dict[str, Any] | None


class InspectReport(TypedDict):
    id: str
    scene: str
    entry: str
    files: list[str]
    renderer: str
    width: int
    height: int
    fps: int
    duration_seconds: float
    plays_total: int
    three_d: bool
    samples_checked: int
    layout_problem_count: int
    layout_problems: list[dict[str, Any]]
    layout_report: str
    timeline: list[str]
    contact_sheet: str | None
    storyboards: list[str]
    source: str
    source_dir: str
    manifest: str
    log: str
    elapsed_seconds: float
    artifact_hashes: dict[str, str]
    telemetry: dict[str, Any] | None


class Scene(NamedTuple):
    entry: Path
    name: str
    files: dict[Path, bytes]

    def fingerprint(self, profile: str) -> str:
        digest = hashlib.sha256()
        for metadata in (
            CACHE_SCHEMA,
            PACKAGE,
            Path(sys.argv[1]).read_text(encoding="utf-8"),
            profile,
            self.entry.as_posix(),
            self.name,
        ):
            digest.update(metadata.encode() + b"\0")
        for path, contents in sorted(self.files.items()):
            digest.update(path.as_posix().encode() + b"\0" + hashlib.sha256(contents).digest())
        return digest.hexdigest()


class Render(NamedTuple):
    scene: Scene
    profile: str
    job_id: str
    fingerprint: str
    started: float

    @property
    def path(self) -> Path:
        return Path(STATE) / "jobs" / self.job_id

    def elapsed(self) -> float:
        return round(time.monotonic() - self.started, 3)


def runtime_dir() -> Path:
    xdg = os.environ.get("XDG_DATA_HOME")
    base = Path(xdg) if xdg and Path(xdg).is_absolute() else Path.home() / ".local" / "share"
    return base / "xpd" / "animate" / f"venv-manimgx-{VERSION}"


def runtime_python() -> Path:
    folder = runtime_dir()
    if os.name == "nt":
        return folder / "Scripts" / "python.exe"
    return folder / "bin" / "python"


def positive_path(value: str) -> Path:
    path = Path(value)
    if path.is_absolute() or ".." in path.parts or not path.parts or "\\" in value or "\0" in value:
        msg = f"Use a project-relative file path without '..': {value!r}"
        raise AnimationError(msg)
    return path


def read_regular(path: Path, limit: int) -> bytes:
    flags = (
        os.O_RDONLY
        | getattr(os, "O_NOFOLLOW", 0)
        | getattr(os, "O_NONBLOCK", 0)
        | getattr(os, "O_BINARY", 0)
    )
    with os.fdopen(os.open(path, flags), "rb") as stream:
        metadata = os.fstat(stream.fileno())
        if not stat.S_ISREG(metadata.st_mode) or metadata.st_size > limit:
            msg = f"Expected a regular file no larger than {limit} bytes: {path.name}"
            raise AnimationError(msg)
        data = stream.read(limit + 1)
    if len(data) > limit:
        msg = f"File grew beyond {limit} bytes: {path.name}"
        raise AnimationError(msg)
    return data


def saved_files(root: Path, job_id: str) -> dict[Path, bytes]:
    folder = root / STATE / "jobs" / job_id
    if not JOB_ID.fullmatch(job_id) or folder.resolve() != folder:
        msg = "Pass the ID of a saved render from this project."
        raise AnimationError(msg)
    archive = read_regular(folder / "source.zip", INPUT_LIMIT + 2 * INLINE_LIMIT)
    with ZipFile(io.BytesIO(archive)) as bundle:
        return archive_files(bundle)


def archive_files(bundle: ZipFile) -> dict[Path, bytes]:
    files: dict[Path, bytes] = {}
    remaining = INPUT_LIMIT
    entries = bundle.infolist()
    if len(entries) > MAX_FILES:
        msg = f"A saved render can include at most {MAX_FILES} files."
        raise AnimationError(msg)
    for item in entries:
        path = positive_path(item.filename)
        if item.is_dir() or path in files or item.file_size > remaining:
            msg = f"Invalid or oversized file in saved source: {item.filename}"
            raise AnimationError(msg)
        with bundle.open(item) as content:
            data = content.read(remaining + 1)
        remaining -= len(data)
        if remaining < 0:
            msg = "Saved source exceeds the total scene input limit."
            raise AnimationError(msg)
        files[path] = data
    return files


def inline_files(root: Path) -> tuple[Path, dict[Path, bytes]]:
    raw = sys.stdin.buffer.read(INLINE_LIMIT + 1)
    if len(raw) > INLINE_LIMIT:
        msg = "Inline source bundle exceeds 1 MiB. Put large files in the project and use --asset."
        raise AnimationError(msg)
    bundle = json.loads(raw)
    if not isinstance(bundle, dict):
        msg = "Expected a JSON object with entry and files."
        raise AnimationError(msg)
    entry = bundle.get("entry")
    files = bundle.get("files")
    from_job = bundle.get("from_job")
    if not isinstance(entry, str) or not isinstance(files, dict):
        msg = "Expected a string entry and a files object with text contents."
        raise AnimationError(msg)
    staged: dict[Path, bytes] = {}
    for path, content in files.items():
        if isinstance(content, str):
            staged[positive_path(path)] = content.encode()
    scene_path = positive_path(entry)
    if len(staged) != len(files):
        msg = "Every inline path must be unique and contain text."
        raise AnimationError(msg)
    if isinstance(from_job, str):
        staged = saved_files(root, from_job) | staged
    if scene_path not in staged or sum(map(len, staged.values())) > INPUT_LIMIT:
        msg = "Include the scene entry and keep total source and assets under 32 MiB."
        raise AnimationError(msg)
    return scene_path, staged


def load_scene(root: Path, args: argparse.Namespace) -> Scene:
    assets = [positive_path(value) for value in args.asset]
    if args.file == "-":
        entry, files = inline_files(root)
    else:
        entry, files = positive_path(args.file), {}
        assets = [entry, *assets]
    if entry.suffix != ".py" or not args.scene.isidentifier():
        msg = "Pass a .py scene file and the Python class name of the scene."
        raise AnimationError(msg)
    if len(files) + len(assets) > MAX_FILES:
        msg = f"A scene can include at most {MAX_FILES} source and asset files."
        raise AnimationError(msg)
    remaining = INPUT_LIMIT - sum(map(len, files.values()))
    for path in assets:
        if path in files:
            msg = f"The source or asset was supplied twice: {path}"
            raise AnimationError(msg)
        target = (root / path).resolve(strict=True)
        if not target.is_relative_to(root):
            msg = f"Asset resolves outside the project: {path}"
            raise AnimationError(msg)
        data = read_regular(target, remaining)
        files[path] = data
        remaining -= len(data)
    return Scene(entry, args.scene, files)


def state_folder(parent: Path, name: str) -> Path:
    folder = parent / name
    folder.mkdir(exist_ok=True)
    if folder.is_symlink() or not folder.is_dir():
        msg = f"Expected an ordinary xpd animation directory: {folder}"
        raise AnimationError(msg)
    return folder


def snapshot(scene: Scene) -> str:
    state = state_folder(Path.cwd(), STATE)
    snapshots = state_folder(state, "snapshots")
    with tempfile.NamedTemporaryFile(dir=snapshots) as pending:
        with ZipFile(pending, "w") as bundle:
            bundle.comment = json.dumps([scene.entry.as_posix(), scene.name]).encode()
            for path, data in sorted(scene.files.items()):
                bundle.writestr(ZipInfo(path.as_posix()), data)
        pending.seek(0)
        digest = hashlib.sha256(pending.read()).hexdigest()
        with contextlib.suppress(FileExistsError):
            os.link(pending.name, snapshots / digest)
    return digest


def frozen_scene(state: Path, digest: str) -> Scene:
    if not SNAPSHOT_ID.fullmatch(digest):
        msg = "Invalid animation snapshot ID."
        raise AnimationError(msg)
    archive = read_regular(
        state_folder(state, "snapshots") / digest, INPUT_LIMIT + 2 * INLINE_LIMIT
    )
    if hashlib.sha256(archive).hexdigest() != digest:
        msg = "The saved animation snapshot has changed."
        raise AnimationError(msg)
    with ZipFile(io.BytesIO(archive)) as bundle:
        entry, name = json.loads(bundle.comment)
        return Scene(positive_path(entry), name, archive_files(bundle))


def installed_manimgx_version(python: Path) -> str | None:
    if not python.is_file():
        return None
    try:
        result = subprocess.run(  # noqa: S603
            [
                str(python),
                "-I",
                "-c",
                "import importlib.metadata; print(importlib.metadata.version('manimgx'))",
            ],
            stdin=subprocess.DEVNULL,
            capture_output=True,
            text=True,
            timeout=15,
            check=False,
        )
    except (OSError, subprocess.TimeoutExpired):
        return None
    if result.returncode != 0:
        return None
    return result.stdout.strip()


def doctor() -> dict[str, str | bool | None]:
    python = runtime_python()
    installed = installed_manimgx_version(python)
    reason: str | None = None
    if installed is None:
        if shutil.which("uv") is None:
            reason = (
                f"Install uv and run xpd animate setup once to install pinned ManimGX {VERSION}."
            )
        else:
            reason = f"Run xpd animate setup once to install pinned ManimGX {VERSION}."
    elif installed != VERSION:
        reason = (
            f"Found ManimGX {installed} instead of {VERSION}. "
            "Run xpd animate setup to repair the pinned runtime."
        )
    return {
        "ready": reason is None,
        "version": VERSION,
        "runtime": str(python),
        "reason": reason,
    }


def setup() -> None:
    uv = shutil.which("uv")
    if uv is None:
        msg = "Install uv to set up the pinned ManimGX runtime: https://docs.astral.sh/uv/"
        raise AnimationError(msg)
    venv = runtime_dir()
    venv.parent.mkdir(parents=True, exist_ok=True)
    subprocess.run(  # noqa: S603
        [uv, "venv", "--allow-existing", "--python", PYTHON_VERSION, str(venv)],
        stdin=subprocess.DEVNULL,
        timeout=300,
        check=True,
    )
    python = runtime_python()
    subprocess.run(  # noqa: S603
        [uv, "pip", "install", "--python", str(python), PACKAGE],
        stdin=subprocess.DEVNULL,
        timeout=600,
        check=True,
    )
    subprocess.run(  # noqa: S603
        [str(python), "-I", "-m", "manimgx", "--version"],
        stdin=subprocess.DEVNULL,
        timeout=30,
        check=True,
    )


def stage_source(scene: Scene, folder: Path) -> None:
    folder.mkdir()
    for name, data in sorted(scene.files.items()):
        path = folder / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)


def run_worker(args: list[str], log: Path) -> None:
    python = runtime_python()
    command = [str(python), "-I", sys.argv[1], *args]
    try:
        completed = subprocess.run(  # noqa: S603
            command,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            timeout=WORKER_TIMEOUT,
            check=False,
        )
    except subprocess.TimeoutExpired as error:
        tail = (error.stderr or b"")[-LOG_LIMIT:]
        log.write_bytes(tail)
        msg = f"ManimGX timed out after {WORKER_TIMEOUT} seconds."
        raise AnimationError(msg) from error

    combined = (completed.stdout + completed.stderr)[-LOG_LIMIT:]
    log.write_bytes(combined)
    if completed.returncode != 0:
        lines = [line.strip() for line in combined.decode(errors="replace").splitlines()]
        excerpt = "\n".join(line[:300] for line in lines[-10:] if line)[-1300:]
        msg = f"ManimGX failed.\n{excerpt}"
        raise AnimationError(msg)


def cached_report(jobs: Path, lookup: Path, fingerprint: str) -> RenderReport | None:
    try:
        job_id = read_regular(lookup, 32).decode()
    except (OSError, ValueError):
        return None
    return verified_report(jobs, job_id, fingerprint)


def verified_report(jobs: Path, job_id: str, fingerprint: str) -> RenderReport | None:
    try:
        folder = jobs / job_id
        if not JOB_ID.fullmatch(job_id) or folder.is_symlink():
            return None
        report = json.loads(read_regular(folder / "manifest.json", 512 * 1024))
        hashes = report["artifact_hashes"]
        required = (
            {"still.png", "source.zip"}
            if report["profile"] == "still"
            else {"video.mp4", "contact-sheet.png", "source.zip"}
        )
        if (
            report["fingerprint"] != fingerprint
            or report["id"] != job_id
            or not required.issubset(hashes.keys())
        ):
            return None
        for filename, digest in hashes.items():
            data = read_regular(folder / positive_path(filename), VIDEO_LIMIT)
            if hashlib.sha256(data).hexdigest() != digest:
                return None
    except (OSError, AnimationError, KeyError, TypeError, ValueError):
        return None
    else:
        return report


def write_source_bundle(scene: Scene, pending: Path) -> bytes:
    stage_source(scene, pending / "source")
    source_zip = pending / "source.zip"
    with ZipFile(source_zip, "w", compression=ZIP_DEFLATED) as bundle:
        for path, data in sorted(scene.files.items()):
            bundle.writestr(path.as_posix(), data)
    return source_zip.read_bytes()


def run_scene_render(
    task: Path,
    scene: Scene,
    profile: str,
    log: Path,
) -> tuple[dict[str, Any], dict[str, bytes]]:
    source = task / "source"
    stage_source(scene, source)
    out = task / "output"
    out.mkdir()
    run_worker(["render", str(source), scene.entry.as_posix(), scene.name, profile, str(out)], log)
    result = json.loads(read_regular(out / "result.json", RESULT_LIMIT))
    artifacts: dict[str, bytes] = {}
    if profile == "still":
        artifacts["still.png"] = read_regular(out / "still.png", PNG_LIMIT)
    else:
        artifacts["video.mp4"] = read_regular(out / "video.mp4", VIDEO_LIMIT)
        storyboards = result.get("storyboards", [])
        if not storyboards:
            msg = f"ManimGX did not produce a storyboard for {scene.name}."
            raise AnimationError(msg)
        for sheet_name in storyboards:
            safe = positive_path(sheet_name)
            artifacts[safe.name] = read_regular(out / safe.name, PNG_LIMIT)
        if result.get("subtitles"):
            artifacts["subtitles.srt"] = read_regular(out / "subtitles.srt", RESULT_LIMIT)
    return result, artifacts


def publish_render(
    pending: Path,
    plan: Render,
    result: dict[str, Any],
    artifacts: dict[str, bytes],
) -> RenderReport:
    base = plan.path
    scene = plan.scene
    for filename, data in artifacts.items():
        (pending / filename).write_bytes(data)
    zip_bytes = write_source_bundle(scene, pending)
    hashes = {name: hashlib.sha256(data).hexdigest() for name, data in artifacts.items()}
    hashes["source.zip"] = hashlib.sha256(zip_bytes).hexdigest()
    storyboards = [str(base / name) for name in result.get("storyboards", [])]
    stats: MediaStats = result["stats"]
    report: RenderReport = {
        "id": plan.job_id,
        "scene": scene.name,
        "entry": scene.entry.as_posix(),
        "files": sorted(path.as_posix() for path in scene.files),
        "profile": plan.profile,
        "renderer": f"ManimGX {VERSION} (wgpu)",
        **stats,
        "video": str(base / "video.mp4") if "video.mp4" in artifacts else None,
        "still": str(base / "still.png") if "still.png" in artifacts else None,
        "contact_sheet": str(base / "contact-sheet.png")
        if "contact-sheet.png" in artifacts
        else None,
        "storyboards": storyboards,
        "subtitles": str(base / "subtitles.srt") if "subtitles.srt" in artifacts else None,
        "source": str(base / "source.zip"),
        "source_dir": str(base / "source"),
        "manifest": str(base / "manifest.json"),
        "log": str(base / "render.log"),
        "elapsed_seconds": plan.elapsed(),
        "cached": False,
        "fingerprint": plan.fingerprint,
        "artifact_hashes": hashes,
        "layout_problem_count": int(result.get("layout_problem_count", 0)),
        "layout_report": result.get("layout_report"),
        "telemetry": result.get("telemetry"),
    }
    (pending / "manifest.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    return report


def render_scene(plan: Render, *, use_cache: bool, staging: Path | None = None) -> RenderReport:
    root = Path.cwd()
    scene = plan.scene
    fingerprint = plan.fingerprint
    state = root / STATE
    jobs = state / "jobs"
    cache = state / "cache"
    if (
        use_cache
        and not any(path.is_symlink() for path in (state, jobs, cache))
        and (report := cached_report(jobs, cache / fingerprint, fingerprint))
    ):
        return {**report, "cached": True, "elapsed_seconds": plan.elapsed()}

    status = doctor()
    if isinstance(status["reason"], str):
        raise AnimationError(status["reason"])
    state = state_folder(root, STATE)
    jobs = state_folder(state, "jobs")
    lookup = state_folder(state, "cache") / fingerprint
    final = root / plan.path
    with (
        tempfile.TemporaryDirectory(prefix="xpd-manimgx-", dir=staging) as scratch,
        tempfile.TemporaryDirectory(prefix=".pending-", dir=staging or jobs) as pending_name,
    ):
        pending = Path(pending_name)
        log = pending / "render.log"
        try:
            result, artifacts = run_scene_render(Path(scratch), scene, plan.profile, log)
            report = publish_render(pending, plan, result, artifacts)
        except (OSError, AnimationError, subprocess.SubprocessError) as error:
            if log.exists():
                if staging is not None:
                    failure_log = state_folder(state, "logs") / f"{plan.job_id}.log"
                    log.replace(failure_log)
                else:
                    pending.rename(final)
                    failure_log = final / log.name
                msg = f"{error}\nRender log: {failure_log.relative_to(root)}"
                raise AnimationError(msg) from error
            raise
        pending.rename(final)
    if use_cache:
        index_update = lookup.with_name(plan.job_id)
        index_update.write_text(plan.job_id, encoding="ascii")
        index_update.replace(lookup)
    return report


def inspect_scene(scene: Scene, time_specs: list[str], started: float) -> InspectReport:
    status = doctor()
    if isinstance(status["reason"], str):
        raise AnimationError(status["reason"])
    root = Path.cwd()
    state = state_folder(root, STATE)
    jobs = state_folder(state, "jobs")
    job_id = uuid4().hex
    base = Path(STATE) / "jobs" / job_id
    final = root / base
    with (
        tempfile.TemporaryDirectory(prefix="xpd-manimgx-inspect-") as scratch_name,
        tempfile.TemporaryDirectory(prefix=".pending-", dir=jobs) as pending_name,
    ):
        scratch = Path(scratch_name)
        pending = Path(pending_name)
        log = pending / "render.log"
        source = scratch / "source"
        stage_source(scene, source)
        out = scratch / "output"
        out.mkdir()
        try:
            run_worker(
                ["inspect", str(source), scene.entry.as_posix(), scene.name, str(out), *time_specs],
                log,
            )
            result = json.loads(read_regular(out / "result.json", RESULT_LIMIT))
            artifacts: dict[str, bytes] = {}
            published_sheets: list[str] = []
            for idx, sheet_name in enumerate(result.get("storyboards", [])):
                safe = positive_path(sheet_name)
                dest_name = "contact-sheet.png" if idx == 0 else f"contact-sheet-{idx + 1}.png"
                artifacts[dest_name] = read_regular(out / safe.name, PNG_LIMIT)
                published_sheets.append(str(base / dest_name))
            for filename, data in artifacts.items():
                (pending / filename).write_bytes(data)
            zip_bytes = write_source_bundle(scene, pending)
            hashes = {name: hashlib.sha256(data).hexdigest() for name, data in artifacts.items()}
            hashes["source.zip"] = hashlib.sha256(zip_bytes).hexdigest()
            report: InspectReport = {
                "id": job_id,
                "scene": result["scene"],
                "entry": scene.entry.as_posix(),
                "files": sorted(path.as_posix() for path in scene.files),
                "renderer": f"ManimGX {VERSION} (wgpu)",
                "width": int(result["width"]),
                "height": int(result["height"]),
                "fps": int(result["fps"]),
                "duration_seconds": float(result["duration_seconds"]),
                "plays_total": int(result["plays_total"]),
                "three_d": bool(result["three_d"]),
                "samples_checked": int(result["samples_checked"]),
                "layout_problem_count": int(result["layout_problem_count"]),
                "layout_problems": list(result.get("layout_problems", [])),
                "layout_report": str(result.get("layout_report", "")),
                "timeline": list(result.get("timeline", [])),
                "contact_sheet": published_sheets[0] if published_sheets else None,
                "storyboards": published_sheets,
                "source": str(base / "source.zip"),
                "source_dir": str(base / "source"),
                "manifest": str(base / "manifest.json"),
                "log": str(base / "render.log"),
                "elapsed_seconds": round(time.monotonic() - started, 3),
                "artifact_hashes": hashes,
                "telemetry": result.get("telemetry"),
            }
            (pending / "manifest.json").write_text(
                json.dumps(report, indent=2) + "\n", encoding="utf-8"
            )
        except (OSError, AnimationError, subprocess.SubprocessError) as error:
            if log.exists():
                pending.rename(final)
                failure_log = final / log.name
                msg = f"{error}\nRender log: {failure_log.relative_to(root)}"
                raise AnimationError(msg) from error
            raise
        pending.rename(final)
    return report


def render_snapshot(digest: str, job_id: str, profile: str) -> RenderReport:
    if not JOB_ID.fullmatch(job_id):
        msg = "Invalid workflow render job ID."
        raise AnimationError(msg)
    state = state_folder(Path.cwd(), STATE)
    scene = frozen_scene(state, digest)
    plan = Render(scene, profile, job_id, scene.fingerprint(profile), time.monotonic())
    locks = state_folder(state, "locks")
    flags = os.O_CREAT | os.O_RDWR | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_NONBLOCK", 0)
    with os.fdopen(os.open(locks / job_id, flags, 0o600), "r+b") as lock:
        if fcntl is not None:
            fcntl.flock(lock, fcntl.LOCK_EX)
        staging = state_folder(state, "staging") / job_id
        if staging.exists():
            shutil.rmtree(staging)
        jobs = state_folder(state, "jobs")
        if os.path.lexists(jobs / job_id):
            if report := verified_report(jobs, job_id, plan.fingerprint):
                return report
            msg = f"Published workflow render failed verification: {job_id}"
            raise AnimationError(msg)
        staging.mkdir(mode=0o700)
        try:
            return render_scene(plan, use_cache=False, staging=staging)
        finally:
            shutil.rmtree(staging)


def cancelled(_signal: int, _frame: object) -> None:
    raise KeyboardInterrupt


def render_command(args: argparse.Namespace) -> None:
    started = time.monotonic()
    scene = load_scene(Path.cwd(), args)
    plan = Render(scene, args.profile, uuid4().hex, scene.fingerprint(args.profile), started)
    report = render_scene(plan, use_cache=not args.no_cache)
    if args.json:
        print(json.dumps(report))
    else:
        print(report["video"] or report["still"])
        if report["contact_sheet"]:
            print(f"Storyboard: {report['contact_sheet']}")
        if report["layout_report"]:
            print(report["layout_report"])
        print(f"Editable scene: {report['source_dir']}/{report['entry']}")
        print(f"Render settings: {report['manifest']}")


def inspect_command(args: argparse.Namespace) -> int:
    started = time.monotonic()
    scene = load_scene(Path.cwd(), args)
    report = inspect_scene(scene, args.time, started)
    if args.json:
        print(json.dumps(report))
    else:
        print(
            f"{report['entry']}: {report['scene']}, {report['duration_seconds']:.2f} s, "
            f"{report['plays_total']} plays"
        )
        if report["storyboards"]:
            print(f"Storyboard: {', '.join(report['storyboards'])}")
        for row in report["timeline"]:
            print(row)
        if report["layout_report"]:
            print(report["layout_report"])
    return 1 if report["layout_problem_count"] > 0 else 0


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(prog="xpd animate")
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("setup")
    commands.add_parser("doctor").add_argument("--json", action="store_true")
    render_args = commands.add_parser("render")
    render_args.add_argument("--profile", choices=PROFILES, required=True)
    render_args.add_argument("--json", action="store_true")
    render_args.add_argument("--no-cache", action="store_true")
    inspect_args = commands.add_parser("inspect")
    inspect_args.add_argument("--time", action="append", default=[])
    inspect_args.add_argument("--json", action="store_true")
    snapshot_args = commands.add_parser("snapshot")
    for source_args in (render_args, inspect_args, snapshot_args):
        source_args.add_argument("--asset", action="append", default=[])
        source_args.add_argument("file")
        source_args.add_argument("scene")
    frozen = commands.add_parser("render-snapshot")
    frozen.add_argument("snapshot")
    frozen.add_argument("job_id")
    frozen.add_argument("profile", choices=("preview", "final"))
    return parser.parse_args(sys.argv[2:])


def dispatch(args: argparse.Namespace) -> int:
    match args.command:
        case "setup":
            setup()
        case "doctor":
            status = doctor()
            if args.json:
                print(json.dumps(status))
            else:
                print(status["reason"] or f"Ready: ManimGX {VERSION} ({status['runtime']})")
        case "inspect":
            return inspect_command(args)
        case "snapshot":
            scene = load_scene(Path.cwd(), args)
            print(json.dumps({"snapshot": snapshot(scene)}))
        case "render-snapshot":
            report = render_snapshot(args.snapshot, args.job_id, args.profile)
            print(json.dumps(report))
        case "render":
            render_command(args)
    return 0


def main() -> int:
    args = parse_args()
    signal.signal(signal.SIGTERM, cancelled)
    try:
        return dispatch(args)
    except (AnimationError, BadZipFile, OSError, ValueError, subprocess.SubprocessError) as error:
        if getattr(args, "json", False):
            print(json.dumps({"error": str(error)}))
        else:
            print(f"xpd animate: {error}", file=sys.stderr)
        return 2
    except KeyboardInterrupt:
        return 130


if __name__ == "__main__":
    sys.exit(main())
