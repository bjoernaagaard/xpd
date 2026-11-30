Check a pinned preprocessing inventory against xpd's index, exact lookup, categories, and keyword search. The inventory records the public APIs expected from each release and the source evidence for exclusions.

Run from the xpd checkout to check the bundled indexes and their command-line lookup.

```sh
xpd library check-preprocessing
```

For a candidate index, supply the inventory that describes the package and version under review.

```sh
xpd library check-preprocessing --index candidate.json --inventory preprocessing.json
```

To see how to select a candidate and its inventory, print the command help.

```console
$ xpd library check-preprocessing --help | sed -n '1p'
Check pinned upstream preprocessing coverage in bundled or candidate indexes
```

A failure names the library, expected symbol, and failing stage. Exit code 0 means the check passed. Exit code 2 means coverage failed or an input could not be read.
