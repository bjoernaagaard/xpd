Commit the fix and run its gate. The gate checks the project, compares findings and records its verdict. A design fix must edit a file that owns a cited checklist item.

Run `xpd enhance harden gate fix-id`.

## Example

```console
$ xpd enhance harden gate --help | sed -n '/^Usage:/p'
Usage: xpd enhance harden gate [OPTIONS] <FIX>
```
