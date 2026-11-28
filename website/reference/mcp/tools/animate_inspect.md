Inspect an existing project-relative ManimGX scene or an inline source bundle without encoding video. Returns the play timeline, 2D layout diagnostics, and a `job_id` whose annotated storyboard PNG can be retrieved with `animate_artifact`. Use local stdio.

## Errors

An unavailable runtime, a path outside the project, or an invalid scene fails with a diagnostic. Layout problems found by ManimGX return as a normal structured result with `layout_problem_count > 0`.
