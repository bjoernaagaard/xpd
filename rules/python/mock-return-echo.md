A test that constructs a local `unittest.mock.Mock(return_value=...)` and only asserts that calling that mock directly returns the same literal verifies only the mock's own configuration, never production behavior.

```diff lang="python"
-from unittest.mock import Mock
+from pricing import apply_discount


-def test_price_discount() -> None:
-    price = Mock(return_value=80)
-    assert price(100) == 80
+def test_price_discount() -> None:
+    assert apply_discount(100) == 80
```

## What the rule reports

Reports undecorated, fixture-free test functions in test files that bind a single unchanged local `unittest.mock.Mock` or `MagicMock` with a literal `return_value`, exercise no other consumer or call contract, and have a single `assert` comparing a direct call on that mock (`==`) to the exact same literal.

The rule leaves alone:

- Tests that pass a mock into a real consumer or check collaborator call contracts such as `assert_called_once_with`.
- Mocks configured with `side_effect` or `wraps`, patched targets, fixtures, reassigned bindings, aliased mocks, or calls whose arguments invoke real code.
- Deterministic replay checks, idempotence checks, and boundary expectations that call real functions rather than echoing a local mock literal.

## How to fix it

Run `uvx xpd@latest check --plan` and `uvx xpd@latest check --apply-plan` (or MCP `fix_plan` and `fix_apply_plan`) and supply a replacement test body that calls the real operation and asserts an independent expected result. Verify that mutating the production implementation causes the rewritten test to fail.
