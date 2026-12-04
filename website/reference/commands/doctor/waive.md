Record an explicit strict-core waiver with a mandatory reason in `[tool.xpd.doctor.waivers]`.

Every recorded waiver is surfaced as `RecordedDebt` in `xpd audit --fail-on-debt-increase`.

## Example

```console
$ xpd doctor waive --help | sed -n '/^Usage:/p'
Usage: xpd doctor waive [OPTIONS] --reason <REASON> <ID>
```
