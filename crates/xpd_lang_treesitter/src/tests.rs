use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use xpd_graph::{
    EntryPoints, ExtractContext, FindingKind, GraphLanguage, ImportScope, ModuleGraphFacts,
    ModuleImportGraph, Zone, analyze_modules,
};

use crate::rules::{TreeSitterLanguage, TreeSitterRuleSet};
use crate::{GoBackend, GoWorkspaceModule, analyze_go_workspace, backend_for_path};

const ROOT: &str = "/snapshot";

struct Workspace(BTreeMap<PathBuf, String>);

fn path(name: &str) -> PathBuf {
    Path::new(ROOT).join(name)
}

impl Workspace {
    fn new(files: &[(&str, &str)]) -> Self {
        Self(
            files
                .iter()
                .map(|(name, source)| (path(name), (*source).to_owned()))
                .collect(),
        )
    }

    fn extract<T>(&self, name: &str, run: impl FnOnce(&ExtractContext<'_>) -> Option<T>) -> T {
        let file = path(name);
        run(&ExtractContext {
            shown: name,
            tracked: Some(name),
            absolute: &file,
            text: &self.0[&file],
            workspace_root: Some(Path::new(ROOT)),
            path_exists: &|candidate| self.0.contains_key(candidate),
            read_file: &|candidate| self.0.get(candidate).cloned(),
        })
        .expect("supported source")
    }

    fn facts(&self, name: &str) -> ModuleGraphFacts {
        self.extract(name, |ctx| {
            backend_for_path(ctx.absolute)?.extract_facts(ctx)
        })
    }

    fn go(&self) -> Vec<GoWorkspaceModule> {
        self.0
            .keys()
            .filter(|file| file.extension().is_some_and(|ext| ext == "go"))
            .map(|file| {
                self.extract(file.strip_prefix(ROOT).unwrap().to_str().unwrap(), |ctx| {
                    GoBackend.extract_module(ctx)
                })
            })
            .collect()
    }
}

#[test]
fn rust_inline_super_uses_the_enclosing_module_and_test_edges_are_deferred() {
    let mut repo = Workspace::new(&[
        ("Cargo.toml", "[package]"),
        ("src/lib.rs", "mod a; mod b; mod item; mod b_helper;"),
        (
            "src/a.rs",
            "#[cfg(test)] mod tests { use super::*; use super::b_helper; use crate::b; }
            mod nested { use super::item; }
            #[cfg(all(feature = \"abc\", test))] mod gated { mod inner { use crate::b::other; } }",
        ),
        ("src/b.rs", "use crate::a;"),
        ("src/b_helper.rs", "use crate::a;"),
        ("src/item.rs", "use crate::a;"),
    ]);
    let mut modules = [
        "src/lib.rs",
        "src/a.rs",
        "src/b.rs",
        "src/b_helper.rs",
        "src/item.rs",
    ]
    .map(|file| repo.facts(file));
    assert!(modules[0].entry_points.is_root);
    assert_eq!(modules[1].imports.len(), 2);
    assert!(
        modules[1]
            .imports
            .iter()
            .all(|edge| edge.target == path("src/b.rs") && edge.scope == ImportScope::Deferred)
    );
    assert!(ModuleImportGraph::new(&modules).cycles().is_empty());
    repo.0
        .insert(path("src/a.rs"), "mod tests { use super::item; }".into());
    modules[1] = repo.facts("src/a.rs");
    assert!(modules[1].imports.is_empty());
    assert!(ModuleImportGraph::new(&modules).cycles().is_empty());
    repo.0.insert(
        path("src/a.rs"),
        "mod tests { #![cfg(test)] use crate::b::go; }
        #[cfg(test)] fn helper() { use crate::b::go; }"
            .into(),
    );
    modules[1] = repo.facts("src/a.rs");
    assert_eq!(modules[1].imports.len(), 2);
    assert!(
        modules[1]
            .imports
            .iter()
            .all(|edge| edge.target == path("src/b.rs") && edge.scope == ImportScope::Deferred)
    );
    assert!(ModuleImportGraph::new(&modules).cycles().is_empty());
    repo.0.insert(path("src/a.rs"), "use crate::b;".into());
    modules[1] = repo.facts("src/a.rs");
    let cycles = ModuleImportGraph::new(&modules).cycles();
    assert_eq!(cycles.len(), 1);
    assert_eq!(cycles[0].kind, FindingKind::ImportCycle);
    assert_eq!(cycles[0].places.len(), 2);
}

#[test]
fn rust_parent_declarations_aliases_and_nested_targets() {
    let repo = Workspace::new(&[
        ("Cargo.toml", ""),
        (
            "src/lib.rs",
            "pub mod owner; #[path = \"other/../custom.rs\"] mod mapped;",
        ),
        ("src/custom.rs", ""),
        (
            "src/owner.rs",
            "mod child; mod inner { use self::nested::{self, fun as renamed, *}; }",
        ),
        ("src/owner/child/mod.rs", "use super::thing;"),
        ("src/owner/inner/nested.rs", ""),
        ("src/bin/app/main.rs", "mod worker;"),
        ("src/bin/app/worker.rs", "use crate::common;"),
        ("src/bin/app/common.rs", ""),
        ("src/common.rs", ""),
        ("examples/demo.rs", ""),
        ("tests/suite.rs", ""),
        ("benches/speed.rs", ""),
    ]);
    let owner = repo.facts("src/owner.rs");
    assert_eq!(owner.imports.len(), 4);
    assert_eq!(owner.imports[2].bound, "renamed");
    assert_eq!(owner.imports[2].target, path("src/owner/inner/nested.rs"));
    let child = repo.facts("src/owner/child/mod.rs");
    assert!(child.imports.is_empty());
    assert!(child.suppress_orphan);
    assert!(repo.facts("src/custom.rs").suppress_orphan);
    assert_eq!(
        repo.facts("src/lib.rs").imports[1].target,
        path("src/custom.rs")
    );
    for file in [
        "examples/demo.rs",
        "tests/suite.rs",
        "benches/speed.rs",
        "src/bin/app/main.rs",
    ] {
        assert!(repo.facts(file).entry_points.is_root);
    }
    assert_eq!(
        repo.facts("src/bin/app/worker.rs").imports[0].target,
        path("src/bin/app/common.rs")
    );
}

#[test]
fn inherited_paths_reach_the_declaring_configs_workspace() {
    for base in ["", r#""baseUrl": "./","#] {
        let config = format!(
            r#"{{/* inherited */"compilerOptions": {{ {base} "paths": {{"@shared/*": ["packages/shared/*",],}},}}, // comment
        }}"#
        );
        let source = format!(
            "export function util() {{}}\n{}",
            "const other = 1;\n".repeat(15)
        );
        let repo = Workspace::new(&[
            ("tsconfig.base.json", &config),
            (
                "apps/web/tsconfig.json",
                r#"{"extends":"../../tsconfig.base.json"}"#,
            ),
            (
                "apps/web/src/index.ts",
                "import {util} from '@shared/util';",
            ),
            ("packages/shared/util.ts", &source),
        ]);
        let mut modules = [
            repo.facts("apps/web/src/index.ts"),
            repo.facts("packages/shared/util.ts"),
        ];
        assert_eq!(modules[0].imports[0].target, modules[1].file);
        assert_eq!(modules[0].language, GraphLanguage::TypeScript);
        let orphans = |modules: &[ModuleGraphFacts]| {
            analyze_modules(modules, &EntryPoints::default())
                .into_iter()
                .filter(|f| f.kind == FindingKind::OrphanedModule)
                .count()
        };
        assert_eq!(orphans(&modules), 0);
        modules[0].imports.clear();
        assert_eq!(orphans(&modules), 1);
    }
}

#[test]
fn aliases_merge_in_order_across_multiple_levels_and_directories() {
    let repo = Workspace::new(&[
        (
            "base.json",
            r#"{"compilerOptions":{"paths":{"@shared/*":["packages/shared/*"],"same":["packages/old"],"override":["packages/old"]}}}"#,
        ),
        ("config/tsconfig.json", r#"{"extends":"../base"}"#),
        (
            "config/later.json",
            r#"{"compilerOptions":{"paths":{"same":["new"],"override":["new"]}}}"#,
        ),
        (
            "app/jsconfig.json",
            r#"{"extends":["../config","../config/later.json"],"compilerOptions":{"paths":{"override":["src/own"]}}}"#,
        ),
        (
            "app/main.tsx",
            "import '@shared/foo'; import 'same'; import 'override';",
        ),
        ("packages/shared/foo.ts", ""),
        ("packages/old.ts", ""),
        ("config/new.ts", ""),
        ("app/src/own.ts", ""),
    ]);
    let module = repo.facts("app/main.tsx");
    assert_eq!(
        module
            .imports
            .iter()
            .map(|i| i.target.clone())
            .collect::<Vec<_>>(),
        ["packages/shared/foo.ts", "config/new.ts", "app/src/own.ts"].map(path)
    );
}

#[test]
fn base_url_and_paths_split_across_extends_chain() {
    let parent_base = Workspace::new(&[
        (
            "tsconfig.base.json",
            r#"{"compilerOptions":{"baseUrl":"packages/shared"}}"#,
        ),
        (
            "apps/web/tsconfig.json",
            r#"{"extends":"../../tsconfig.base.json","compilerOptions":{"paths":{"u":["util"]}}}"#,
        ),
        ("apps/web/index.ts", "import 'u';"),
        ("apps/web/util.ts", "export const wrong = 1;"),
        ("packages/shared/util.ts", "export const right = 1;"),
    ]);
    assert_eq!(
        parent_base.facts("apps/web/index.ts").imports[0].target,
        path("packages/shared/util.ts")
    );

    let child_base = Workspace::new(&[
        (
            "tsconfig.base.json",
            r#"{"compilerOptions":{"paths":{"u":["lib/u"]}}}"#,
        ),
        (
            "app/tsconfig.json",
            r#"{"extends":"../tsconfig.base.json","compilerOptions":{"baseUrl":"."}}"#,
        ),
        ("app/index.ts", "import 'u';"),
        ("lib/u.ts", "export const wrong = 1;"),
        ("app/lib/u.ts", "export const right = 1;"),
    ]);
    assert_eq!(
        child_base.facts("app/index.ts").imports[0].target,
        path("app/lib/u.ts")
    );
}

#[test]
fn circular_extends_keeps_local_aliases() {
    let repo = Workspace::new(&[
        (
            "tsconfig.json",
            r#"{"extends":"./other","compilerOptions":{"paths":{"here":["./found"]}}}"#,
        ),
        ("other.json", r#"{"extends":"./dir/../tsconfig.json"}"#),
        ("main.ts", "import 'here';"),
        ("found.ts", ""),
    ]);
    assert_eq!(repo.facts("main.ts").imports[0].target, path("found.ts"));
}

#[test]
fn mixed_typescript_imports_and_lazy_calls() {
    let repo = Workspace::new(&[
        (
            "src/one.ts",
            "import type {X} from './types.js';
            import {type Y, z as name} from './folder';
            const deferred = () => require('../lazy.cjs');
            if (ready) import('./other.mjs');
            function fake(require: any) { require('./types.js'); }
            await import('./other.mjs');
            export type {Y} from './folder';",
        ),
        ("src/types.tsx", ""),
        ("src/folder/index.ts", ""),
        ("lazy.cts", ""),
        ("src/other.mts", ""),
    ]);
    let module = repo.facts("src/one.ts");
    assert_eq!(
        module
            .imports
            .iter()
            .map(|edge| edge.scope)
            .collect::<Vec<_>>(),
        [
            ImportScope::TypeChecking,
            ImportScope::TypeChecking,
            ImportScope::TopLevel,
            ImportScope::Deferred,
            ImportScope::Deferred,
            ImportScope::TopLevel,
            ImportScope::TypeChecking
        ]
    );
    assert_eq!(module.imports[0].target, path("src/types.tsx"));
    assert_eq!(module.imports[2].target, path("src/folder/index.ts"));
    assert_eq!(module.imports[2].bound, "name");
    assert_eq!(module.imports[3].target, path("lazy.cts"));
    assert_eq!(module.imports[4].target, path("src/other.mts"));
}

#[test]
fn javascript_exports_entrypoints_and_zones() {
    let repo = Workspace::new(&[
        (
            "package.json",
            r#"{"exports":{".":{"import":"./dist/start.js"}},"bin":{"tool":"build/task.cjs"}}"#,
        ),
        (
            "src/start.ts",
            "const f = () => 'quoted'; export { f as run };",
        ),
        ("src/task.cts", "module.exports = {};"),
        ("src/barrel.jsx", "export * from './start';"),
        ("src/jest.config.cjs", ""),
        ("src/action.mjs", "#!/usr/bin/env node"),
        ("src/types.d.ts", ""),
        ("src/a.spec.js", ""),
        ("vendor/x.ts", ""),
        ("generated/x.ts", ""),
    ]);
    let start = repo.facts("src/start.ts");
    assert!(start.entry_points.is_entrypoint);
    assert!(start.exports.exports("run"));
    assert!(!start.exports.exports("f"));
    assert!(start.definitions[0].is_exported);
    assert!(start.references.quoted.contains("quoted"));
    assert_eq!(start.references.mentions["f"], 2);
    assert!(repo.facts("src/task.cts").entry_points.is_entrypoint);
    assert!(repo.facts("src/action.mjs").entry_points.is_entrypoint);
    assert!(repo.facts("src/barrel.jsx").exports.is_facade);
    for (name, zone) in [
        ("src/jest.config.cjs", Zone::Config),
        ("src/types.d.ts", Zone::Config),
        ("src/a.spec.js", Zone::Test),
        ("vendor/x.ts", Zone::Vendor),
        ("generated/x.ts", Zone::Generated),
    ] {
        assert_eq!(repo.facts(name).zone, zone);
    }
}

#[test]
fn go_packages_aggregate_production_edges_and_protect_test_imports() {
    let long = format!("package p\n{}", "var _ = 1\n".repeat(22));
    let repo = Workspace::new(&[
        ("go.mod", "module example.com/repo\n"),
        (
            "cmd/app.go",
            "package main\nimport alias \"example.com/repo/internal/one\"",
        ),
        (
            "cmd/app_test.go",
            "package main\nimport \"example.com/repo/internal/tested\"",
        ),
        ("internal/one/a.go", &long),
        ("internal/tested/a.go", &long),
        ("internal/orphan/a.go", &long),
        ("internal/init/a.go", &format!("{long}func init() {{}}")),
        ("a/first.go", "package a"),
        (
            "a/more.go",
            "package a\nimport (\n \"example.com/repo/b\"\n \"fmt\"\n)",
        ),
        ("b/first.go", "package b\nimport \"example.com/repo/a\""),
    ]);
    let app = repo.facts("cmd/app.go");
    assert_eq!(app.module_name.as_deref(), Some("example.com/repo/cmd"));
    assert_eq!(app.imports[0].target, path("internal/one"));
    assert_eq!(app.imports[0].bound, "alias");
    assert!(app.entry_points.is_entrypoint);
    assert_eq!(repo.facts("cmd/app_test.go").zone, Zone::Test);
    let findings = analyze_go_workspace(&repo.go());
    assert_eq!(findings.len(), 3, "{findings:?}");
    for (kind, file) in [
        (FindingKind::ImportCycle, "a/more.go"),
        (FindingKind::OrphanedModule, "internal/orphan/a.go"),
        (FindingKind::SingleUseModule, "internal/one/a.go"),
    ] {
        assert!(
            findings
                .iter()
                .any(|f| f.kind == kind && f.places.iter().any(|p| p.path == file))
        );
    }
}

#[test]
fn go_symbols_and_directives() {
    let repo = Workspace::new(&[
        ("go.mod", "module \"example.org/demo\""),
        (
            "api.go",
            "package api\n//go:linkname private remote.name\nfunc private() {}\n//export CFunc\nfunc CFunc() {}\ntype Exported struct{}\nfunc init() { private() }\nvar _ = \"quoted\"",
        ),
        (
            "auto.go",
            "// Code generated by tool. DO NOT EDIT.\npackage api",
        ),
        ("vendor/dep.go", "package dep"),
    ]);
    let file = repo.facts("api.go");
    assert_eq!(file.module_name.as_deref(), Some("example.org/demo"));
    assert!(file.entry_points.is_entrypoint);
    assert_eq!(file.definitions.len(), 3);
    assert!(file.definitions[0].decorated);
    assert!(file.definitions[2].is_exported);
    assert!(file.references.top_level_mentions.contains("CFunc"));
    assert!(file.references.quoted.contains("quoted"));
    assert_eq!(file.references.mentions["private"], 2);
    assert_eq!(repo.facts("auto.go").zone, Zone::Generated);
    assert_eq!(repo.facts("vendor/dep.go").zone, Zone::Vendor);
}

#[test]
fn fallback_runs_typescript_utilities_and_rust_patterns() {
    let rules = TreeSitterRuleSet::compile(&["id: debug\nlanguage: TypeScript\nrule: { matches: log }\n---\nid: other\nlanguage: TypeScript\nrule: { pattern: alert($A) }"],
        &["id: log\nlanguage: TypeScript\nrule: { pattern: console.log($A) }"]).unwrap();
    assert_eq!(
        Some(rules.language()),
        TreeSitterLanguage::from_path(Path::new("x.ts"))
    );
    let hits = rules.scan("alert(1); console.log(2);");
    assert_eq!(hits.len(), 2);
    assert_eq!(hits[0].rule_id, "other");
    assert_eq!(hits[1].rule_id, "debug");
    let rust =
        TreeSitterRuleSet::from_yaml("id: unwrap\nlanguage: Rust\nrule: { pattern: $A.unwrap() }")
            .unwrap();
    assert_eq!(
        rust.scan("fn f(){ value.unwrap(); }")[0].text,
        "value.unwrap()"
    );
}

#[test]
fn relaxed_python_pattern_reports_utf8_bytes_and_character_columns() {
    let rules = TreeSitterRuleSet::from_yaml("id: no-length\nlanguage: python\nrule: { pattern: { context: len($A), strictness: relaxed } }\nfix: size($A)").unwrap();
    assert!(rules.language().is_python());
    let source = "x = 0\né = len(data)\n";
    let hits = rules.scan(source);
    assert_eq!(hits.len(), 1);
    let hit = &hits[0];
    assert_eq!((hit.start_byte, hit.end_byte), (11, 20));
    assert_eq!(&source[hit.start_byte..hit.end_byte], hit.text);
    assert_eq!(
        (hit.start_line, hit.start_col, hit.end_line, hit.end_col),
        (2, 5, 2, 14)
    );
    assert_eq!(hit.replacement.as_deref(), Some("size(data)"));
}

#[test]
fn rust_uses_follow_path_overrides_and_standalone_targets() {
    let repo = Workspace::new(&[
        ("Cargo.toml", ""),
        (
            "src/lib.rs",
            "#[path = \"custom.rs\"] mod mapped; mod consumer;",
        ),
        ("src/custom.rs", "use crate::consumer;"),
        ("src/consumer.rs", "use crate::mapped::value;"),
        ("examples/demo.rs", "mod support;"),
        ("examples/support/mod.rs", ""),
    ]);
    let modules = [repo.facts("src/consumer.rs"), repo.facts("src/custom.rs")];
    assert_eq!(modules[0].imports[0].target, modules[1].file);
    assert_eq!(ModuleImportGraph::new(&modules).cycles().len(), 1);
    assert_eq!(
        repo.facts("examples/demo.rs").imports[0].target,
        path("examples/support/mod.rs")
    );
    assert!(!repo.facts("examples/support/mod.rs").entry_points.is_root);
}

#[test]
fn shared_parents_keep_the_precedence_of_the_last_extension() {
    let repo = Workspace::new(&[
        ("tsconfig.json", r#"{"extends":["./a","./b"]}"#),
        (
            "a.json",
            r#"{"extends":"./shared","compilerOptions":{"paths":{"lib":["first"]}}}"#,
        ),
        ("b.json", r#"{"extends":"./shared"}"#),
        (
            "shared.json",
            r#"{"compilerOptions":{"paths":{"lib":["second"]}}}"#,
        ),
        ("index.ts", "import 'lib';"),
        ("first.ts", ""),
        ("second.ts", ""),
    ]);
    assert_eq!(repo.facts("index.ts").imports[0].target, path("second.ts"));
}

#[test]
fn mixed_project_rules_are_partitioned_by_grammar() {
    let rules = TreeSitterRuleSet::compile_by_language(&[
        "id: rust\nlanguage: Rust\nrule: { pattern: $A.unwrap() }\n---\nid: ts\nlanguage: TypeScript\nrule: { pattern: alert($A) }",
        "id: disabled\nlanguage: Rust\nseverity: off\nrule: { pattern: $A.unwrap() }",
    ], &[]).unwrap();
    assert_eq!(rules.len(), 2);
    assert_eq!(
        Some(rules[0].language()),
        TreeSitterLanguage::from_name("rs")
    );
    assert_eq!(rules[0].scan("fn main(){ val.unwrap(); }").len(), 1);
    assert_eq!(rules[1].scan("alert(42);")[0].rule_id, "ts");
}

#[test]
fn go_test_only_back_edge_cannot_close_a_package_cycle() {
    let repo = Workspace::new(&[
        ("go.mod", "module example.com/root"),
        ("one/a.go", "package one\nimport \"example.com/root/two\""),
        ("two/b.go", "package two"),
        (
            "two/b_test.go",
            "package two_test\nimport \"example.com/root/one\"",
        ),
    ]);
    assert!(analyze_go_workspace(&repo.go()).is_empty());
}
