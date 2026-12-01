---
name: xpd-animate
description: Render and revise an editable ManimGX animation with xpd when the user wants a video, diagram, chart, formula, or concept explained in motion (not static charts or live CSS/UI animations).
---

# Animate with xpd

Use `xpd animate` when the user wants a rendered explanation, diagram, chart, math animation, or concept demo. Use the app's own animation tools for live UI motion. Run `xpd animate -h` for full CLI flags.

## Workflow

1. Read the conversation and relevant code or data, sketch opening, key change, and outcome, and ask when multiple distinct concepts fit.
2. Compare sibling ManimGX primitives before coding: run `xpd animate catalog <family>` for families such as `motion`, `easing`, `timeline`, `shapes`, `plotting`, `three_d`, `text`, `annotations`, or `sound`. Write a short beat sheet naming visual intent, family checked, chosen primitive, and why it beat its siblings.
3. Check the managed ManimGX runtime with `xpd animate doctor --json` (or MCP `animate_status`). Run `xpd animate setup` once if the pinned `manimgx` virtual environment is missing. Guides, catalog, and starter recipes work offline.
4. Start from a recipe (`xpd animate guide <recipe>`) or write a normal ManimGX `Scene` subclass (`import manimgx as m`). Text and LaTeX math (`m.Text`, `m.MathTex`, `m.Tex`) are typeset with bundled Typst and Noto fonts, with no local LaTeX or FFmpeg install. Pass local helpers or data files via `--asset <path>` and locate them relative to `__file__`.
5. Inspect before encoding video: run `xpd animate inspect <file> <Scene> --json` to check the timeline, annotated storyboard, and 2D layout diagnostics (clipping, text overlap, lines or fills over text, small labels). Pass `--time 1.5,end` to inspect exact moments.
6. Render a fast draft (`--profile draft`, 480p15) or start a durable workflow preview (`xpd animate start` or `--profile preview`, 1080p60) and inspect the storyboard. Approve the inspected revision (`xpd animate approve`) to render final quality (4K60). Return the video, beat sheet, and source bundle or manifest.

## Motion a viewer can follow

These limits come from Colin Ware, "Information Visualization: Perception for Design", fourth edition (2021), guidelines G4.3, G6.30, G9.8, G9.12, and G9.13.

- **Pace:** Move objects at 0.5 to 4 degrees of visual angle per second, roughly 2 to 14 percent of the frame width per second when the frame spans about 28 degrees, as a laptop screen does at arm's length.
- **Segments:** Break the animation into short beats with one change each, and hold the result before the next beat.
- **Continuity:** Keep anchor objects on screen across a transition so the viewer can follow what moved.
- **Contrast:** Give moving marks a luminance difference from the background, since a hue difference alone is hard to track in motion.
- **Narration:** Highlight a part just before the caption or voice that describes it.

## CLI and profiles

```sh
xpd animate catalog motion
xpd animate guide sequence > cache_miss.py
xpd animate inspect cache_miss.py CacheMiss --json
xpd animate start cache_miss.py CacheMiss --json
xpd animate revise RUN --revision 1 --note "Hold the last frame longer" --json
xpd animate approve RUN --revision 2 --json
```

Use `xpd animate status RUN --json`, `xpd animate resume RUN`, or standalone `xpd animate render <file> <Scene> --profile draft|preview|final|still` (`still` renders the last frame at 720p). Jobs live under `.xpd-animate/jobs/`; pass `--no-cache` to bypass verified cache reuse. Look up ManimGX signatures with `xpd api manimgx.Scene.play` or `xpd find --package manimgx "<query>"`.

## Local MCP

Use `animate_status`, `animate_render` (accepting a project path or inline `source` `{entry, files, from_job}` plus `assets`), and `animate_artifact` (`contact_sheet`, `video`, `still`, `subtitles`, `source`, `manifest`, or `log`) over local stdio. Run `xpd animate catalog`, `xpd animate guide`, and `xpd animate inspect` in the shell.

## Starter recipes

| Recipe (`xpd animate guide`) | Scene class | Shows |
| --- | --- | --- |
| `sequence` | `CacheMiss` | Request cache miss followed by cache hit |
| `chart` | `SalesChart` | Monthly values revealed with March highlighted |
| `math` | `CompletingTheSquare` | Equation transformed into a square and solutions |
| `geometry` | `MovingGeometry` | Moving right triangle with fixed right angle |
| `sorting` | `SortingTrace` | Insertion sort with sorted prefix markers |
| `three_d` | `CameraOrbit` | Camera orbit around a rectangular prism on the GPU |
