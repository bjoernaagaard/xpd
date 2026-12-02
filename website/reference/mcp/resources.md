An agent can read every rule and every skill of xpd as a resource. A client can ask the server to
complete the `package` and `rule` parts of a template, so the user picks a value from a list
while typing. The server offers only the rules of the package that is already chosen, so `rule`
with the text `chained` in the pandas pack completes to `chained-assignment`.

## xpd://rules

Every rule as a JSON list, with the same fields as `xpd rules --format json` and without `doc`.
It lists the project's own rules as well, and reads them again after the project's
`sgconfig.yml`, `xpd.yml` or a rule file has changed.

## xpd://version

The resource holds the installed xpd version and nothing else.

## skill://xpd/

The unified skill that `xpd skill` prints, covering everyday CLI commands, `xpd enhance`, `xpd quest`, and all recorded workflows. Each skill's `_manifest` lists its files with their size and SHA-256 hash, and clients that support the Skills extension list the skills.

## skill://xpd-quest/

The RPG-style quest handbook for `xpd quest`, guiding agents through goal intake, clarifying questions, sequenced workflow recommendations, and durable step tracking.

## xpd://rules/{package}

The rules of one pack, such as `xpd://rules/pandas`, as a JSON list.

## xpd://rules/{package}/{rule}

One rule's documentation as Markdown, the same text as its [rule page](../../rules/) and the
`doc` that `xpd rules` prints. `xpd://rules/pandas/no-inplace` starts like this.

````markdown
`inplace=True` gives no speedup and keeps the call out of a method chain. Assign the result instead.

```diff lang="python"
-df.dropna(inplace=True)
+df = df.dropna()
```
````

## skill://xpd-enhance/

The full enhance run: every track of `xpd enhance` in order, each fix gated, with dead, copied and look-alike code removed first.

## skill://xpd-look/

The look-first loop for improving a dashboard, chart, table, or report: render it, look at the picture, fix what is wrong, and compare before and after.

## skill://xpd-animate/

The offline animation workflow and its editable ManimGX recipes.

## xpd://animation/{job_id}/video.mp4

The video of a local preview or final render.

## xpd://animation/{job_id}/still.png

The last frame from a local still render.

## xpd://animation/{job_id}/contact-sheet.png

Annotated storyboard frames from a local video render or inspection.

## xpd://animation/{job_id}/subtitles.srt

Subtitles exported when a ManimGX scene uses narration or subcaptions.

## xpd://animation/{job_id}/source.zip

The editable scene and its saved inputs.

## xpd://animation/{job_id}/manifest.json

The settings and metadata of a local render job.

## xpd://animation/{job_id}/render.log

The saved log of a local render job.
