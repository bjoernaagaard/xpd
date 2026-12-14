Sibling packages that import each other cannot be understood, tested or moved apart, even when one side defers its import into a function or a `TYPE_CHECKING` block.

```diff lang="python"
 # pkg/beta/core.py
 class B:
     def make(self):
-        from pkg.alpha import A
+        from pkg.shared import A
         return A()
```

## What the rule reports

For every package, the rule treats each direct child as one node: a subpackage stands for every file under it, and a flat module stands for itself. The package's own `__init__.py` is not a node, so a child that imports its parent's facade adds no edge. An edge counts in any scope, including imports inside functions and under `if TYPE_CHECKING:`. The rule reports each strongly connected group of children that contains at least one subpackage, anchored on the first import into the group from its alphabetically first member. Groups of flat modules only belong to `untangle/import-cycle`. Test, generated and vendored files add no edges.

## How to fix it

Move the code both sides need into a leaf sibling that imports neither, or reverse one import so the dependency runs one way. `uvx xpd@latest check --plan` emits a plan that replaces the flagged import statement, so an agent can point it at the new leaf module.
