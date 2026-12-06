Writing an array as text with `np.savetxt` and parsing it back is slow and loses the dtype and the shape. Use `np.save` and `np.load`, which were hundreds of times faster.

```diff lang="python"
-np.savetxt("cache.txt", data)
-data = np.loadtxt("cache.txt")
+np.save("cache.npy", data)
+data = np.load("cache.npy")
```

## What the rule reports

The rule reports `np.loadtxt(f)` and `np.genfromtxt(f)` in a file that also calls `np.savetxt(f, ...)`, and `np.fromfile(f)` in a file that also calls `x.tofile(f)`, with the same file argument. `np.save` and `np.load` keep the dtype and the shape.

The rule requires a matching writer and reader in the same source file. For binary files it looks for a shared filename or a plain name, so it leaves a reader using a file object stored on `self` alone.

## How to fix it

Run `xpd check --fix --unsafe-fixes` for directly fixable forms, and `xpd check --plan` / `--apply-plan` (or MCP `fix_plan` / `fix_apply_plan`) for parameterized forms.

Change the writer and reader together. `np.save` adds `.npy` to a filename that lacks it. Raw `tofile` output stores neither a dtype nor byte order.
