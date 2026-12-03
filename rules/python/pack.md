# Python

The Python rules report style choices that no formatter or type checker makes, and they run on
every file, whatever it imports. The `python` skill in
[`skills/`](https://github.com/bjoernaagaard/xpd/tree/main/skills) holds the rest of the style
and the read-only Python review workflow.

| Group | Rules |
| --- | --- |
| Names | `module-private-name`, `vague-module-name`, `generic-verb-name`, `import-alias`, `wildcard-import` |
| Search | `error-message-prefix`, `deprecated-without-decorator`, `interpolated-key`, `hasattr-probe` |
| Shims and aliases | `pass-through-function`, `symbol-alias`, `getattr-shim`, `parameter-alias`, `defensive-type-coercion`, `import-fallback`, `dual-key-fallback`, `fallback-on-exception` |
| Modules | `import-side-effect`, `module-too-large` |
| Types | `typing-cast`, `dict-str-any`, `id-without-newtype`, `record-without-namedtuple`, `json-without-type`, `same-type-conversion`, `float-around-number` |
| Functions | `multi-line-call-argument`, `repeated-block`, `function-too-large`, `look-alike-definition` |
| Tests | `mock-import`, `test-skip`, `test-rerun`, `test-sleep`, `test-suppressed-health-check` |
| Comprehensions | `comprehension-merges-dicts`, `unpacked-comprehension`, `comprehension-two-fors`, `comprehension-multi-line`, `comprehension-among-arguments` |
| Standard library | `setdefault-without-defaultdict`, `counting-loop-without-counter`, `strptime-without-fromisoformat`, `elapsed-without-perf-counter`, `toml-without-tomllib` |
| Speed and memory | `front-insert-in-loop`, `orjson-loads-decoded`, `slotted-base-without-slots` |

## Names

Name each module after what it holds, leave the underscore off module level names, give each verb its object, and import each symbol under its real name.

- module-private-name
- vague-module-name
- generic-verb-name
- import-alias
- wildcard-import

## Search

Put the words a search uses where the search lands, so a message from a log or a deprecated name leads to its source in one search.

- error-message-prefix
- deprecated-without-decorator
- interpolated-key
- hasattr-probe

## Shims and aliases

Keep one name, one import path, and one key per concept. Delete pass-through wrappers, symbol aliases, dynamic `__getattr__` shims, parameter aliases, fallback imports, dual-key lookups, and silent fallback handlers instead of leaving compatibility shims behind.

- pass-through-function
- symbol-alias
- getattr-shim
- parameter-alias
- defensive-type-coercion
- import-fallback
- dual-key-fallback
- fallback-on-exception

## Modules

Keep calls and environment reads out of the top level of a module so an import runs no work, and keep module statement counts under the size ratchet.

- import-side-effect
- module-too-large

## Types

State the real type in a signature, so the type checker can check the keys and the values the function uses.

- typing-cast
- dict-str-any
- id-without-newtype
- record-without-namedtuple
- json-without-type
- same-type-conversion
- float-around-number

## Functions

Keep multi-line expressions out of call argument lists so each step has a name, collapse repeated statement groups into a loop over the varying part, and keep function statement counts under the size ratchet.

- multi-line-call-argument
- repeated-block
- function-too-large
- look-alike-definition

## Tests

Test with real objects and let every test run once, because a mock, a skip, a rerun or a sleep lets a test pass while the code is wrong.

- mock-import
- test-skip
- test-rerun
- test-sleep
- test-suppressed-health-check

## Comprehensions

Write a loop when a comprehension merges dicts, unpacks, holds two `for` clauses or runs over several lines, and give a comprehension a name before you pass it with other arguments, because both are easier to read.

- comprehension-merges-dicts
- unpacked-comprehension
- comprehension-two-fors
- comprehension-multi-line
- comprehension-among-arguments

## Standard library

Use what the standard library already has before you write it by hand.

- setdefault-without-defaultdict
- counting-loop-without-counter
- strptime-without-fromisoformat
- elapsed-without-perf-counter
- toml-without-tomllib

## Speed and memory

Leave out work that the measured alternative skips, when the code can always take the
alternative.

- front-insert-in-loop
- orjson-loads-decoded
- slotted-base-without-slots

## References and naming

Projects can keep citations in References sections and reserve source words for prose.

- citation-outside-references
- source-derived-name
