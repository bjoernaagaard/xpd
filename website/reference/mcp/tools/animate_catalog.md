Browse the bundled ManimGX 0.1.1 module catalog offline to compare sibling primitives side by side before writing scene code. Omit `family` to list every module family, or pass a family name such as `motion`, `easing`, `timeline`, `shapes`, `plotting`, or `three_d`. See [`xpd animate catalog`](../../../commands/animate/catalog/) and the [animation guide](../../../guides/animate/).

## Example

```json
{"family":"motion"}
```

```json
{"version":"0.1.1","query":"motion","modules":["manimgx.animation.motion"],"symbols":["..."]}
```

## Errors

An unknown family name fails with the CLI error listing valid module families.
