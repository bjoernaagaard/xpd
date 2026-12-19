Duplicate and near-duplicate functions or classes across modules drift silently when one copy is fixed and another is missed.

## What the rule reports

Reports production Python functions and classes (at least 80 body syntax tokens) that share 80% or more normalized token runs within one file or across modules in the workspace graph, including exact copies and variable-renamed look-alikes. Shorter module-level functions with at least 12 body tokens also qualify across files when their bodies match exactly once parameters and assigned names are bound by first use, so renamed or reordered parameters still match while `a / b` and `b / a` do not. A body under 40 tokens must call something or read an attribute, keeps its free names and string literals, and needs a public name on one side of the pair. Same-named methods on distinct classes implementing a shared interface are excluded. Function comparison measures function bodies (not `def` signatures), keeps called names, attributes, keyword argument names, numeric constants, and formula string literals (such as `np.einsum` subscripts, `.query(...)`, and regex patterns), and skips no-op numeric coercions (`np.asarray`, `np.array`, `float`, and similar wrappers), zero-argument `.item()` calls, and parameter-coercion boilerplate (such as `p = np.asarray(x, dtype=...)`).

## How to fix it

Extract one canonical implementation parameterized by what differs, import it from each caller, and delete the duplicate copies. Run `xpd check --plan --format json` to inspect the structured `RefactorBrief` plan and every related definition location.

For intentional non-exact (<100%) mirror pairs (such as symmetric primal/dual or distribution CDF/SF equations that stay clearer as separate functions), document the pair in `pyproject.toml`. Prefer qualified selectors (`Class.method`, `module.path:Class.method`, or `path/to/file.py::Class.method`) so the exemption scopes only to that pair; bare names are also accepted:

```toml
[tool.xpd.untangle]
allowed-duplicates = [
  { names = ["SkewedStudentT._standard_cdf", "SkewedStudentT._standard_sf"], reason = "Mirrored distribution tail equations" },
  { names = ["pkg.mod:supplier_cost", "pkg.mod:consumer_cost"], reason = "Mirrored signs for distinct domain equations" },
]
```

Exact 100% duplicates are never exempted by `allowed-duplicates`.
