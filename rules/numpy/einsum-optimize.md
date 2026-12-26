Without `optimize=`, `einsum` loops over every index at once, which was 339 times slower for three 100 by 100 matrices. Add `optimize=True`.

```diff lang="python"
-chain = np.einsum("ij,jk,kl->il", a, b, c)
+chain = np.einsum("ij,jk,kl->il", a, b, c, optimize=True)
```

## What the rule reports

The rule reports two forms:

- `np.einsum` with three or more 2-D operands and a 2-D result, such as `"ij,jk,kl->il"`, and no `optimize=`.
- The row-wise quadratic form `np.einsum("ij,jk,ik->i", a, b, a)` with a 1-D result when `a` and `b` are proven real-float arrays, which runs a naive nested loop instead of BLAS matmul.

## How to fix it

`xpd check --fix` applies the safe fix of this rule. `xpd check --fix --unsafe-fixes` also applies the unsafe fix. Check the result, because an unsafe fix can change what the code does.

The safe fix rewrites `np.einsum("ij,jk,ik->i", a, b, a)` to `np.sum((a @ b) * a, axis=1)` when `a` and `b` are proven real-float arrays. The unsafe fix adds `optimize=True` to the 2-D chain form.

The contraction order can change the last bits. The rule leaves a scalar result such as `"ij,jk,ki->"` alone, since optimizing that contraction can be slower.
