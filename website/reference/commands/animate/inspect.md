Inspect a named ManimGX scene without encoding video: print its play timeline, write an annotated storyboard PNG, and run 2D layout diagnostics (clipping, text overlap, lines or fills over text, and small labels). Pass `--time` to sample specific timestamps or `end`.

Follow the [animation guide](../../../guides/animate/) for a complete example.

## Example

```console
$ xpd animate inspect --help
...
```

## Exit status

| Exit code | Meaning |
| --- | --- |
| 0 | The scene ran with no 2D layout problems |
| 1 | The scene ran and reported 2D layout problems |
| 2 | Setup is missing or the scene failed to run |
