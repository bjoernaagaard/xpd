# Review numerical optimization and portfolio solves

Use the `xpo` math-opt workflow (`xpo workflow survey math-opt <paths>`, or the `xpo` MCP `workflow_survey` tool) to audit the objective, constraints, solver evidence, and portfolio evaluation of a numerical optimization problem. Check which of `cvxpy`, `pymoo`, `skfolio` and `scipy` the project installs; if a fitting package is missing, ask the user whether to install it before falling back to manual code.

## Asks

- audit numerical optimization and portfolio solves
- check CVXPY DCP and solver acceptance
- review skfolio backtest leakage
- assess pymoo Pareto front convergence

## Code

```python
import cvxpy as cp

x = cp.Variable()
problem = cp.Problem(cp.Minimize(cp.abs(x)), [x >= 1])
```

## Commands

1. List problems, findings and design questions with `xpo workflow survey math-opt <paths> --format json`.
2. Commit inputs and run `xpo workflow start math-opt <paths>`. Evaluate the actual solution at meaningful tolerances in the project's checks.
3. Record each design question's reasoned answer with `xpo workflow answer <run-id> <question-id> "<reason>"`.
4. Use `xpo workflow status <run-id>` to resume, and close with `xpo workflow finish <run-id>`.

Use `xpd find 'walk forward portfolio cross validation' --package skfolio`, `xpd find skfolio.model_selection.WalkForward --exact`, `xpd find pymoo.optimize.minimize --exact`, and `xpd find cvxpy/non-dcp-problem --exact` to check supported calls and patterns.

## Rules

- cvxpy/non-dcp-problem
- cvxpy/unchecked-solver-status
- cvxpy/constraint-unit-mismatch
- pymoo/unseeded-run
- pymoo/hv-reference-point
- skfolio/skfolio-fit-on-holdout
- skfolio/skfolio-cpcv-zero-purge
- skfolio/skfolio-shuffled-returns-split
