"""Run ManimGX scenes inside the managed runtime and emit structured artifacts."""

from __future__ import annotations

import dataclasses
import importlib.metadata
import importlib.util
import json
import os
import sys
import time
from collections import Counter
from fractions import Fraction
from pathlib import Path
from typing import TYPE_CHECKING

from manimgx import _engine

_engine.start_gpu()

from manimgx.animation import clock  # noqa: E402
from manimgx.cli.diagnostics import Names, names, written_frame  # noqa: E402
from manimgx.cli.export import moments  # noqa: E402
from manimgx.cli.scenes import (  # noqa: E402
    Format,
    Mistake,
    Source,
    fail,
    pick,
    report_error,
    take,
)
from manimgx.cli.storyboard import Sheets, Watch, line  # noqa: E402
from manimgx.config import Config, config  # noqa: E402
from manimgx.rendering.film import Cut, Play, X264Preset  # noqa: E402
from manimgx.scene import Scene  # noqa: E402
from PIL import Image  # noqa: E402

try:
    import resource
except ImportError:
    resource = None

if TYPE_CHECKING:
    from manimgx.animation.timeline import Animation
    from manimgx.cli.diagnostics import Layout
    from manimgx.rendering.film import Film

MIN_WORKER_ARGS = 2
MAX_PLAY_RECORDS = 256
PROFILES: dict[str, tuple[int, int, int, str, X264Preset, float]] = {
    "draft": (854, 480, 15, "mp4", "veryfast", 25.0),
    "preview": (1920, 1080, 60, "mp4", "fast", 23.0),
    "final": (3840, 2160, 60, "mp4", "medium", 18.0),
    "still": (1280, 720, 30, "png", "medium", 23.0),
}


class PlayRecorder:
    """Collect per-play timing and animation counts via ManimGX's PlayHook."""

    def __init__(self, watch: Watch | None) -> None:
        self.watch = watch
        self.animation_classes: Counter[str] = Counter()
        self.plays: list[dict[str, object]] = []
        self.plays_total = 0

    def __call__(
        self,
        made: Scene,
        play: Play,
        animations: tuple[Animation, ...],
    ) -> None:
        self.plays_total += 1
        anim_names = [type(anim).__name__ for anim in animations]
        self.animation_classes.update(anim_names)
        if len(self.plays) < MAX_PLAY_RECORDS:
            where = None
            if play.where is not None:
                where = f"{Path(play.where[0]).name}:{play.where[1]}"
            self.plays.append(
                {
                    "index": play.index,
                    "start_seconds": round(float(play.start), 3),
                    "end_seconds": round(float(play.end), 3),
                    "duration_seconds": round(float(play.end - play.start), 3),
                    "where": where,
                    "animations": anim_names,
                }
            )
        if self.watch is not None:
            self.watch(made, play, animations)


def capture_rusage() -> tuple[float, float] | None:
    if resource is None:
        return None
    usage = resource.getrusage(resource.RUSAGE_SELF)
    return usage.ru_utime, usage.ru_stime


def resource_usage(
    wall_start: float,
    cpu_start: tuple[float, float] | None,
) -> tuple[float, float, float, float]:
    wall = round(max(0.0, time.perf_counter() - wall_start), 3)
    if resource is None or cpu_start is None:
        return wall, 0.0, 0.0, 0.0
    ru_end = resource.getrusage(resource.RUSAGE_SELF)
    user_s = round(max(0.0, ru_end.ru_utime - cpu_start[0]), 3)
    sys_s = round(max(0.0, ru_end.ru_stime - cpu_start[1]), 3)
    rss_divisor = 1024.0 * 1024.0 if sys.platform == "darwin" else 1024.0
    peak_rss_mib = round(ru_end.ru_maxrss / rss_divisor, 1)
    return wall, user_s, sys_s, peak_rss_mib


def serialize_layout(layout: Layout) -> list[dict[str, object]]:
    items: list[dict[str, object]] = []
    for key, problem in layout.found.items():
        items.append(
            {
                "number": layout.numbers.get(key, 0),
                "kind": problem.kind,
                "note": problem.note,
                "subject": problem.subject.name,
                "text": problem.subject.text,
                "other": None if problem.other is None else problem.other.name,
                "detail": problem.detail,
                "times": [round(float(moment[0]), 3) for moment in problem.moments],
            }
        )
    return items


def build_telemetry(
    *,
    wall_start: float,
    cpu_start: tuple[float, float] | None,
    film: Film,
    recorder: PlayRecorder,
    watch: Watch | None,
) -> dict[str, object]:
    wall, user_s, sys_s, peak_rss_mib = resource_usage(wall_start, cpu_start)
    layout_problems = [] if watch is None else serialize_layout(watch.layout)
    layout_report = None if watch is None else watch.report(timeline=False, film=film)
    return {
        "engine": "manimgx",
        "manimgx_version": importlib.metadata.version("manimgx"),
        "render_wall_seconds": wall,
        "cpu_user_seconds": user_s,
        "cpu_sys_seconds": sys_s,
        "peak_rss_mib": peak_rss_mib,
        "frames_total": film.frame_count,
        "plays_total": recorder.plays_total,
        "three_d": False if watch is None else watch.three_d,
        "layout_samples_checked": 0 if watch is None else watch.checked,
        "layout_problem_count": 0 if watch is None else len(watch.layout.numbers),
        "layout_problems": layout_problems,
        "layout_report": layout_report,
        "animation_classes": dict(sorted(recorder.animation_classes.items())),
        "plays": recorder.plays,
    }


def load_scene_class(path: Path, scene_name: str) -> type[Scene]:
    defaults = Config()
    for field in dataclasses.fields(Config):
        setattr(config, field.name, getattr(defaults, field.name))
    if not path.is_file():
        msg = f"error: {path}: no such file"
        raise ValueError(msg)
    module_name = (
        f"_xpd_scene_{path.stem}"
        if path.stem in sys.stdlib_module_names or path.stem in sys.modules
        else path.stem
    )
    resolved = path.resolve()
    spec = importlib.util.spec_from_file_location(module_name, resolved)
    if spec is None or spec.loader is None:
        msg = f"error: {path}: not a Python file"
        raise ValueError(msg)
    spec.loader = Source(module_name, str(resolved))
    module = importlib.util.module_from_spec(spec)
    sys.modules[module_name] = module
    parent = str(resolved.parent)
    if parent not in sys.path:
        sys.path.append(parent)
    try:
        spec.loader.exec_module(module)
        return pick(path, module, scene_name)
    except Mistake as mistake:
        msg = f"error: {mistake}"
        raise ValueError(msg) from None
    except Exception as error:  # noqa: BLE001
        raise fail(report_error(error), 1) from None


def run_render(
    source_dir: Path,
    entry: str,
    scene_name: str,
    profile: str,
    out_dir: Path,
) -> dict[str, object]:
    width, height, fps, media_format, preset, crf = PROFILES[profile]
    kind = load_scene_class(source_dir / entry, scene_name)
    look = Format(width, height, fps)
    wall_start = time.perf_counter()
    cpu_start = capture_rusage()

    if media_format == "png":
        recorder = PlayRecorder(None)
        made, film = take(kind, look, video=None, plays=recorder)
        rgba = made.film.picture(made.camera, made.display_list())
        Image.frombuffer("RGBA", (width, height), rgba, "raw", "RGBA", 0, 1).convert("RGB").save(
            out_dir / "still.png"
        )
        return {
            "stats": {
                "width": width,
                "height": height,
                "fps": None,
                "duration_seconds": round(float(made.clock), 3),
            },
            "storyboards": [],
            "subtitles": False,
            "layout_problem_count": 0,
            "layout_report": None,
            "telemetry": build_telemetry(
                wall_start=wall_start,
                cpu_start=cpu_start,
                film=film,
                recorder=recorder,
                watch=None,
            ),
        }

    video_path = out_dir / "video.mp4"
    watch = Watch(Sheets(out_dir / "contact-sheet.png"))
    recorder = PlayRecorder(watch)
    try:
        made, film = take(
            kind,
            look,
            video=video_path,
            plays=recorder,
            preset=preset,
            crf=crf,
        )
        if not watch.storyboard.written and not watch.storyboard._tiles:  # noqa: SLF001
            watch.see(made, Fraction(max(film.frame_count - 1, 0)) / film.fps)
    finally:
        sheets = watch.storyboard.close()

    subtitles_text = film.subtitles()
    has_subtitles = bool(subtitles_text)
    if has_subtitles:
        (out_dir / "subtitles.srt").write_text(subtitles_text, encoding="utf-8")

    telemetry = build_telemetry(
        wall_start=wall_start,
        cpu_start=cpu_start,
        film=film,
        recorder=recorder,
        watch=watch,
    )
    return {
        "stats": {
            "width": width,
            "height": height,
            "fps": fps,
            "duration_seconds": round(float(made.clock), 3),
        },
        "storyboards": [sheet.name for sheet in sheets],
        "subtitles": has_subtitles,
        "layout_problem_count": len(watch.layout.numbers),
        "layout_report": telemetry["layout_report"],
        "telemetry": telemetry,
    }


def make_sampling_scene(
    kind: type[Scene],
    pending: list[tuple[int, Fraction]],
    fps: Fraction,
    watch: Watch,
    known_ref: list[Names | None],
) -> type[Scene]:
    class Sampling(Scene):
        def _emit(self, repeat: int = 1) -> None:
            while pending and pending[-1][0] < self.frame + repeat:
                when = Fraction(pending.pop()[0]) / fps
                watch.see(self, when, known=known_ref[0])
            super()._emit(repeat)

        def _pure_tweens(self, anim: Animation, alpha: list[float]) -> object:
            if pending and pending[-1][0] < self.frame + len(alpha):
                return None
            return super()._pure_tweens(anim, alpha)

    return type(kind.__name__, (kind, Sampling), {"__module__": kind.__module__})


def run_inspect(
    source_dir: Path,
    entry: str,
    scene_name: str,
    out_dir: Path,
    time_specs: list[str],
) -> dict[str, object]:
    kind = load_scene_class(source_dir / entry, scene_name)
    wanted = moments(time_specs)
    look = Format.own()
    fps = clock.rational(look.fps)
    pending = sorted(
        ((clock.frame_at(t, fps, after=True) - 1, t) for t in wanted if t is not None),
        reverse=True,
    )
    known_ref: list[Names | None] = [None]
    watch = Watch(Sheets(out_dir / "storyboard.png"))
    recorder = PlayRecorder(None)
    wall_start = time.perf_counter()
    cpu_start = capture_rusage()

    def ended(made: Scene, play: Play, animations: tuple[Animation, ...]) -> None:
        recorder(made, play, animations)
        if not made.three_d:
            known_ref[0] = names(made, written_frame())
        watch.lines.append(line(play, animations))
        if None not in wanted and not pending:
            raise Cut

    def default_hook(made: Scene, play: Play, animations: tuple[Animation, ...]) -> None:
        recorder(made, play, animations)
        watch(made, play, animations)

    observed = make_sampling_scene(kind, pending, fps, watch, known_ref) if pending else kind
    try:
        made, film = take(observed, look, plays=ended if wanted else default_hook)
        if pending:
            msg = (
                f"The scene ends at {float(made.clock):.2f} s; "
                f"there is no frame at {pending[-1][1]} s."
            )
            raise ValueError(msg)
        if None in wanted or (not wanted and not film.plays):
            watch.see(made, Fraction(max(film.frame_count - 1, 0)) / fps, known=known_ref[0])
    finally:
        sheets = watch.storyboard.close()

    telemetry = build_telemetry(
        wall_start=wall_start,
        cpu_start=cpu_start,
        film=film,
        recorder=recorder,
        watch=watch,
    )
    report_film = film if not wanted or None in wanted else None
    return {
        "scene": kind.__name__,
        "entry": entry,
        "duration_seconds": round(float(made.clock), 3),
        "width": look.width,
        "height": look.height,
        "fps": int(look.fps),
        "plays_total": len(film.plays),
        "three_d": watch.three_d,
        "samples_checked": watch.checked,
        "layout_problem_count": len(watch.layout.numbers),
        "layout_problems": telemetry["layout_problems"],
        "layout_report": watch.report(timeline=False, film=report_film),
        "timeline": list(watch.lines),
        "storyboards": [sheet.name for sheet in sheets],
        "telemetry": telemetry,
    }


def main() -> int:
    if len(sys.argv) < MIN_WORKER_ARGS:
        print("Expected worker command (render or inspect).", file=sys.stderr)
        return 2
    mode = sys.argv[1]
    if mode == "render":
        source_dir, entry, scene_name, profile, out_dir = (
            Path(sys.argv[2]),
            sys.argv[3],
            sys.argv[4],
            sys.argv[5],
            Path(sys.argv[6]),
        )
        sys.path.append(str(source_dir))
        os.chdir(source_dir)
        payload = run_render(source_dir, entry, scene_name, profile, out_dir)
    elif mode == "inspect":
        source_dir, entry, scene_name, out_dir = (
            Path(sys.argv[2]),
            sys.argv[3],
            sys.argv[4],
            Path(sys.argv[5]),
        )
        time_specs = sys.argv[6:]
        sys.path.append(str(source_dir))
        os.chdir(source_dir)
        payload = run_inspect(source_dir, entry, scene_name, out_dir, time_specs)
    else:
        print(f"Unknown animation worker mode: {mode}", file=sys.stderr)
        return 2

    (out_dir / "result.json").write_text(json.dumps(payload, indent=2) + "\n", encoding="utf-8")
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main())
    except SystemExit as exc:
        code = exc.code if isinstance(exc.code, int) else 1
        sys.exit(code)
    except (OSError, ValueError, RuntimeError) as error:
        print(error, file=sys.stderr)
        sys.exit(2)
