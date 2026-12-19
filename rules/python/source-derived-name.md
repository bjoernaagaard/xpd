Name a declaration or a string option in `Literal[...]` after its purpose. Rename a function, class, parameter, variable or option that contains a configured source word and update its uses.

```toml
[tool.xpd.references]
name-paths = ["src", "tests"]
banned-words = ["webel", "mstl"]
allowed-names = ["distortion"]
surname-directory = "papers"
title-acronym-paths = ["src"]
surname-reference-paths = ["src"]
```

All keys are optional. Paths are files or directories relative to the project file. Without `name-paths`, the rule checks the project. Without any source words, it is off. Names listed in `allowed-names` (case-insensitive) are exempt both as exact identifiers and as derived source words.

The rule adds the leading lowercase surname from immediate subdirectories named like `webel2025study` to the explicit word list. The surname must have at least four letters followed by four digits. It also collects acronyms that open quoted titles in numpydoc References sections under `title-acronym-paths`, such as `"MSTL: A Seasonal-Trend ..."`, and NFKD ASCII-folded first-author surnames of at least four letters from numpydoc References sections under `surname-reference-paths`.

Matching ignores case and splits snake case and camel case into words. A source word of six or more characters also matches a run of consecutive whole words joined together, without matching inside a single longer word.
