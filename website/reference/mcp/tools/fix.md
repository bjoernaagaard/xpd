Apply automatic safe fixes (or unsafe fixes when `unsafe_fixes` is true) to files inside the
project root. Never deletes files or definitions. Deletion rules require `fix_plan` followed by
`fix_apply_plan` with `confirm_delete: true`.

## Example

The call below checks `samples/good.py` for safe automatic fixes and leaves the clean file
unchanged.

```json
{"paths":["samples/good.py"]}
```

```json
{"fixed":0,"fixable":0,"skipped":0,"issues":[]}
```

## Errors

Paths outside the project root fail before modifying any file.
