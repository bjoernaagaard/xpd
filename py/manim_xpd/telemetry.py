"""Lightweight render telemetry hooks and CLI wrapper for Manim 0.22+."""

from __future__ import annotations

import json
import resource
import sys
import threading
import time
from collections import Counter, defaultdict
from pathlib import Path
from typing import TYPE_CHECKING, TypedDict

import manim
from manim import config
from manim.__main__ import main as manim_cli
from manim.plugins.plugins_flags import get_plugins
from manim.renderer.cairo_renderer import CairoRenderer
from manim.renderer.opengl_renderer import OpenGLRenderer
from manim.scene.scene import Scene
from manim.scene.scene_file_writer import SceneFileWriter
from manim.scene.video_segment_encoder import VideoSegmentEncoder

if TYPE_CHECKING:
    from collections.abc import Sequence

__all__ = [
    "PLUGIN_VERSION",
    "PlayRecord",
    "TelemetryCollector",
    "TelemetryReport",
    "attach_telemetry",
    "main",
]

PLUGIN_VERSION = "0.1.0"
MAX_PLAY_RECORDS = 256
MIN_WRAPPER_ARGS = 4


class PlayRecord(TypedDict):
    index: int
    wall_seconds: float
    scene_duration_seconds: float
    cached: bool
    animations: list[str]


class EncoderThreadStats(TypedDict):
    write_frame_seconds: float
    finish_seconds: float
    frames: int
    segments: int


class TelemetryReport(TypedDict):
    plugin: str
    plugin_version: str
    manim_version: str
    renderer: str
    plugins_loaded: list[str]
    render_wall_seconds: float
    cpu_user_seconds: float
    cpu_sys_seconds: float
    peak_rss_mib: float
    frames_rendered: int
    frames_enqueued: int
    plays_total: int
    plays_cached: int
    plays_rendered: int
    cache_hit_rate: float
    stages_seconds: dict[str, float]
    encoder_threads: EncoderThreadStats
    animation_classes: dict[str, int]
    plays: list[PlayRecord]


class TelemetryCollector:
    """Collect per-play timings, stage durations, cache hits, and RSS from Manim."""

    def __init__(self) -> None:
        self._stages: defaultdict[str, float] = defaultdict(float)
        self._animation_classes: Counter[str] = Counter()
        self._plays: list[PlayRecord] = []
        self._frames_rendered = 0
        self._frames_enqueued = 0
        self._plays_total = 0
        self._plays_cached = 0
        self._last_cache_hit = False
        self._encoder_lock = threading.Lock()
        self._encoder_write_s = 0.0
        self._encoder_finish_s = 0.0
        self._encoder_frames = 0
        self._encoder_segments = 0
        self._wall_start = 0.0
        self._ru_start: resource.struct_rusage | None = None
        self._attached = False
        self._originals: list[tuple[type[object], str, object]] = []

    def attach(self) -> None:
        if self._attached:
            return
        self._attached = True
        self._wall_start = time.perf_counter()
        self._ru_start = resource.getrusage(resource.RUSAGE_SELF)
        self._patch_renderer(CairoRenderer)
        self._patch_renderer(OpenGLRenderer)
        self._patch_scene_and_encoder()

    def detach(self) -> None:
        if not self._attached:
            return
        for owner, attr, original in reversed(self._originals):
            setattr(owner, attr, original)
        self._originals.clear()
        self._attached = False

    def _replace(self, owner: type[object], attr: str, replacement: object) -> None:
        self._originals.append((owner, attr, getattr(owner, attr)))
        setattr(owner, attr, replacement)

    def _patch_renderer(self, renderer_cls: type[CairoRenderer | OpenGLRenderer]) -> None:
        collector = self
        orig_play = renderer_cls.play
        orig_update_frame = renderer_cls.update_frame
        orig_get_frame = renderer_cls.get_frame
        orig_save_static = renderer_cls.save_static_frame_data
        orig_scene_finished = renderer_cls.scene_finished
        orig_add_frame = getattr(renderer_cls, "add_frame", None)

        def wrapped_play(
            renderer_self: CairoRenderer | OpenGLRenderer,
            scene: Scene,
            *args: object,
            **kwargs: object,
        ) -> object:
            collector._last_cache_hit = False
            started = time.perf_counter()
            result = orig_play(renderer_self, scene, *args, **kwargs)
            elapsed = time.perf_counter() - started
            collector._stages["play_total"] += elapsed
            collector._plays_total += 1
            cached = collector._last_cache_hit
            if cached:
                collector._plays_cached += 1
            anim_names = [type(anim).__name__ for anim in (scene.animations or [])]
            collector._animation_classes.update(anim_names)
            if len(collector._plays) < MAX_PLAY_RECORDS:
                collector._plays.append(
                    {
                        "index": renderer_self.num_plays - 1,
                        "wall_seconds": round(elapsed, 4),
                        "scene_duration_seconds": round(float(scene.duration), 3),
                        "cached": cached,
                        "animations": anim_names,
                    }
                )
            return result

        def wrapped_update_frame(
            renderer_self: CairoRenderer | OpenGLRenderer,
            scene: Scene,
            *args: object,
            **kwargs: object,
        ) -> object:
            started = time.perf_counter()
            result = orig_update_frame(renderer_self, scene, *args, **kwargs)
            collector._stages["renderer_update_frame"] += time.perf_counter() - started
            collector._frames_rendered += 1
            return result

        def wrapped_get_frame(renderer_self: CairoRenderer | OpenGLRenderer) -> object:
            started = time.perf_counter()
            result = orig_get_frame(renderer_self)
            collector._stages["get_frame"] += time.perf_counter() - started
            return result

        def wrapped_save_static(
            renderer_self: CairoRenderer | OpenGLRenderer,
            scene: Scene,
            static_mobjects: object,
        ) -> object:
            started = time.perf_counter()
            result = orig_save_static(renderer_self, scene, static_mobjects)
            collector._stages["save_static_frame"] += time.perf_counter() - started
            return result

        def wrapped_scene_finished(
            renderer_self: CairoRenderer | OpenGLRenderer,
            scene: Scene,
        ) -> object:
            started = time.perf_counter()
            result = orig_scene_finished(renderer_self, scene)
            collector._stages["scene_finished_drain_concat"] += time.perf_counter() - started
            return result

        self._replace(renderer_cls, "play", wrapped_play)
        self._replace(renderer_cls, "update_frame", wrapped_update_frame)
        self._replace(renderer_cls, "get_frame", wrapped_get_frame)
        self._replace(renderer_cls, "save_static_frame_data", wrapped_save_static)
        self._replace(renderer_cls, "scene_finished", wrapped_scene_finished)

        if orig_add_frame is not None:

            def wrapped_add_frame(
                renderer_self: CairoRenderer,
                frame: object,
                num_frames: int = 1,
            ) -> object:
                started = time.perf_counter()
                result = orig_add_frame(renderer_self, frame, num_frames)
                collector._stages["add_frame_enqueue"] += time.perf_counter() - started
                collector._frames_enqueued += num_frames
                return result

            self._replace(renderer_cls, "add_frame", wrapped_add_frame)

    def _patch_scene_and_encoder(self) -> None:
        collector = self
        orig_update_mobjects = Scene.update_mobjects
        orig_is_cached = SceneFileWriter.is_already_cached
        orig_enc_write = VideoSegmentEncoder.write_frame
        orig_enc_finish = VideoSegmentEncoder.finish

        def wrapped_update_mobjects(scene_self: Scene, dt: float) -> object:
            started = time.perf_counter()
            result = orig_update_mobjects(scene_self, dt)
            collector._stages["update_mobjects"] += time.perf_counter() - started
            return result

        def wrapped_is_cached(writer_self: SceneFileWriter, hash_invocation: str) -> bool:
            hit = bool(orig_is_cached(writer_self, hash_invocation))
            collector._last_cache_hit = hit
            return hit

        def wrapped_enc_write(
            encoder_self: VideoSegmentEncoder,
            pixels: object,
            *,
            repeat: int = 1,
        ) -> object:
            started = time.perf_counter()
            result = orig_enc_write(encoder_self, pixels, repeat=repeat)
            elapsed = time.perf_counter() - started
            with collector._encoder_lock:
                collector._encoder_write_s += elapsed
                collector._encoder_frames += repeat
            return result

        def wrapped_enc_finish(encoder_self: VideoSegmentEncoder) -> object:
            started = time.perf_counter()
            result = orig_enc_finish(encoder_self)
            elapsed = time.perf_counter() - started
            with collector._encoder_lock:
                collector._encoder_finish_s += elapsed
                collector._encoder_segments += 1
            return result

        self._replace(Scene, "update_mobjects", wrapped_update_mobjects)
        self._replace(SceneFileWriter, "is_already_cached", wrapped_is_cached)
        self._replace(VideoSegmentEncoder, "write_frame", wrapped_enc_write)
        self._replace(VideoSegmentEncoder, "finish", wrapped_enc_finish)

    def build_report(self) -> TelemetryReport:
        wall = max(0.0, time.perf_counter() - self._wall_start)
        ru_end = resource.getrusage(resource.RUSAGE_SELF)
        ru_start = self._ru_start or ru_end
        play_total = self._stages["play_total"]
        play_accounted = (
            self._stages["renderer_update_frame"]
            + self._stages["get_frame"]
            + self._stages["add_frame_enqueue"]
            + self._stages["save_static_frame"]
            + self._stages["update_mobjects"]
        )
        drain_concat = self._stages["scene_finished_drain_concat"]
        stages: dict[str, float] = {
            "construct_non_play": round(max(0.0, wall - play_total - drain_concat), 3),
            "update_mobjects": round(self._stages["update_mobjects"], 3),
            "renderer_update_frame": round(self._stages["renderer_update_frame"], 3),
            "get_frame": round(self._stages["get_frame"], 3),
            "add_frame_enqueue": round(self._stages["add_frame_enqueue"], 3),
            "save_static_frame": round(self._stages["save_static_frame"], 3),
            "play_other_interp_hash": round(max(0.0, play_total - play_accounted), 3),
            "scene_finished_drain_concat": round(drain_concat, 3),
        }
        plays_rendered = max(0, self._plays_total - self._plays_cached)
        cache_hit_rate = (
            round(self._plays_cached / self._plays_total, 4) if self._plays_total else 0.0
        )
        renderer_name = getattr(config.renderer, "value", str(config.renderer))
        with self._encoder_lock:
            encoder_threads: EncoderThreadStats = {
                "write_frame_seconds": round(self._encoder_write_s, 3),
                "finish_seconds": round(self._encoder_finish_s, 3),
                "frames": self._encoder_frames,
                "segments": self._encoder_segments,
            }
        return {
            "plugin": "manim_xpd",
            "plugin_version": PLUGIN_VERSION,
            "manim_version": str(manim.__version__),
            "renderer": str(renderer_name),
            "plugins_loaded": sorted(get_plugins()),
            "render_wall_seconds": round(wall, 3),
            "cpu_user_seconds": round(max(0.0, ru_end.ru_utime - ru_start.ru_utime), 3),
            "cpu_sys_seconds": round(max(0.0, ru_end.ru_stime - ru_start.ru_stime), 3),
            "peak_rss_mib": round(ru_end.ru_maxrss / 1024.0, 1),
            "frames_rendered": self._frames_rendered,
            "frames_enqueued": self._frames_enqueued,
            "plays_total": self._plays_total,
            "plays_cached": self._plays_cached,
            "plays_rendered": plays_rendered,
            "cache_hit_rate": cache_hit_rate,
            "stages_seconds": stages,
            "encoder_threads": encoder_threads,
            "animation_classes": dict(sorted(self._animation_classes.items())),
            "plays": list(self._plays),
        }


def attach_telemetry() -> TelemetryCollector:
    """Attach and return a TelemetryCollector for the current Manim process."""
    collector = TelemetryCollector()
    collector.attach()
    return collector


def parse_wrapper_args(argv: Sequence[str]) -> tuple[Path, list[str]]:
    if len(argv) < MIN_WRAPPER_ARGS or argv[0] != "--output" or argv[2] != "--":
        msg = "Usage: python -m manim_xpd.telemetry --output <path> -- <manim args...>"
        raise ValueError(msg)
    return Path(argv[1]), list(argv[3:])


def main(argv: Sequence[str] | None = None) -> int:
    output_path, manim_args = parse_wrapper_args(sys.argv[1:] if argv is None else argv)
    collector = attach_telemetry()
    exit_code = 0
    try:
        manim_cli.main(args=manim_args, prog_name="manim", standalone_mode=False)
    except SystemExit as exc:
        code = exc.code
        exit_code = code if isinstance(code, int) else 1
    finally:
        report = collector.build_report()
        collector.detach()
        output_path.parent.mkdir(parents=True, exist_ok=True)
        pending = output_path.with_suffix(".tmp")
        pending.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
        pending.replace(output_path)
    return exit_code


if __name__ == "__main__":
    sys.exit(main())
