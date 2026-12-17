Building each constraint row as a dense `np.zeros` array stores every variable for every row. Collect the nonzero entries and build one sparse matrix.

```diff lang="python"
-row = np.zeros(n_var)
-row[columns] = values
-rows.append(row)
+row_ids.extend([len(lower)] * len(columns))
+col_ids.extend(columns)
+data.extend(values)
 ...
-LinearConstraint(np.asarray(rows), lower, upper)
+LinearConstraint(coo_array((data, (row_ids, col_ids)), shape=(len(lower), n_var)).tocsc(), lower, upper)
```

## What the rule reports

The rule reports `rows.append(row)` after `row = np.zeros(...)` and `row[cols] = values`, in a function that builds a `LinearConstraint`.

## How to fix it

`xpd check --plan` / `--apply-plan` (or MCP `fix_plan` / `fix_apply_plan`) gives a refactor brief for this rule.

`milp` and `linprog(method="highs")` accept sparse constraint matrices. A project with its own sparse row builder should use it instead.
