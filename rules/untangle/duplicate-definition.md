Duplicate and near-duplicate functions or classes across modules drift silently when one copy is fixed and another is missed.

## What the rule reports

Reports production Python functions and classes (at least 80 syntax tokens) that share 80% or more normalized token runs within one file or across modules in the workspace graph, including exact copies and variable-renamed look-alikes. Same-named methods on distinct classes implementing a shared interface are excluded. Parameter-coercion boilerplate (such as `np.asarray(x, dtype=...)`) is skipped during normalization, and formula string literals (such as `np.einsum` subscripts, `.query(...)`, and regex patterns) keep their exact text so distinct mathematical formulas are not conflated.

## How to fix it

Extract one canonical implementation parameterized by what differs, import it from each caller, and delete the duplicate copies. Run `xpd check --plan --format json` to inspect the structured `RefactorBrief` plan and every related definition location.

For intentional non-exact (<100%) mirror pairs (such as symmetric primal/dual or supplier/consumer equations that stay clearer as separate functions), document the pair in `pyproject.toml`:

```toml
[tool.xpd.untangle]
allowed-duplicates = [
  { names = ["supplier_cost", "consumer_cost"], reason = "Mirrored signs for distinct domain equations" },
]
```

Exact 100% duplicates are never exempted by `allowed-duplicates`.
