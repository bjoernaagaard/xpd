`np.random.default_rng()` inside a loop builds a new Generator on every pass. Create it once before the loop and draw from it.

```diff lang="python"
-noise = [np.random.default_rng().normal() for _ in range(n)]
+rng = np.random.default_rng()
+noise = rng.normal(size=n)
```

## What the rule reports

The rule reports `np.random.default_rng()` without a seed inside a `for` or `while` body or a comprehension. Each call gathers entropy, the random bits for a seed, from the operating system, which takes about 5 microseconds. The rule leaves a loop alone that seeds each pass from its loop variable.

A constant seed is also left alone. It repeats the same stream on each pass.

## How to fix it

Run `xpd check --fix --unsafe-fixes` to apply the automatic fix, or `xpd check --plan` / MCP `fix_plan` when a site needs a refactor brief.
