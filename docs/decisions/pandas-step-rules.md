# Prove a frame in metadata for the pandas step rules

Status. Accepted.

`pandas/frame-column-write`, `pandas/nested-step-calls` and `pandas/script-steps` each match a syntax that plain Python also uses, so each rule asks `src/frames.rs` through its metadata to prove that the name holds a frame. `frame` and `parameter` on `frame-column-write` keep a write only to a parameter annotated `pd.DataFrame` that nothing assigns again, which leaves a dict, a list, a NumPy array, `self.frame` and a frame the function made itself alone. The key must be a string with no computed part, because `assign` takes the column name as a keyword. `holds` on `nested-step-calls` proves the innermost argument, and the three functions must be plain names that are not Python builtins. An ast-grep rule cannot count statements, so `script-steps` matches every assignment at the top of a module and `frameScript` keeps the first statement of a script. A module with a cell marker runs cell by cell and is left alone.

Consequences. `frame-column-write` and `script-steps` have no fix, because a later statement may read the changed frame and xpd cannot choose the steps. The fix of `nested-step-calls` is unsafe, because `pipe` is a method of a frame, a Series and a groupby only.

Evidence. See `rules/pandas/frame-column-write.yml`, `rules/pandas/nested-step-calls.yml`, `rules/pandas/script-steps.yml` and `src/frames.rs`.
