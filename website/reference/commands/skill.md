Use `xpd skill` to give an agent the instructions that go with the installed xpd. It prints the
agent skill, `SKILL.md`. With `--json`, it prints the bundled skills as a list of objects with `name` and
`files`, where each file has its `path` in the skill folder and its `text`.

## Examples

List the bundled skill names.

```console
$ xpd skill --json | jq -r '.[].name'
xpd
xpd-animate
xpd-enhance
xpd-look
xpd-quest
```

## Exit status

It exits 0.
