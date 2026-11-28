Check whether this host has the managed ManimGX runtime. Run `xpd animate setup` when the status reports a missing runtime.

## Example

```json
{}
```

```json
{"ready":"...","version":"0.1.1","runtime":"...","reason":"..."}
```

## Errors

A runtime that is unavailable normally reports `ready: false` with a reason.
