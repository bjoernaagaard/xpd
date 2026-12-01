# Use SciPy probes to choose reports and fixes

Status. Accepted.

`research/scipy-rules/removed/gen_rules.py` generates `removed-in-scipy.yml` and `deprecated-in-scipy.yml` from the probe table in `runs/probe.jsonl`. Every old form raises under `python -W error` on SciPy 1.18.1, as recorded in `runs/proof.jsonl`. The rules leave code under a SciPy version check, a `hasattr` check, or a `try` that catches `ImportError` or `AttributeError` alone because it supports older SciPy. The generator and probe data under `research/` are untracked and local to homelab.

The private-module fixes require the public namespace to contain the same object. Replacing an entire module import stays manual because later references can use names that did not move to the public namespace. For other removals, an expression rewrite can change the module when the source already names its parent. A bare module name supplies no such reference, and an import can mix moved and unmoved names.

`empty-csr-write` and `per-value-scipy-call` bind the name in an ordered ast-grep `all` before later clauses use it. `log-of-scipy-det` puts absolute-value patterns first because a failed constraint on the first matching pattern does not retry another. `log-of-special` limits the `log_ndtr` claim to the left tail and the `gammaln` claim to avoiding overflow. The probes did not show a consistent benefit in the right tail or close to the roots of the log gamma function.

Consequences. A rewrite stays manual when it must choose the pairs in a loop, as with `distance-per-pair`, choose the shape of the result, as with `query-per-point`, or factor a matrix in a statement before the loop, as with `solve-in-loop`. The pack declares `np` and bare replacement names so xpd can offer those fixes only where the corresponding imports exist.

Evidence. See the named rules under `rules/scipy/`, `rules/scipy/pack.yml` and the generator's probe files.
