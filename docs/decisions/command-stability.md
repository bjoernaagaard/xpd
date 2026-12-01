# Keep command verification independent of local settings

Status. Accepted.

Rule test snapshots use xpd's default house style so developer settings cannot change expected output. Discovery questions marked open preserve a requested query and expected answer without including them in the ranking gate. The embedding backend keeps its default thread count because more threads slowed short searches under concurrent load.

When invoking ast-grep, xpd leaves default context counts out of the argument list. Ast-grep counts an explicitly supplied value as a flag occurrence and rejects a combination such as `--after` with `--context`. Paths go after `--` so a name that starts with a dash is interpreted as a path.

Evidence. See `src/cases.rs`, `src/cli.rs`, `src/embed.rs` and `src/query.rs`.
