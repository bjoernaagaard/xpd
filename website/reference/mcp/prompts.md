Each prompt guides an agent through one xpd MCP workflow using this server's tools directly. The
server completes the `package` and `rule` arguments as it does in resource templates.

## lint_and_fix

The agent runs `audit`, applies `fix` and `fix_plan`/`fix_apply_plan`, and repeats until
`strict_clean` is true and `next` is null.

## review

The agent reviews a path or git range with `check`, `map`, `catalog`, and optional `index`/`find` code-similarity lookup without editing files.

## refactor_data_logic

The agent refactors a script, clears lint findings with `audit`, and proves with `equiv` that
`result` did not change.

## build_pipeline

The agent builds a scikit-learn model from a data file, saves it with its contract, chooses
libraries via `find` and `discovery_gate`, and verifies the pipeline with `audit`, `xpo`, and
`equiv`.
