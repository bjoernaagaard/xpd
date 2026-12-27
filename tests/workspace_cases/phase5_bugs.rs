//! The bugs of the workspace analyses that the owner's audit in issue #31 reproduced, so that the
//! move to `xpd_graph` cannot copy them unnoticed.
//!
//! A test of a bug that is still open ends in [`settle`] with `const FIXED: bool = false` and
//! passes only while the bug is there. To fix one, make the analysis or the fixer give the right
//! result and set `FIXED` to `true`. Each test first shows that its project is sound: the same run
//! without a cache is right, or the code works before the fix.

use std::path::Path;
use std::process::{Command, Output};

use serde_json::{Value, json};
use tempfile::TempDir;

use super::untangle_common::{rule_hits, run_check, write_files};
use super::{apply, python, report, xpd};

/// What a run did in the situation that a bug is about.
enum Outcome {
    Buggy,
    Correct,
    /// Neither the recorded bug nor the right result.
    Changed(String),
}

/// Passes when `outcome` is the one that `fixed` promises.
fn settle(fixed: bool, outcome: Outcome) {
    match (fixed, outcome) {
        (false, Outcome::Buggy) | (true, Outcome::Correct) => {}
        (false, Outcome::Correct) => panic!("Bug fixed! Flip FIXED to true."),
        (true, Outcome::Buggy) => panic!("This bug was fixed and is back."),
        (_, Outcome::Changed(found)) => panic!(
            "The result is neither the recorded bug nor the right one. If the test no longer \
             describes the bug, update it.\n{found}"
        ),
    }
}

/// A Python module of 16 lines, which is long enough to be reported as orphaned.
const RUN_MODULE: &str = "\"\"\"A task that another module or a script runs.\"\"\"


def run() -> int:
    total = 0
    for step in range(10):
        if step % 2:
            total += step
        else:
            total -= step
    return total


def rerun() -> int:
    first = run()
    return first + run()
";

const ORPHAN_RULE: &str = "orphaned-module";

/// The files that `xpd check . --rule untangle` reports as orphaned in `project`. The caches live
/// in `cache`, and `None` turns them off.
fn orphans(project: &Path, cache: Option<&Path>) -> Vec<String> {
    let mut command = xpd(project);
    command
        .args(["check", ".", "--rule", "untangle"])
        .env_remove("XPD_NO_CACHE");
    match cache {
        Some(folder) => command.env("XPD_CACHE_DIR", folder),
        None => command.env("XPD_NO_CACHE", "1"),
    };
    let found = report(&mut command);
    rule_hits(found["issues"].as_array().unwrap(), ORPHAN_RULE)
        .into_iter()
        .map(|(file, _)| file)
        .collect()
}

/// Compares a cached run with the right answer, which is that nothing is orphaned.
fn stale_orphan_outcome(project: &Path, cache: &Path, stale: &str) -> Outcome {
    assert_eq!(orphans(project, None), [""; 0], "a run without a cache");
    let cached = orphans(project, Some(cache));
    if cached.is_empty() {
        Outcome::Correct
    } else if cached == [stale] {
        Outcome::Buggy
    } else {
        Outcome::Changed(format!("orphaned modules: {cached:?}"))
    }
}

/// The key of the cached corpus result covers source files and not `pyproject.toml`, so a new
/// entry point does not clear an old finding.
#[test]
fn stale_cache_pyproject_scripts_clears_orphaned_module() {
    const FIXED: bool = true;
    let dir = TempDir::new().unwrap();
    let (project, cache) = (dir.path().join("project"), dir.path().join("cache"));
    write_files(
        &project,
        &[
            ("pkg/__init__.py", ""),
            ("pkg/main.py", "print(\"started\")\n"),
            ("pkg/cli.py", RUN_MODULE),
        ],
    );
    assert_eq!(orphans(&project, Some(&cache)), ["pkg/cli.py"]);

    write_files(
        &project,
        &[(
            "pyproject.toml",
            "[project]\nname = \"demo\"\nversion = \"0.1.0\"\n\n[project.scripts]\nmycli = \"pkg.cli:run\"\n",
        )],
    );
    settle(FIXED, stale_orphan_outcome(&project, &cache, "pkg/cli.py"));
}

#[test]
fn stale_cache_tracks_external_references_and_setup_cfg() {
    let dir = TempDir::new().unwrap();
    let (project, cache) = (dir.path().join("project"), dir.path().join("cache"));
    write_files(
        &project,
        &[
            ("pkg/__init__.py", ""),
            ("pkg/main.py", "print('main')\n"),
            ("pkg/cli.py", RUN_MODULE),
        ],
    );
    for (name, text) in [
        (
            "setup.cfg",
            "[options.entry_points]\nconsole_scripts =\n    demo = pkg.cli:run\n",
        ),
        ("README.md", "Run with python -m pkg.cli\n"),
    ] {
        write_files(&project, &[(name, "")]);
        assert_eq!(orphans(&project, Some(&cache)), ["pkg/cli.py"]);
        write_files(&project, &[(name, text)]);
        assert!(orphans(&project, Some(&cache)).is_empty(), "{name}");
        write_files(&project, &[(name, "")]);
        assert_eq!(orphans(&project, Some(&cache)), ["pkg/cli.py"]);
    }
}

/// A cached import must resolve against files added after the initial scan.
#[test]
fn stale_cache_added_module_already_imported_not_orphaned() {
    const FIXED: bool = true;
    let dir = TempDir::new().unwrap();
    let (project, cache) = (dir.path().join("project"), dir.path().join("cache"));
    write_files(
        &project,
        &[
            ("pkg/__init__.py", ""),
            (
                "pkg/app.py",
                "import pkg.helper\n\nprint(pkg.helper.run())\n",
            ),
            ("pkg/other.py", "print(\"other\")\n"),
        ],
    );
    assert_eq!(orphans(&project, Some(&cache)), [""; 0]);

    write_files(&project, &[("pkg/helper.py", RUN_MODULE)]);
    settle(
        FIXED,
        stale_orphan_outcome(&project, &cache, "pkg/helper.py"),
    );
}

/// Runs `xpd check` with every fix of `rule` that needs no plan.
fn fix(root: &Path, rule: &str) {
    let out = xpd(root)
        .env("XPD_NO_CACHE", "1")
        .args(["check", ".", "--rule", rule, "--fix", "--unsafe-fixes"])
        .output()
        .unwrap();
    assert!(matches!(out.status.code(), Some(0 | 1)), "{out:?}");
}

fn try_python(root: &Path, code: &str) -> Output {
    Command::new("python3")
        .current_dir(root)
        .args(["-B", "-c", code])
        .output()
        .unwrap()
}

/// Runs `code` after a fix. It is right when it still prints `expected`, and shows the bug when
/// Python raises a `NameError` about `lost`.
fn lost_name_outcome(root: &Path, code: &str, expected: &str, lost: &str) -> Outcome {
    let out = try_python(root, code);
    let error = String::from_utf8_lossy(&out.stderr);
    if out.status.success() && String::from_utf8_lossy(&out.stdout) == expected {
        Outcome::Correct
    } else if error.contains(&format!("NameError: name '{lost}' is not defined")) {
        Outcome::Buggy
    } else {
        Outcome::Changed(format!("{out:?}"))
    }
}

/// `import pkg.b` binds `pkg`, but the fixer looks only for runtime uses of `b`.
#[test]
fn fix_import_cycle_type_checking_keeps_runtime_pkg_binding() {
    const FIXED: bool = true;
    const CODE: &str = "import pkg.a; print(pkg.a.limit(None))";
    let dir = TempDir::new().unwrap();
    write_files(
        dir.path(),
        &[
            ("pkg/__init__.py", "LIMIT = 3\n"),
            (
                "pkg/a.py",
                "import pkg.b\n\n\ndef limit(box: \"pkg.b.Box | None\") -> int:\n    return pkg.LIMIT\n\n\ndef unbox(box: pkg.b.Box) -> int:\n    return box.size\n",
            ),
            (
                "pkg/b.py",
                "import pkg.a\n\n\nclass Box:\n    size = 1\n\n    def limit(self) -> int:\n        return pkg.a.limit(self)\n",
            ),
        ],
    );
    let cycles = rule_hits(&run_check(dir.path(), &["."], None), "import-cycle");
    assert_eq!(cycles, [("pkg/a.py".to_owned(), 1)]);
    assert_eq!(python(dir.path(), &["-c", CODE]), "3\n");

    fix(dir.path(), "untangle/import-cycle");
    settle(FIXED, lost_name_outcome(dir.path(), CODE, "3\n", "pkg"));
}

/// The fixer replaces the import by the code of the module, and nothing binds the alias.
#[test]
fn fix_single_use_module_preserves_import_alias() {
    const FIXED: bool = true;
    const CODE: &str = "import pkg.caller; print(pkg.caller.doubled())";
    let dir = TempDir::new().unwrap();
    let helper = format!("{RUN_MODULE}\n\ndef rest() -> int:\n    return rerun() - run()\n");
    write_files(
        dir.path(),
        &[
            ("pkg/__init__.py", ""),
            (
                "pkg/caller.py",
                "from pkg.helper import run as alias\n\n\ndef doubled() -> int:\n    return 2 * alias()\n",
            ),
            ("pkg/helper.py", &helper),
        ],
    );
    let single_use = rule_hits(&run_check(dir.path(), &["."], None), "single-use-module");
    assert_eq!(single_use, [("pkg/helper.py".to_owned(), 0)]);
    assert_eq!(python(dir.path(), &["-c", CODE]), "10\n");

    fix(dir.path(), "untangle/single-use-module");
    assert!(!dir.path().join("pkg/helper.py").exists());
    settle(FIXED, lost_name_outcome(dir.path(), CODE, "10\n", "alias"));
}

/// The plan splits an import whose names now come from two modules into two statements, and only
/// the first keeps the indentation of the block.
#[test]
fn fix_reexport_inside_if_block_stays_inside_block() {
    const FIXED: bool = true;
    const RULE: &str = "untangle/private-import-reexport";
    const FILE: &str = "app/main.py";
    let code = |enabled: &str| {
        format!(
            "import builtins; builtins.ENABLED = {enabled}; import app.main as main; \
             print(hasattr(main, 'helper'), hasattr(main, 'extra'))"
        )
    };
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    write_files(
        root,
        &[
            (
                "lib/__init__.py",
                "from lib._internal import helper\n\n__all__ = [\"helper\"]\n",
            ),
            (
                "lib/_internal.py",
                "def helper():\n    return 1\n\n\ndef extra():\n    return 2\n",
            ),
            ("app/__init__.py", ""),
            (
                FILE,
                "if ENABLED:\n    from lib._internal import helper, extra\n",
            ),
        ],
    );
    let bound = |enabled: &str| python(root, &["-c", &code(enabled)]);
    assert_eq!(bound("True"), "True True\n");
    assert_eq!(bound("False"), "False False\n");

    let planned = report(
        xpd(root)
            .env("XPD_NO_CACHE", "1")
            .args(["check", ".", "--rule", RULE, "--plan"]),
    );
    let answers: Vec<Value> = planned["plans"]
        .as_array()
        .unwrap()
        .iter()
        .map(|plan| {
            json!({
                "plan_id": plan["plan_id"],
                "file_sha256": plan["file_sha256"],
                "params": plan["candidates"][0],
            })
        })
        .collect();
    assert_eq!(answers.len(), 1, "{planned}");
    let applied = apply(root, RULE, &json!({ "answers": answers }));
    assert!(applied.status.success(), "{applied:?}");
    let outcome = match (bound("True").as_str(), bound("False").as_str()) {
        ("True True\n", "False False\n") => Outcome::Correct,
        ("True True\n", "False True\n") => Outcome::Buggy,
        _ => Outcome::Changed(std::fs::read_to_string(root.join(FILE)).unwrap()),
    };
    settle(FIXED, outcome);
}

/// The messages of the import cycles in a crate with these files below `src`.
fn rust_cycles(files: &[(&str, &str)]) -> Vec<String> {
    let dir = TempDir::new().unwrap();
    write_files(
        dir.path(),
        &[(
            "Cargo.toml",
            "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
        )],
    );
    write_files(&dir.path().join("src"), files);
    let issues = run_check(dir.path(), &["."], None);
    assert_eq!(rule_hits(&issues, ORPHAN_RULE), []);
    issues
        .iter()
        .filter(|issue| issue["rule"] == "import-cycle")
        .map(|issue| issue["message"].as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn rust_inline_mod_tests_use_super_no_false_cycle() {
    const B: (&str, &str) = ("b.rs", "use crate::a;\n\npub fn go() {\n    a::b();\n}\n");
    let with_tests = |tests: &str| {
        let text = format!("pub fn b() {{}}\n\n{tests}\n");
        rust_cycles(&[("lib.rs", "mod a;\nmod b;\n"), ("a.rs", &text), B])
    };
    for tests in [
        "#[cfg(test)]\nmod tests {\n    use super::*;\n    use super::b;\n}",
        "mod inner {\n    use super::b;\n}",
        "mod outer {\n    mod inner {\n        use super::super::b;\n    }\n}",
        "#[cfg(test)]\nmod tests {\n    use crate::b::go;\n}",
        "#[cfg(test)]\n#[allow(unused)]\n/// Uses the other module.\nmod tests {\n    use super::super::b;\n}",
        "#[cfg(all(unix, test))]\nmod tests {\n    fn f() {\n        use crate::b;\n    }\n}",
        "#[cfg(test)]\nuse crate::b::go;",
        "mod tests {\n    #![cfg(test)]\n    use crate::b::go;\n}",
    ] {
        assert_eq!(with_tests(tests), [""; 0], "{tests}");
    }
    for runtime in [
        "mod inner {\n    use super::super::b;\n}",
        "#[cfg(not(test))]\nmod inner {\n    use crate::b;\n}",
        "#[cfg(any(test, unix))]\nmod inner {\n    use crate::b;\n}",
        "#[cfg(test)]\nmod tests {}\n\nuse crate::b::go;",
    ] {
        assert_eq!(with_tests(runtime).len(), 1, "{runtime}");
    }

    let test_file = rust_cycles(&[
        ("lib.rs", "mod a;\nmod b;\n"),
        ("a.rs", "pub fn b() {}\n\n#[cfg(test)]\nmod tests;\n"),
        ("a/tests.rs", "use crate::b::go;\n"),
        B,
    ]);
    assert_eq!(test_file, [""; 0], "a test module in its own file");

    let genuine = rust_cycles(&[
        ("lib.rs", "mod c;\nmod d;\n"),
        ("c.rs", "use crate::d;\n"),
        ("d.rs", "use crate::c;\n"),
    ]);
    assert_eq!(genuine.len(), 1, "{genuine:?}");
    assert!(genuine[0].contains("src/c.rs, src/d.rs"), "{genuine:?}");
}

/// A TypeScript module of 16 lines, which is long enough to be reported as orphaned.
const TS_MODULE: &str = "export function run(limit: number): number {
  let total = 0;
  for (let step = 0; step < limit; step += 1) {
    if (step % 2 === 1) {
      total += step;
    } else {
      total -= step;
    }
  }
  return total;
}

export function rerun(limit: number): number {
  const first = run(limit);
  return first + run(limit);
}
";

const TS_CONFIG: &str = "apps/web/tsconfig.json";

/// The orphaned files of a monorepo whose app imports `packages/shared/util.ts` as `specifier`.
fn typescript_orphans(specifier: &str, configs: &[(&str, &str)]) -> Vec<(String, u64)> {
    let dir = TempDir::new().unwrap();
    let index = format!("import {{ rerun }} from \"{specifier}\";\n\nconsole.log(rerun(3));\n");
    write_files(
        dir.path(),
        &[
            ("apps/web/src/index.ts", &index),
            ("packages/shared/util.ts", TS_MODULE),
        ],
    );
    write_files(dir.path(), configs);
    rule_hits(&run_check(dir.path(), &["."], None), ORPHAN_RULE)
}

/// An alias that starts with `@` counts as a reference even when it does not resolve, so most
/// cases use `common/*`, which only the inherited `paths` can link to its file.
#[test]
fn typescript_extended_tsconfig_path_aliases_not_orphaned() {
    const BASE: (&str, &str) = (
        "tsconfig.base.json",
        r#"{ "compilerOptions": { "baseUrl": ".", "paths": {
            "@shared/*": ["packages/shared/*"], "common/*": ["packages/shared/*"] } } }"#,
    );
    let live = [
        (
            "one parent",
            "common/util",
            vec![
                BASE,
                (TS_CONFIG, r#"{ "extends": "../../tsconfig.base.json" }"#),
            ],
        ),
        (
            "a scoped alias",
            "@shared/util",
            vec![
                BASE,
                (TS_CONFIG, r#"{ "extends": "../../tsconfig.base.json" }"#),
            ],
        ),
        (
            "a parent without its extension",
            "common/util",
            vec![BASE, (TS_CONFIG, r#"{ "extends": "../../tsconfig.base" }"#)],
        ),
        (
            "a list of parents",
            "common/util",
            vec![
                BASE,
                (
                    "strict.json",
                    r#"{ "compilerOptions": { "strict": true } }"#,
                ),
                (
                    TS_CONFIG,
                    r#"{ "extends": ["../../tsconfig.base.json", "../../strict.json"] }"#,
                ),
            ],
        ),
        (
            "a folder two levels up, without baseUrl",
            "common/util",
            vec![
                (
                    "config/tsconfig.json",
                    r#"{ "compilerOptions": { "paths": { "common/*": ["../packages/shared/*"] } } }"#,
                ),
                ("apps/tsconfig.json", r#"{ "extends": "../config" }"#),
                (TS_CONFIG, r#"{ "extends": "../tsconfig.json" }"#),
            ],
        ),
        (
            "a child with paths of its own",
            "common/util",
            vec![
                BASE,
                (
                    TS_CONFIG,
                    r#"{ "extends": "../../tsconfig.base.json", "compilerOptions": {
                        "paths": { "~/*": ["apps/web/src/*"] } } }"#,
                ),
            ],
        ),
        (
            "a child that replaces the pattern",
            "common/util",
            vec![
                (
                    "tsconfig.base.json",
                    r#"{ "compilerOptions": { "paths": { "common/*": ["gone/*"] } } }"#,
                ),
                (
                    TS_CONFIG,
                    r#"{ "extends": "../../tsconfig.base.json", "compilerOptions": {
                        "paths": { "common/*": ["../../packages/shared/*"] } } }"#,
                ),
            ],
        ),
        (
            "an inherited baseUrl",
            "util",
            vec![
                (
                    "tsconfig.base.json",
                    r#"{ "compilerOptions": { "baseUrl": "packages/shared" } }"#,
                ),
                (TS_CONFIG, r#"{ "extends": "../../tsconfig.base.json" }"#),
            ],
        ),
        (
            "parents in a circle",
            "common/util",
            vec![
                (
                    "tsconfig.base.json",
                    r#"{ "extends": "./apps/web/tsconfig.json", "compilerOptions": {
                        "paths": { "common/*": ["./packages/shared/*"] } } }"#,
                ),
                (TS_CONFIG, r#"{ "extends": "../../tsconfig.base.json" }"#),
            ],
        ),
    ];
    for (case, specifier, configs) in live {
        assert_eq!(typescript_orphans(specifier, &configs), [], "{case}");
    }

    let unrelated = [BASE, (TS_CONFIG, r#"{ "extends": "../../missing.json" }"#)];
    assert_eq!(
        typescript_orphans("common/util", &unrelated),
        [("packages/shared/util.ts".to_owned(), 0)],
        "a parent that does not exist"
    );
}

#[test]
fn single_use_module_keeps_alias_imported_by_another_file() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let helper = format!("{RUN_MODULE}\n\ndef rest() -> int:\n    return rerun() - run()\n");
    let caller = "from pkg.helper import run as alias\n\ndef doubled():\n    return 2 * alias()\n";
    for import in [
        "from pkg.caller import alias as invoke",
        "from .caller import alias as invoke",
    ] {
        write_files(
            root,
            &[
                ("pkg/__init__.py", ""),
                ("pkg/helper.py", &helper),
                ("pkg/caller.py", caller),
                (
                    "pkg/client.py",
                    &format!("def call():\n    {import}\n    return invoke()\n"),
                ),
            ],
        );
        let issues = run_check(root, &["."], None);
        let hit = issues
            .iter()
            .find(|issue| {
                issue["rule"] == "single-use-module"
                    && issue["file"].as_str().unwrap().ends_with("pkg/helper.py")
            })
            .unwrap();
        assert!(hit["fix"].is_null(), "{hit}");
        fix(root, "untangle/single-use-module");
        assert_eq!(
            std::fs::read_to_string(root.join("pkg/caller.py")).unwrap(),
            caller
        );
        assert_eq!(
            python(root, &["-c", "from pkg.client import call; print(call())"]),
            "5\n"
        );
    }
}

fn notebook(first: &str, second: &str) -> Value {
    json!({
        "nbformat":4, "nbformat_minor":5, "metadata":{"project":"demo"},
        "cells":[
            {"id":"intro","cell_type":"markdown","metadata":{},"source":["int(markdown.size)"]},
            {"id":"inputs","cell_type":"code","metadata":{"tags":["keep"]},"execution_count":1,
             "outputs":[{"output_type":"stream","name":"stdout","text":["saved"]}],"source":[first]},
            {"id":"shell","cell_type":"code","metadata":{},"execution_count":2,"outputs":[],"source":["%%bash\n","int(shell.size)"]},
            {"id":"results","cell_type":"code","metadata":{},"execution_count":null,"outputs":[],"source":[second]}
        ]
    })
}

const NOTEBOOK_RULE: &str = "python/same-type-conversion";

#[test]
fn notebook_checks_only_python_cells_in_files_and_directories() {
    let dir = TempDir::new().unwrap();
    let book = notebook("count = int(a.size)", "ok = bool(any(items))");
    super::write(dir.path(), "book.ipynb", &book.to_string());
    for path in ["book.ipynb", "."] {
        let result = report(xpd(dir.path()).args(["check", path, "--rule", NOTEBOOK_RULE]));
        let issues = result["issues"].as_array().unwrap();
        assert_eq!(issues.len(), 2, "{result}");
        assert!(issues[0]["message"].as_str().unwrap().contains("a.size"));
        assert!(
            issues[1]["message"]
                .as_str()
                .unwrap()
                .contains("any(items)")
        );
    }
}

#[test]
fn notebook_fixes_keep_other_cells_outputs_ids_and_metadata() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let book = notebook("count = int(int(a.size))", "ok = bool(any(items))");
    super::write(root, "book.ipynb", &book.to_string());
    for count in [3, 0] {
        let result =
            report(xpd(root).args(["check", "book.ipynb", "--fix", "--rule", NOTEBOOK_RULE]));
        assert_eq!(result["fixed"], count, "{result}");
        assert_eq!(result["issues"], json!([]));
        let after: Value =
            serde_json::from_slice(&std::fs::read(root.join("book.ipynb")).unwrap()).unwrap();
        assert_eq!(after, notebook("count = a.size", "ok = any(items)"));
    }
}

#[test]
fn notebook_rejects_cross_cell_edits_before_writing() {
    use xpd_fix::{Consent, Draft, FileFix, FixError, edit::replace};
    use xpd_project::notebook::{NotebookEditError, NotebookFile};
    let mut book = NotebookFile::from_json(&notebook("a = 1", "b = 2").to_string()).unwrap();
    let view = book.syntax_view();
    let range = 4..7;
    let draft = Draft::new(xpd_wire::Applicability::Safe, [replace(range.clone(), "3")]);
    assert!(matches!(
        FileFix::new(&book.file_source(&view), draft, Consent::None),
        Err(FixError::CrossesCell(_))
    ));
    assert!(matches!(
        book.apply_edits(&[(range, "3".into())]),
        Err(NotebookEditError::CrossCell(_))
    ));
    assert_eq!(book.source_code(), "a = 1\nb = 2\n");
}

#[test]
fn notebook_import_reaches_a_local_module() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    write_files(
        root,
        &[
            ("pkg/__init__.py", ""),
            ("pkg/helper.py", RUN_MODULE),
            ("pkg/app.py", "print('app')\n"),
        ],
    );
    assert_eq!(orphans(root, None), ["pkg/helper.py"]);
    super::write(
        root,
        "book.ipynb",
        &notebook("from pkg.helper import run", "run()").to_string(),
    );
    assert!(orphans(root, None).is_empty());
}

#[test]
fn incomplete_notebook_is_skipped_without_a_write() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let raw = r#"{"cells":[]}"#;
    super::write(root, "broken.ipynb", raw);
    let output = xpd(root)
        .args([
            "check",
            "broken.ipynb",
            "--fix",
            "--rule",
            NOTEBOOK_RULE,
            "--format",
            "json",
        ])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("cannot read broken.ipynb"));
    let result = report(xpd(root).args(["check", ".", "--fix", "--rule", NOTEBOOK_RULE]));
    assert_eq!(result["fixed"], 0);
    assert_eq!(
        std::fs::read_to_string(root.join("broken.ipynb")).unwrap(),
        raw
    );
}

#[test]
fn stale_cache_added_typescript_and_javascript_modules_not_orphaned() {
    for (entry, entry_src, added, added_src) in [
        (
            "index.ts",
            "import { rerun } from \"./helper\";\nconsole.log(rerun(3));\n",
            "helper.ts",
            TS_MODULE,
        ),
        (
            "index.js",
            "const { rerun } = require(\"./helper\");\nconsole.log(rerun(3));\n",
            "helper.js",
            "function run(limit) {\n  let total = 0;\n  for (let step = 0; step < limit; step += 1) {\n    if (step % 2 === 1) {\n      total += step;\n    } else {\n      total -= step;\n    }\n  }\n  return total;\n}\n\nfunction rerun(limit) {\n  const first = run(limit);\n  return first + run(limit);\n}\n\nmodule.exports = { run, rerun };\n",
        ),
    ] {
        let dir = TempDir::new().unwrap();
        let (project, cache) = (dir.path().join("project"), dir.path().join("cache"));
        write_files(&project, &[(entry, entry_src)]);
        assert_eq!(orphans(&project, Some(&cache)), [""; 0], "{entry}");

        write_files(&project, &[(added, added_src)]);
        assert_eq!(orphans(&project, None), [""; 0], "{added} uncached");
        assert_eq!(orphans(&project, Some(&cache)), [""; 0], "{added} cached");
    }
}

#[test]
fn single_use_module_keeps_alias_read_as_module_attribute() {
    let helper = format!("{RUN_MODULE}\n\ndef rest() -> int:\n    return rerun() - run()\n");
    let caller = "from pkg.helper import run as alias\n\ndef doubled():\n    return 2 * alias()\n";
    for (client, expr) in [
        (
            "import pkg.caller\n\ndef call():\n    return pkg.caller.alias()\n",
            "from pkg.client import call; print(call())",
        ),
        (
            "from pkg import caller\n\ndef call():\n    return caller.alias()\n",
            "from pkg.client import call; print(call())",
        ),
    ] {
        let dir = TempDir::new().unwrap();
        let root = dir.path();
        write_files(
            root,
            &[
                ("pkg/__init__.py", ""),
                ("pkg/helper.py", &helper),
                ("pkg/caller.py", caller),
                ("pkg/client.py", client),
            ],
        );
        let issues = run_check(root, &["."], None);
        let hit = issues
            .iter()
            .find(|issue| {
                issue["rule"] == "single-use-module"
                    && issue["file"].as_str().unwrap().ends_with("pkg/helper.py")
            })
            .unwrap();
        assert!(hit["fix"].is_null(), "{hit}");
        fix(root, "untangle/single-use-module");
        assert_eq!(
            std::fs::read_to_string(root.join("pkg/caller.py")).unwrap(),
            caller
        );
        assert_eq!(python(root, &["-c", expr]), "5\n");
    }
}

#[test]
fn notebook_plan_and_apply_plan_preserve_cells_and_allow_mixed_batch() {
    let dir = TempDir::new().unwrap();
    let root = dir.path();
    let book = notebook(
        "if ENABLED:\n    from lib._internal import helper, extra",
        "value = 1",
    );
    write_files(
        root,
        &[
            (
                "lib/__init__.py",
                "from lib._internal import helper\n\n__all__ = [\"helper\"]\n",
            ),
            (
                "lib/_internal.py",
                "def helper():\n    return 1\n\n\ndef extra():\n    return 2\n",
            ),
            ("app/__init__.py", ""),
            (
                "app/main.py",
                "if ENABLED:\n    from lib._internal import helper, extra\n",
            ),
        ],
    );
    super::write(root, "book.ipynb", &book.to_string());
    let rule = "untangle/private-import-reexport";
    let planned = report(
        xpd(root)
            .env("XPD_NO_CACHE", "1")
            .args(["check", ".", "--rule", rule, "--plan"]),
    );
    let plans = planned["plans"].as_array().unwrap();
    assert_eq!(plans.len(), 2, "{planned}");
    let answers: Vec<Value> = plans
        .iter()
        .map(|plan| {
            json!({
                "plan_id": plan["plan_id"],
                "file_sha256": plan["file_sha256"],
                "params": plan["candidates"][0],
            })
        })
        .collect();
    let applied = apply(root, rule, &json!({ "answers": answers }));
    assert!(applied.status.success(), "{applied:?}");

    let after_book: Value =
        serde_json::from_slice(&std::fs::read(root.join("book.ipynb")).unwrap()).unwrap();
    assert_eq!(after_book["metadata"], json!({"project": "demo"}));
    assert_eq!(after_book["cells"][0]["id"], "intro");
    assert_eq!(
        after_book["cells"][1]["outputs"][0]["text"],
        json!(["saved"])
    );
    assert_eq!(
        after_book["cells"][1]["source"],
        json!([
            "if ENABLED:\n",
            "    from lib import helper\n",
            "    from lib._internal import extra"
        ])
    );
    assert_eq!(
        std::fs::read_to_string(root.join("app/main.py")).unwrap(),
        "if ENABLED:\n    from lib import helper\n    from lib._internal import extra\n"
    );
}
