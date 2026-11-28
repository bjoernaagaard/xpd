---
name: python
description: >-
  Write, refactor, debug, or review general Python code (.py files, pyproject.toml, uv, ruff,
  ty, pandas, notebooks) when not already handled by an xpd workflow: apply typed idiomatic
  Python 3.10-3.15 rules when editing, or produce a prioritized rule-cited review report
  (without editing files) when asked to review, audit, critique, or check Python code. Do not
  activate solely because a target file ends in .py when the task is an xpd audit or ledger.
---

# Python engineering and code review

Read `requires-python` and tool settings in `pyproject.toml` before applying rules. Where a
project already has an explicit convention, follow the project.

## Mode 1: Writing, changing, or debugging Python

Run configured checks from the project root before finishing:
`ruff format .`, `ruff check .`, `ty check`, `xpd check .`, then run the real command on real data.

- **Names and modules**: keep module-level names public (no leading `_` unless framework-required)
  and list exports in `__all__`. No import-time I/O or mutable module state. Avoid `utils`,
  `helpers`, `common`, or `misc`. Use searchable 2-4 word public names and explicit dicts instead
  of f-string dynamic keys. Imports sit at top, absolute, one per line.
- **Control flow**: return early without `else` after `return`/`raise`. Keyword-only booleans and
  options; never mutable defaults (`None` or tuple instead). Single-line comprehensions with one
  `for` and at most one `if`; name comprehensions before passing alongside other args; build merged
  dicts in loops. No `lambda` bound to a name; no pass-through wrappers; one multi-line call per
  statement.
- **Types and stdlib**: annotate all parameters and returns. Model boundary data with `NamedTuple`
  (or `dataclass`/`TypedDict` when mutable/dict-shaped); never pass `dict[str, Any]` or raw
  `json.loads` across functions. No `typing.cast`, no redundant `float()`/`int()`/`str()` on typed
  values, no single-impl `Protocol`/`ABC`. Prefer `tomllib`, `functools.cache`, `defaultdict(list)`,
  `Counter`, `date.fromisoformat`, `time.perf_counter()`, `StrEnum`/`Literal`.
- **Errors and I/O**: raise specific built-in/project exceptions naming the offending value.
  Catch narrowly; no bare `except`; handle once (`from err` or log+stop). No runtime `assert`
  guards. Use `pathlib.Path`, `with`, `subprocess.run([...], check=True)` with timeouts, timezone-
  aware `datetime.now(UTC)`, and `logging.getLogger(__name__)`.
- **Proof**: verify by running real commands; never write mocked tests, skipped/retried/sleeping
  tests, or weakened lint settings. See [references/versions-and-tools.md](references/versions-and-tools.md)
  and [references/testing.md](references/testing.md).

## Mode 2: Reviewing Python code (read-only)

When asked to review, audit, critique, grade, or check Python code, **do not edit files** unless
explicitly asked.

1. **Scope**: inspect only what was named; distinguish library vs application and read `pyproject.toml`.
2. **Run read-only tools first**: `ruff format --check .`, `ruff check --no-fix .`,
   `ty check`, `xpd check <paths> --format json`, and optionally `xpd audit <paths> --format json`.
3. **Audit in priority order**: (1) Correctness (mutable defaults, import side effects, unclosed
   resources, naive datetimes, unsafe shell/deserialization), (2) Errors (bare/swallowed except,
   missing `from err`, runtime `assert`), (3) Types and boundaries (`Any`, `cast`, `dict[str, Any]`,
   missing stdlib idioms), (4) Module design (private module names, vague modules, duplicate names),
   (5) Readability and library habits, (6) Proof. See [references/checklist.md](references/checklist.md).
4. **Report format**: read [assets/review-template.md](assets/review-template.md) and use these
   exact section headings: `Must fix`, `Should fix`, `Consider`, and `What is already good` (do
   not contract the last heading; include 2-4 concrete strengths). Cite `file:line` and the exact
   rule ID (`python`, PEP 8, Ruff, ty, or `xpd` rule) with minimal suggested fixes.
