Check the pinned 15-role workflow taxonomy inventory against xpd's bundled indexes, exact lookup, callable kinds, and role listing.

Run from the xpd checkout to verify every pinned package version and symbol role in `indexes/coverage/workflow-roles.json`.

```sh
xpd library check-workflow-roles
```

To inspect an alternate manifest, pass `--inventory`.

```sh
xpd library check-workflow-roles --inventory workflow-roles.json
```

To see the available flags, print the command help.

```console
$ xpd library check-workflow-roles --help | sed -n '1p'
Check pinned 15-role workflow taxonomy coverage against bundled indexes
```

A failure names the library, expected symbol, and failing stage. Exit code 0 means coverage passed. Exit code 2 means coverage failed or the manifest could not be read.
