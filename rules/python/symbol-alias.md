Aliasing a class, function, type, or public attribute under a second name leaves two names for one thing in the codebase. Update callers to use the real name directly, and delete the alias.

```diff lang="python"
-class LegacyClient(OrderClient):
-    pass
-
-
-fetch_orders = load_orders
-
-client = LegacyClient()
-orders = fetch_orders(client)
+client = OrderClient()
+orders = load_orders(client)
```

## What the rule reports

The rule reports six ways code creates an internal symbol alias:

- An untyped assignment at module or class level that binds one identifier directly to another, such as `OldClient = OrderClient` or `legacy_parse = parse_orders`.
- A PEP 695 `type` alias or annotated `Old: TypeAlias = Target` whose right-hand side is a single identifier or dotted attribute without composing a compound type.
- An undecorated class with one simple or dotted superclass and an empty body (`pass`, `...`, or only a docstring) that adds no behavior.
- A `@property` whose body only returns a public attribute on `self`, such as `return self.price`.

The rule leaves alone the cases in the list:

- The discard target `_ = value` and dunder assignments such as `__all__`.
- Constant-to-constant bindings where both names are uppercase (`TIMEOUT = DEFAULT_TIMEOUT`), typed field defaults (`limit: int = DEFAULT_LIMIT`), and script variables assigned from another value variable bound earlier in the same module (`result = df`).
- Compound `type` aliases that name a generic, union, or callable such as `type Row = tuple[str, float]`, and nominal types created with `typing.NewType`.
- Subclasses of exceptions, warnings, protocols, ABCs, enums, mixins, `BaseModel`, and `TypedDict`, where an empty subclass defines a distinct type in the hierarchy.
- `@property` getters that expose a private backing attribute such as `return self._price`.

## How to fix it

Run `xpd check --fix --unsafe-fixes` to apply the automatic fix, or `xpd check --plan` / MCP `fix_plan` when a site needs a refactor brief.

Rename every caller to use the canonical symbol or attribute directly, and delete the alias in the same commit. If a type alias needs distinct nominal checking, replace it with `typing.NewType`.
