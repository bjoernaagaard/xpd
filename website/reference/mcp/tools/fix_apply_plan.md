Apply answered fix plans atomically through the syntax validator and rollback journal. Pass the
`plan_id`, `params`, and optional `file_sha256` guard returned by `fix_plan`.

## Example

Submitting an empty answer batch for `samples/pipeline/leaky.py` leaves the file unchanged and
returns zero applied edits.

```json
{"answers":[],"paths":["samples/pipeline/leaky.py"]}
```

```json
{"applied":0,"files_changed":0,"moved":[]}
```

## Errors

If any target file changed since `file_sha256` was recorded, or if an answer fails syntax
validation, the entire batch rolls back and no files are modified.
