//! Workspace fixtures with backend-resolved imports and no parser or filesystem dependency.

use std::collections::BTreeSet;
use std::path::Path;

use super::*;
use ImportScope::{Deferred, TopLevel, TypeChecking};

fn module(shown: &str) -> ModuleGraphFacts {
    let path = Path::new(shown);
    let name = shown
        .trim_end_matches(".py")
        .trim_end_matches("/__init__")
        .replace('/', ".");
    ModuleGraphFacts {
        language: GraphLanguage::Python,
        shown: shown.into(),
        tracked: Some(shown.into()),
        file: Path::new("/work").join(path),
        module_name: Some(name),
        zone: classify_file_zone(path),
        loc: 20,
        statements: 3,
        doc: None,
        imports: vec![],
        exports: ExportSurface::default(),
        definitions: vec![],
        references: ModuleReferences::default(),
        forwards: vec![],
        entry_points: ModuleEntryPoints {
            is_init: shown.ends_with("__init__.py"),
            ..ModuleEntryPoints::default()
        },
        bindings: Bindings::Static,
        dotted_aliases: vec![],
        compat_reexport_import_lines: None,
        unread_init_candidates: vec![],
        suppress_orphan: false,
    }
}

fn edge(target: &str, line: usize, scope: ImportScope) -> ImportEdge {
    ImportEdge {
        target: Path::new("/work").join(target),
        name: None,
        bound: Path::new(target)
            .file_stem()
            .unwrap()
            .to_string_lossy()
            .into_owned(),
        line,
        scope,
    }
}

fn named(target: &str, name: &str, bound: &str, line: usize) -> ImportEdge {
    ImportEdge {
        name: Some(name.into()),
        bound: bound.into(),
        ..edge(target, line, TopLevel)
    }
}

fn exports(names: &[&str]) -> ExportSurface {
    ExportSurface {
        has_explicit_all: true,
        static_exports: Some(names.iter().map(|name| (*name).into()).collect()),
        is_facade: true,
    }
}

fn definition(name: &str, line: usize, references: &[&str]) -> SymbolDefinition {
    SymbolDefinition {
        name: name.into(),
        line,
        references: references.iter().map(|name| (*name).into()).collect(),
        ..SymbolDefinition::default()
    }
}

#[test]
fn tarjan_orders_both_members_and_components_despite_one_way_edges() {
    let edges = BTreeSet::from([(0, 2), (2, 1), (1, 0), (1, 4), (4, 3), (3, 4), (5, 5)]);
    assert_eq!(dependency_cycles(7, &edges), [vec![0, 1, 2], vec![3, 4]]);
    assert!(dependency_cycles(0, &BTreeSet::new()).is_empty());
}

#[test]
fn type_checking_and_deferred_imports_count_only_for_reachability() {
    let mut modules = [module("b.py"), module("a.py"), module("c.py")];
    modules[0].imports = vec![edge("a.py", 2, TypeChecking), edge("a.py", 3, Deferred)];
    modules[1].imports = vec![edge("b.py", 5, TopLevel), edge("c.py", 1, TopLevel)];
    modules[2].imports = vec![edge("c.py", 1, TopLevel), edge("external.py", 2, TopLevel)];
    let graph = ModuleImportGraph::new(&modules);
    assert!(graph.cycles().is_empty());
    assert!(graph.reaches(0, 2));
    assert!(!graph.reaches(2, 0));
    assert_eq!(graph.importer_indices(1), [0]);
    assert!(graph.imported_indices(2).is_empty());

    modules[0].imports.push(edge("a.py", 8, TopLevel));
    modules[0].imports.push(edge("a.py", 4, TopLevel));
    let graph = ModuleImportGraph::new(&modules);
    assert_eq!(graph.import_lines(0)[&1], 2);
    assert_eq!(graph.cycle_groups(), [vec![0, 1]]);
    assert_eq!(
        graph.cycles()[0].places,
        [FindingPlace::line("a.py", 5), FindingPlace::line("b.py", 4)]
    );
    modules[0].zone = Zone::Test;
    modules[1].zone = Zone::Generated;
    assert!(ModuleImportGraph::new(&modules).cycles().is_empty());
}

#[test]
fn package_cycle_has_deferred_and_type_only_witnesses_but_excludes_flat_cycles() {
    let mut modules = [
        "pkg/__init__.py",
        "pkg/a/__init__.py",
        "pkg/a/one.py",
        "pkg/b.py",
        "pkg/c.py",
        "pkg/d.py",
    ]
    .map(module);
    modules[2].imports.push(edge("pkg/b.py", 7, Deferred));
    modules[3]
        .imports
        .push(edge("pkg/a/one.py", 3, TypeChecking));
    modules[4].imports.push(edge("pkg/d.py", 3, Deferred));
    modules[5].imports.push(edge("pkg/c.py", 2, TypeChecking));
    let graph = ModuleImportGraph::new(&modules);
    assert!(graph.cycles().is_empty());
    let findings = graph.package_cycles();
    assert_eq!(findings.len(), 1);
    assert_eq!(
        findings[0].places,
        [
            FindingPlace::line("pkg/a/one.py", 7),
            FindingPlace::line("pkg/b.py", 3)
        ]
    );
    assert_eq!(
        findings[0].evidence,
        "Packages pkg.a, pkg.b import one another in a circle, counting imports inside functions and TYPE_CHECKING blocks, so none of them can change alone: pkg/a/one.py:7 imports pkg.b, pkg/b.py:3 imports pkg.a."
    );
}

#[test]
fn bypass_reports_the_deepest_facade_exporting_the_entire_statement() {
    let mut modules = [
        "client/main.py",
        "lib/__init__.py",
        "lib/sub/__init__.py",
        "lib/sub/api.py",
        "lib/sub/_impl.py",
    ]
    .map(module);
    modules[1].exports = exports(&["A", "B"]);
    modules[2].exports = exports(&["A", "B"]);
    modules[0].imports = vec![
        named("lib/sub/api.py", "A", "A", 2),
        named("lib/sub/api.py", "B", "alt", 2),
        named("lib/sub/api.py", "Hidden", "Hidden", 4),
        edge("lib/sub/api.py", 5, TopLevel),
        edge("lib/sub/_impl.py", 6, TopLevel),
    ];
    let findings = ModuleImportGraph::new(&modules).bypassed_package_facades();
    assert_eq!(findings.len(), 3);
    assert_eq!(findings[0].symbol.as_deref(), Some("lib.sub"));
    assert_eq!(
        findings[0].evidence,
        "client imports A, B from lib.sub.api, past the lib.sub facade that exports it."
    );
    assert_eq!(findings[1].symbol, None);
    assert_eq!(
        findings[2].evidence,
        "client imports module lib.sub.api past the lib facade, which does not export it."
    );
    modules[2].exports = exports(&["api"]);
    assert!(
        ModuleImportGraph::new(&modules)
            .bypassed_package_facades()
            .is_empty()
    );
}

#[test]
fn both_forwarder_directions_require_two_public_names() {
    let mut api = module("api.py");
    api.forwards = [
        ForwarderDirection::MethodToFunction,
        ForwarderDirection::FunctionToMethod,
    ]
    .map(|direction| ForwarderFact {
        direction,
        class_name: "Api".into(),
        method: "run".into(),
        function: "execute".into(),
        line: 12,
    })
    .into();
    let found = ModuleImportGraph::new(std::slice::from_ref(&api)).dual_surface_forwarders();
    assert_eq!(found[0].symbol.as_deref(), Some("Api.run"));
    assert_eq!(found[1].symbol.as_deref(), Some("execute"));
    api.exports = exports(&["Api"]);
    assert!(
        ModuleImportGraph::new(&[api])
            .dual_surface_forwarders()
            .is_empty()
    );
}

#[test]
fn a_new_module_is_live_as_soon_as_an_import_or_entry_point_reaches_it() {
    let mut modules = [module("root.py"), module("pkg/cli.py")];
    modules[0].entry_points.has_main_guard = true;
    modules[1].tracked = None;
    modules[1].definitions.push(definition("start", 1, &[]));
    let mut entry = EntryPoints::default();
    let before = analyze_modules(&modules, &entry);
    assert_eq!(
        before.iter().map(|f| f.kind).collect::<Vec<_>>(),
        [FindingKind::OrphanedModule, FindingKind::Unreferenced]
    );
    entry.collect_pyproject("[project.scripts]\nlaunch = 'pkg.cli:start'");
    assert!(analyze_modules(&modules, &entry).is_empty());
    modules[0].imports.push(edge("pkg/cli.py", 3, Deferred));
    let map = build_map_snapshot(&modules, &EntryPoints::default());
    assert!(map.orphaned.is_empty());
    assert_eq!(map.single_use, ["pkg/cli.py"]);
    assert_eq!(map.files[0].importers, ["root.py"]);
    assert_eq!(map.files[1].imports, ["pkg/cli.py"]);
    assert!(map.files[1].run);
    modules.reverse();
    assert_eq!(map, build_map_snapshot(&modules, &EntryPoints::default()));
    assert!(build_map_snapshot(&modules, &entry).single_use.is_empty());
}

#[test]
fn dynamic_references_must_come_from_other_modules() {
    let mut modules = [module("loader.py"), module("pkg/plugin.py")];
    modules[0].entry_points.is_root = true;
    modules[1]
        .references
        .quoted_modules
        .insert("pkg.plugin".into());
    let entry = EntryPoints::default();
    assert_eq!(
        build_map_snapshot(&modules, &entry).orphaned,
        ["pkg/plugin.py"]
    );
    modules[0].references.quoted.insert("plugin".into());
    modules[0].references.mentions.insert("importlib".into(), 1);
    assert!(build_map_snapshot(&modules, &entry).orphaned.is_empty());
    modules[0].references = modules[1].references.clone();
    assert!(build_map_snapshot(&modules, &entry).orphaned.is_empty());
}

#[test]
fn map_cycles_are_sorted_and_module_size_limits_are_inclusive() {
    let mut modules = [module("z.py"), module("a.py")];
    modules[0].imports.push(edge("a.py", 1, TopLevel));
    modules[1].imports.push(edge("z.py", 3, TopLevel));
    modules[0].loc = 280;
    let entry = EntryPoints::default();
    let map = build_map_snapshot(&modules, &entry);
    assert_eq!(map.cycles, [vec!["a.py", "z.py"]]);
    assert_eq!(map.single_use, ["a.py", "z.py"]);
    modules[0].loc += 1;
    assert!(
        ModuleImportGraph::new(&modules)
            .single_use(&entry)
            .is_empty()
    );
}

#[test]
fn generic_findings_use_file_locations_and_respect_external_declarations() {
    let mut modules = [module("z.rs"), module("a.rs"), module("new.rs")];
    for item in &mut modules {
        item.language = GraphLanguage::Rust;
    }
    modules[0].imports.push(edge("a.rs", 1, TopLevel));
    modules[1].imports.push(edge("z.rs", 1, TopLevel));
    modules[2].loc = 2;
    let cycles = generic_cycle_findings(&modules, "Rust");
    assert_eq!(
        cycles[0].places,
        [FindingPlace::file("a.rs"), FindingPlace::file("z.rs")]
    );
    assert_eq!(
        cycles[0].evidence,
        "Rust modules form a dependency cycle: a.rs, z.rs."
    );
    assert_eq!(
        generic_orphan_findings(&modules, "Rust")[0].places,
        [FindingPlace::file("new.rs")]
    );
    modules[2].suppress_orphan = true;
    assert!(generic_orphan_findings(&modules, "Rust").is_empty());
    assert_eq!(
        GraphLanguage::JavaScript.label(),
        GraphLanguage::TypeScript.label()
    );
}

#[test]
fn recursive_dead_groups_remain_dead_while_test_and_production_roots_propagate() {
    let mut modules = [
        module("api.py"),
        module("tests/test_api.py"),
        module("user.py"),
    ];
    modules[0].definitions = vec![
        definition("first", 1, &["second"]),
        definition("second", 2, &["first"]),
        definition("alone", 3, &["alone"]),
        definition("main", 4, &["middle"]),
        definition("middle", 5, &["leaf"]),
        definition("leaf", 6, &[]),
        definition("tested", 7, &["from_test"]),
        definition("from_test", 8, &[]),
        definition("public", 9, &["impl"]),
        definition("impl", 10, &[]),
        definition("quoted", 11, &[]),
    ];
    for name in ["first", "second", "alone"] {
        modules[0].references.mentions.insert(name.into(), 2);
    }
    modules[1].references.mentions.insert("tested".into(), 1);
    modules[1].references.quoted.insert("quoted".into());
    modules[2].references.mentions.insert("public".into(), 1);
    let entry = EntryPoints::default();
    let found = ProjectSymbolIndex::new(&modules).unreferenced(&entry);
    assert_eq!(
        found.iter().map(|f| f.places[0].line).collect::<Vec<_>>(),
        [Some(1), Some(2), Some(3)]
    );
    modules[0]
        .references
        .top_level_mentions
        .insert("first".into());
    modules[0].definitions[2].decorated = true;
    assert!(
        ProjectSymbolIndex::new(&modules)
            .unreferenced(&entry)
            .is_empty()
    );
}

#[test]
fn wrappers_and_local_helpers_preserve_the_call_and_enclosing_statement_lines() {
    let mut modules = [module("api.py"), module("user.py")];
    modules[0].definitions = vec![
        SymbolDefinition {
            thin_wrapper_callee: Some("convert".into()),
            body_statements: Some(1),
            ..definition("wrap", 1, &[])
        },
        SymbolDefinition {
            body_statements: Some(5),
            ..definition("_helper", 4, &[])
        },
    ];
    let refs = &mut modules[0].references;
    refs.function_names = vec!["wrap".into(), "_helper".into()];
    refs.mentions = [("wrap".into(), 1), ("_helper".into(), 2)].into();
    refs.calls.push(SymbolCall {
        name: "_helper".into(),
        line: 20,
        statement_line: 19,
    });
    let refs = &mut modules[1].references;
    refs.mentions.insert("wrap".into(), 2);
    refs.import_mentions.insert("wrap".into(), 1);
    refs.calls.push(SymbolCall {
        name: "wrap".into(),
        line: 7,
        statement_line: 6,
    });
    let mut entry = EntryPoints::default();
    let project = ProjectSymbolIndex::new(&modules);
    assert_eq!(
        project.single_use_wrappers(&entry)[0].places,
        [
            FindingPlace::line("api.py", 1),
            FindingPlace::line("user.py", 7)
        ]
    );
    assert_eq!(
        project.single_use_helpers(&entry)[0].places,
        [
            FindingPlace::line("api.py", 19),
            FindingPlace::line("api.py", 4)
        ]
    );
    entry.name_outside("wrap(x)");
    assert!(project.single_use_wrappers(&entry).is_empty());
    modules[0].exports.has_explicit_all = true;
    assert!(
        ProjectSymbolIndex::new(&modules)
            .single_use_helpers(&entry)
            .is_empty()
    );
}

#[test]
fn private_reexport_keeps_aliases_and_rejects_cycles_or_ambiguous_origins() {
    let mut modules = [
        "lib/__init__.py",
        "lib/_impl.py",
        "client/api.py",
        "lib/_bridge.py",
    ]
    .map(module);
    modules[0].exports = exports(&["Public"]);
    modules[0].references.mentions.insert("Public".into(), 1);
    modules[0]
        .imports
        .push(named("lib/_bridge.py", "Forward", "Public", 1));
    modules[3].references.mentions.insert("Forward".into(), 1);
    modules[3]
        .imports
        .push(named("lib/_impl.py", "Thing", "Forward", 2));
    modules[2]
        .imports
        .push(named("lib/_impl.py", "Thing", "Local", 5));
    let found = ModuleImportGraph::new(&modules).private_import_reexports();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].places, [FindingPlace::line("client/api.py", 5)]);
    assert_eq!(
        found[0].evidence,
        "`Thing` is publicly re-exported as `from lib import Public`."
    );
    let promotions: Vec<Promotion> =
        serde_json::from_str(found[0].symbol.as_deref().unwrap()).unwrap();
    assert_eq!(
        promotions,
        [Promotion {
            name: "Thing".into(),
            bound: "Local".into(),
            package: "lib".into(),
            public: "Public".into()
        }]
    );
    modules[3].references.mentions.insert("Forward".into(), 2);
    assert!(
        ModuleImportGraph::new(&modules)
            .private_import_reexports()
            .is_empty()
    );
    modules[3].references.mentions.insert("Forward".into(), 1);
    modules[1].imports.push(edge("client/api.py", 8, Deferred));
    assert!(
        ModuleImportGraph::new(&modules)
            .private_import_reexports()
            .is_empty()
    );
}

#[test]
fn sibling_import_and_dotted_alias_require_surveyed_bindings() {
    let mut modules = [module("pkg/api.py"), module("pkg/util.py")];
    modules[0].imports = vec![
        named("pkg/util.py", "_private", "p", 1),
        named("pkg/util.py", "__all__", "a", 1),
        edge("pkg/util.py", 2, TopLevel),
    ];
    modules[0].dotted_aliases.push(DottedAliasFact {
        left: "alias".into(),
        module_binding: "util".into(),
        attr: "value".into(),
        line: 3,
    });
    let graph = ModuleImportGraph::new(&modules);
    let found = graph.intra_package_private_imports();
    assert_eq!(found[0].symbol.as_deref(), Some("_private"));
    assert!(!found[0].evidence.contains("__all__"));
    assert!(graph.dotted_symbol_aliases().is_empty());
    modules[1].definitions.push(definition("value", 1, &[]));
    let found = ModuleImportGraph::new(&modules).dotted_symbol_aliases();
    assert_eq!(found[0].symbol.as_deref(), Some("alias"));
    assert_eq!(found[0].places, [FindingPlace::line("pkg/api.py", 3)]);
}

#[test]
fn compatibility_module_requires_all_reexports_to_resolve_statically() {
    let mut modules = [module("old.py"), module("new.py")];
    modules[0].compat_reexport_import_lines = Some(vec![2, 3]);
    modules[0].imports = vec![named("new.py", "A", "A", 2), named("other.py", "B", "B", 3)];
    let mut entry = EntryPoints::default();
    assert!(
        ModuleImportGraph::new(&modules)
            .reexport_compat_modules(&entry)
            .is_empty()
    );
    modules[0].imports[1].target = modules[1].file.clone();
    assert_eq!(
        ModuleImportGraph::new(&modules).reexport_compat_modules(&entry)[0].places,
        [FindingPlace::line("old.py", 1)]
    );
    entry.name_outside("old");
    assert!(
        ModuleImportGraph::new(&modules)
            .reexport_compat_modules(&entry)
            .is_empty()
    );
    modules[0].bindings = Bindings::Dynamic;
    assert!(
        ModuleImportGraph::new(&modules)
            .reexport_compat_modules(&EntryPoints::default())
            .is_empty()
    );
}

#[test]
fn collisions_are_per_module_and_exclude_conventions_and_overloads() {
    let mut modules = ["z.py", "a.py", "alembic/migrate.py", "tests/test_api.py"].map(module);
    for m in &mut modules {
        m.definitions = vec![
            definition("Widget", 1, &[]),
            definition("Widget", 2, &[]),
            definition("app", 3, &[]),
            definition("_helper", 4, &[]),
            SymbolDefinition {
                route_or_overload_decorated: true,
                ..definition("handle", 5, &[])
            },
        ];
    }
    let found = ProjectSymbolIndex::new(&modules).colliding_exports();
    assert_eq!(found.len(), 1);
    assert_eq!(
        found[0].places,
        [FindingPlace::line("a.py", 1), FindingPlace::line("z.py", 1)]
    );
    assert_eq!(found[0].symbol.as_deref(), Some("Widget"));
}

#[test]
fn attribute_reads_across_a_hierarchy_and_outside_the_class_clear_init_findings() {
    let mut modules = [module("base.py"), module("derived.py")];
    for attr in ["used", "other", "missing", "documented", "quoted"] {
        modules[0].unread_init_candidates.push(UnreadInitFact {
            class_name: "Root".into(),
            param: attr.into(),
            attr: attr.into(),
            line: 4,
        });
    }
    let refs = &mut modules[1].references;
    refs.class_bases = vec![
        ("Child".into(), vec!["Root".into()]),
        ("Leaf".into(), vec!["Child".into()]),
    ];
    refs.class_self_reads
        .insert("Leaf".into(), ["used".into()].into());
    refs.class_self_reads
        .insert("Unrelated".into(), ["missing".into()].into());
    refs.external_attr_reads.insert("other".into());
    refs.quoted.insert("quoted".into());
    let mut entry = EntryPoints::default();
    entry.name_outside("documented");
    let found = ProjectSymbolIndex::new(&modules).unread_init_params(&entry);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].symbol.as_deref(), Some("missing"));
}

#[test]
fn zones_recognize_tests_and_prioritize_vendored_or_generated_sources() {
    for (path, zone) in [
        ("pkg/src.py", Zone::Production),
        ("fixtures/tool.py", Zone::Test),
        ("tests/vendor/a.py", Zone::Vendor),
        ("manage.py", Zone::Config),
        ("tools/a.py", Zone::Script),
        ("tests/data_pb2.py", Zone::Generated),
    ] {
        assert_eq!(classify_file_zone(Path::new(path)), zone);
    }
    for path in ["test_a.py", "a_test.py", "tests/helper.py", "conftest.py"] {
        assert!(is_test_path(Path::new(path)));
    }
    assert!(is_generated_content(
        Path::new("x.go"),
        "Code generated by gen"
    ));
    assert!(!is_generated_content(
        Path::new("x.go"),
        &format!("{}DO NOT EDIT", "\n".repeat(20))
    ));
    assert!(is_generated_content(Path::new("types.generated.ts"), ""));
    assert!(is_minified_js(Path::new("bundle.min.mjs"), ""));
    let large = "x".repeat(8192);
    assert!(is_minified_js(Path::new("app.ts"), &large));
    assert!(!is_minified_js(Path::new("app.py"), &large));
    assert!(names_code_from_outside(Path::new("Dockerfile")));
    assert!(names_code_from_outside(Path::new("docs/usage.ipynb")));
    assert!(!names_code_from_outside(Path::new("assets/image.png")));
}

#[test]
fn workspace_metadata_merges_script_groups_tools_and_external_texts() {
    let mut entry = EntryPoints::registered_for(
        ["member/pkg/app.py", "member/pkg/task.py"].into_iter(),
        |path| {
            match path {
        "pyproject.toml" => Some("[project.gui-scripts]\ngui = 'pkg.gui:open'\n[project.entry-points.plugins]\np = 'pkg.plugins:Factory.create'".into()),
        "member/pyproject.toml" => Some("[tool.poetry.scripts]\ncmd = 'pkg.cli:start'\n[tool.runner]\nmodule = 'pkg.runner'\nhooks = ['pkg.hooks:before']".into()),
        "member/pkg/setup.cfg" => Some("[options.entry_points]\nconsole_scripts =\n  app = pkg.app:run [extra]\n[other]\nignored = bad:wrong".into()),
        _ => None,
    }
        },
    );
    entry.collect_pyproject("invalid [");
    entry.name_outside_batch(&[
        "pkg.task:dispatch",
        "example()",
        ".pkg.misc.",
        "123not",
        "é:",
        "other_name",
    ]);
    for (module, callable) in [
        ("pkg.gui", "open"),
        ("pkg.plugins", "Factory"),
        ("pkg.cli", "start"),
        ("pkg.hooks", "before"),
        ("pkg.app", "run"),
        ("pkg.task", "dispatch"),
    ] {
        assert!(entry.is_callable(module, callable), "{module}");
    }
    assert!(!entry.is_callable("bad", "wrong"));
    assert!(entry.is_module_referenced_outside(Some("pkg.runner"), None));
    assert!(entry.is_module_referenced_outside(Some("pkg.misc"), None));
    assert!(entry.is_named_outside("other_name"));
    assert!(entry.is_named_outside("example"));
    assert!(!entry.is_named_outside("123not"));
}

#[test]
fn facts_round_trip_without_a_language_parser() {
    let mut item = module("sample.py");
    item.imports.push(edge("api.py", 3, TypeChecking));
    item.definitions.push(definition("foo", 4, &["bar"]));
    let encoded = serde_json::to_string(&item).unwrap();
    assert_eq!(
        serde_json::from_str::<ModuleGraphFacts>(&encoded).unwrap(),
        item
    );
    assert_eq!(
        FindingKind::DottedSymbolAlias.rule_id().to_string(),
        "untangle/dotted-symbol-alias"
    );
}

#[test]
fn javascript_and_typescript_share_cycles_and_respect_entry_points() {
    let mut modules = [module("app.js"), module("view.ts")];
    modules[0].language = GraphLanguage::JavaScript;
    modules[1].language = GraphLanguage::TypeScript;
    modules[0].entry_points.is_entrypoint = true;
    modules[0].imports.push(edge("view.ts", 1, TopLevel));
    let entry = EntryPoints::default();
    let found = analyze_modules(&modules, &entry);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].kind, FindingKind::SingleUseModule);
    modules[1].exports.is_facade = true;
    modules[1].imports.push(edge("app.js", 1, TopLevel));
    let found = analyze_modules(&modules, &entry);
    assert_eq!(found.len(), 1);
    assert_eq!(
        found[0].evidence,
        "JavaScript or TypeScript modules form a dependency cycle: app.js, view.ts."
    );
}

#[test]
fn go_package_facts_use_import_paths_for_evidence_and_files_for_locations() {
    let mut modules = [module("main.go"), module("internal/lib/lib.go")];
    modules[0].language = GraphLanguage::Go;
    modules[1].language = GraphLanguage::Go;
    modules[0].module_name = Some("example".into());
    modules[1].module_name = Some("example/internal/lib".into());
    modules[0].entry_points.is_root = true;
    let entry = EntryPoints::default();
    let orphan = analyze_modules(&modules, &entry);
    assert_eq!(
        orphan[0].evidence,
        "No surveyed Go file imports internal package `example/internal/lib` (20 lines)."
    );
    modules[0]
        .imports
        .push(edge("internal/lib/lib.go", 2, TopLevel));
    let found = analyze_modules(&modules, &entry);
    assert_eq!(
        found[0].places,
        [
            FindingPlace::file("internal/lib/lib.go"),
            FindingPlace::file("main.go")
        ]
    );
    assert!(
        found[0]
            .evidence
            .starts_with("Only package `example` imports internal package `example/internal/lib`")
    );
}
