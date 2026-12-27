//! Regression tests for single-file rename scoping (S3-03), same-offset byte edits and
//! untangle batching (S2-03), `__all__` string prefix preservation (S2-02), and PEP 508
//! requirement normalization (S2-12).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;

use serde_json::json;

use super::plan::{AnswerBundle, PlanAnswer, PlanItem};
use super::plan_apply::{
    apply_add_project_dependency, apply_plan_in_memory, apply_remove_project_dependency,
};
use crate::category::RuleCategory;
use crate::fix_safety::Applicability;
use crate::fix_spec::FixPlanSpec;
use crate::report::{Issue, Position, RelatedLocation};
use crate::rule_id::RuleId;
use crate::service::Session;
use crate::severity::Severity;
use crate::source::File;
use xpd_project::codemod::files::{ByteEdit, apply_byte_edits};
use xpd_project::codemod::python_workspace::ParsedPythonFile;
use xpd_project::codemod::python_workspace::plan_with_index;
use xpd_project::codemod::single_file_rename::apply_rename_symbol;
use xpd_project::codemod::symbol_rename::plan_workspace_rename_symbol;
use xpd_project::codemod::untangle_fixes::{PlanIssue, UntangleMutation, plan_untangle_mutations};
use xpd_python::SynKind;

fn rename_answer(new_name: &str) -> PlanAnswer {
    let mut params = BTreeMap::new();
    params.insert("new_name".to_owned(), json!(new_name));
    PlanAnswer {
        plan_id: "test-plan".to_owned(),
        file_sha256: None,
        params,
    }
}

fn find_ident_range(src: &str, needle: &str, nth: usize) -> std::ops::Range<usize> {
    let tree = ParsedPythonFile::parse(src);
    tree.root()
        .dfs()
        .filter(|n| n.kind() == SynKind::Identifier && n.text() == needle)
        .nth(nth)
        .expect("identifier occurrence")
        .range()
}

fn apply_single_rename(
    src: &str,
    range: &std::ops::Range<usize>,
    new_name: &str,
) -> anyhow::Result<String> {
    let answer = rename_answer(new_name);
    let file = File {
        path: std::path::Path::new("src/model.py"),
        disk: None,
    };
    let item = PlanItem {
        plan_id: answer.plan_id.clone(),
        kind: FixPlanSpec::RenameSymbol.kind().as_str(),
        rule: "python/reference-surname".to_owned(),
        file: file.path.to_path_buf(),
        file_sha256: String::new(),
        line: 1,
        column: 1,
        range: range.clone(),
        message: String::new(),
        holes: Vec::new(),
        evidence: serde_json::Value::Null,
        candidates: Vec::new(),
    };
    apply_plan_in_memory(&FixPlanSpec::RenameSymbol, file, src, &item, &answer)
}

#[test]
fn s3_03_keyword_parameter_rename_fails_safely() {
    let src = "\"\"\"References\n----------\n- Boiteux (1960), *Peak-Load Pricing*.\n\"\"\"\ndef f(boiteux_price):\n    return boiteux_price\n\nprint(f(boiteux_price=1))\n";
    let range = find_ident_range(src, "boiteux_price", 0);
    let err = apply_single_rename(src, &range, "price")
        .expect_err("keyword-addressable parameter rename must refuse safely");
    assert!(
        err.to_string().contains("keyword"),
        "unexpected error: {err:#}"
    );

    let kw_only = "def f(*, boiteux_price=1):\n    return boiteux_price\n";
    let kw_range = find_ident_range(kw_only, "boiteux_price", 0);
    assert!(apply_single_rename(kw_only, &kw_range, "price").is_err());

    let lam = "fn = lambda boiteux_price: boiteux_price + 1\n";
    let lam_range = find_ident_range(lam, "boiteux_price", 0);
    assert!(apply_single_rename(lam, &lam_range, "price").is_err());

    let dir = tempfile::tempdir().expect("tempdir");
    let root = fs::canonicalize(dir.path()).expect("canonical root");
    fs::write(
        root.join("pyproject.toml"),
        "[project]\nname = \"demo\"\nversion = \"1\"\n[tool.xpd.references]\nname-paths = [\"src\"]\nsurname-reference-paths = [\"src\"]\n",
    )
    .expect("write pyproject");
    fs::create_dir_all(root.join("src")).expect("create src");
    let model = root.join("src/model.py");
    fs::write(&model, src).expect("write model.py");
    let session = Session::with_rules(root, None, vec!["python/source-derived-name".to_owned()]);
    let paths = vec![PathBuf::from("src/model.py")];
    let planned = session.plan(&paths).expect("plan");
    assert_eq!(planned.plans.len(), 1);
    let plan = &planned.plans[0];
    let mut params = BTreeMap::new();
    params.insert("new_name".to_owned(), json!("price"));
    let bundle = AnswerBundle {
        answers: vec![PlanAnswer {
            plan_id: plan.plan_id.clone(),
            file_sha256: Some(plan.file_sha256.clone()),
            params,
        }],
    };
    assert!(session.apply_plan(&paths, &bundle).is_err());
    assert_eq!(
        fs::read_to_string(&model).expect("read model.py"),
        src,
        "refused rename must leave src/model.py unchanged"
    );
}

#[test]
fn s3_03_method_class_attr_and_module_var_fail_safely() {
    let method = "class Model:\n    def boiteux_price(self):\n        return 1\n\n    def run(self):\n        return self.boiteux_price()\n";
    let method_range = find_ident_range(method, "boiteux_price", 0);
    assert!(apply_single_rename(method, &method_range, "price").is_err());

    let decorated_method =
        "class Model:\n    @staticmethod\n    def boiteux_price():\n        return 1\n";
    let dec_range = find_ident_range(decorated_method, "boiteux_price", 0);
    assert!(apply_single_rename(decorated_method, &dec_range, "price").is_err());

    let class_attr = "class Model:\n    boiteux_price = 1\n    def run(self):\n        return self.boiteux_price\n";
    let attr_range = find_ident_range(class_attr, "boiteux_price", 0);
    assert!(apply_single_rename(class_attr, &attr_range, "price").is_err());

    let module_var = "boiteux_price = 1\n\ndef run():\n    return boiteux_price\n";
    let mod_range = find_ident_range(module_var, "boiteux_price", 0);
    assert!(apply_single_rename(module_var, &mod_range, "price").is_err());
}

#[test]
fn s3_03_local_rename_respects_scope_shadowing_and_positional_only_params() {
    let src = "boiteux_price = 99\n\ndef compute(x):\n    boiteux_price = x * 2\n    def inner(a=boiteux_price):\n        boiteux_price = 10\n        return a + boiteux_price\n    def closure():\n        return boiteux_price + 1\n    return inner() + closure() + helper(boiteux_price=boiteux_price)\n\ndef other():\n    boiteux_price = 5\n    return boiteux_price\n";
    let range = find_ident_range(src, "boiteux_price", 1);
    let after = apply_single_rename(src, &range, "price").expect("local rename succeeds");
    assert!(after.starts_with("boiteux_price = 99\n"), "{after}");
    assert!(after.contains("    price = x * 2\n"), "{after}");
    assert!(after.contains("    def inner(a=price):\n"), "{after}");
    assert!(after.contains("        boiteux_price = 10\n"), "{after}");
    assert!(
        after.contains("        return a + boiteux_price\n"),
        "{after}"
    );
    assert!(after.contains("        return price + 1\n"), "{after}");
    assert!(after.contains("helper(boiteux_price=price)"), "{after}");
    assert!(
        after.contains("def other():\n    boiteux_price = 5\n    return boiteux_price\n"),
        "{after}"
    );

    let pos_only = "boiteux_price = 0\ndef f(boiteux_price, /):\n    return boiteux_price + 1\n";
    let pos_range = find_ident_range(pos_only, "boiteux_price", 1);
    let pos_after = apply_single_rename(pos_only, &pos_range, "price")
        .expect("positional-only rename succeeds");
    assert_eq!(
        pos_after,
        "boiteux_price = 0\ndef f(price, /):\n    return price + 1\n"
    );

    let comp = "def f(boiteux_x):\n    return [boiteux_x * 2 for boiteux_x in boiteux_x]\n";
    let comp_range = find_ident_range(comp, "boiteux_x", 2);
    let comp_after =
        apply_single_rename(comp, &comp_range, "item").expect("comprehension rename succeeds");
    assert_eq!(
        comp_after,
        "def f(boiteux_x):\n    return [item * 2 for item in boiteux_x]\n"
    );
}

#[test]
fn s3_03_local_collisions_and_capture_fail_safely() {
    let same_scope = "def f(price):\n    boiteux_price = 1\n    return boiteux_price + price\n";
    let r = find_ident_range(same_scope, "boiteux_price", 0);
    assert!(apply_single_rename(same_scope, &r, "price").is_err());

    let inner_capture = "def f():\n    boiteux_price = 1\n    def inner():\n        price = 2\n        return boiteux_price + price\n    return inner()\n";
    let r = find_ident_range(inner_capture, "boiteux_price", 0);
    assert!(apply_single_rename(inner_capture, &r, "price").is_err());

    let outer_read_capture = "price = 100\ndef f():\n    boiteux_price = 1\n    def inner():\n        return price\n    return boiteux_price + inner()\n";
    let r = find_ident_range(outer_read_capture, "boiteux_price", 0);
    assert!(apply_single_rename(outer_read_capture, &r, "price").is_err());

    let nonlocal_case = "def f():\n    boiteux_price = 1\n    def inner():\n        nonlocal boiteux_price\n        boiteux_price = 2\n    inner()\n    return boiteux_price\n";
    let r = find_ident_range(nonlocal_case, "boiteux_price", 0);
    assert!(apply_single_rename(nonlocal_case, &r, "price").is_err());

    let tree = ParsedPythonFile::parse(
        "def f():\n    boiteux_price = 1\n    return eval('boiteux_price')\n",
    );
    let node = tree
        .root()
        .dfs()
        .find(|n| n.kind() == SynKind::Identifier && n.text() == "boiteux_price")
        .expect("target node");
    assert!(apply_rename_symbol(tree.root(), &node.range(), "price").is_err());
}

#[test]
fn s2_03_apply_byte_edits_preserves_distinct_same_offset_insertions() {
    let src = "x = a() + b()\n";
    let edits = vec![
        ByteEdit {
            start: 0,
            end: 0,
            replacement: "from pkg._a import a\n".to_owned(),
        },
        ByteEdit {
            start: 0,
            end: 0,
            replacement: "from pkg._b import b\n".to_owned(),
        },
        ByteEdit {
            start: 0,
            end: 0,
            replacement: "from pkg._a import a\n".to_owned(),
        },
        ByteEdit {
            start: 4,
            end: 7,
            replacement: "alpha()".to_owned(),
        },
    ];
    let after = apply_byte_edits(src, &edits);
    assert_eq!(
        after,
        "from pkg._a import a\nfrom pkg._b import b\nx = alpha() + b()\n"
    );

    let mixed = apply_byte_edits(
        "hello",
        &[
            ByteEdit {
                start: 0,
                end: 0,
                replacement: "pre:".to_owned(),
            },
            ByteEdit {
                start: 0,
                end: 5,
                replacement: "body".to_owned(),
            },
        ],
    );
    assert_eq!(mixed, "pre:body");
}

#[test]
fn s2_03_two_inline_helpers_in_one_file_both_imports_survive() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = fs::canonicalize(dir.path()).expect("canonical root");
    fs::create_dir_all(root.join("pkg")).expect("create pkg");
    fs::write(root.join("pkg/__init__.py"), "").expect("write __init__");
    let helper_src = "import numpy as np\n\ndef is_int_scalar(value):\n    return isinstance(value, (int, np.integer)) and not isinstance(value, bool)\n\ndef is_float_scalar(value):\n    return isinstance(value, (float, np.floating)) and not isinstance(value, bool)\n";
    let user_src = "import numpy as np\n\ndef check_both(a, b):\n    ok_a = isinstance(a, (int, np.integer)) and not isinstance(a, bool)\n    ok_b = isinstance(b, (float, np.floating)) and not isinstance(b, bool)\n    return ok_a and ok_b\n";
    let helper_abs = root.join("pkg/_helpers.py");
    let user_abs = root.join("pkg/user.py");
    fs::write(&helper_abs, helper_src).expect("write helpers");
    fs::write(&user_abs, user_src).expect("write user");

    let mut sources = BTreeMap::new();
    sources.insert(root.join("pkg/__init__.py"), ParsedPythonFile::parse(""));
    sources.insert(helper_abs, ParsedPythonFile::parse(helper_src));
    sources.insert(user_abs.clone(), ParsedPythonFile::parse(user_src));
    let selected = BTreeSet::from([user_abs.clone()]);

    let make_issues = |line_a: usize, line_b: usize| {
        vec![
            Issue {
                id: RuleId::qualified("untangle", "inline-project-helper"),
                category: RuleCategory::Bundled,
                file: PathBuf::from("pkg/user.py"),
                position: Some(Position {
                    line: line_a,
                    column: 1,
                }),
                primary_span: None,
                severity: Severity::Warning,
                message: "inline is_int_scalar".to_owned(),
                fix: Some(Applicability::Unsafe),
                fix_plan: None,
                help: None,
                symbol: Some("is_int_scalar".to_owned()),
                related: vec![RelatedLocation {
                    file: PathBuf::from("pkg/_helpers.py"),
                    position: None,
                    message: "helper".to_owned(),
                }],
            },
            Issue {
                id: RuleId::qualified("untangle", "inline-project-helper"),
                category: RuleCategory::Bundled,
                file: PathBuf::from("pkg/user.py"),
                position: Some(Position {
                    line: line_b,
                    column: 1,
                }),
                primary_span: None,
                severity: Severity::Warning,
                message: "inline is_float_scalar".to_owned(),
                fix: Some(Applicability::Unsafe),
                fix_plan: None,
                help: None,
                symbol: Some("is_float_scalar".to_owned()),
                related: vec![RelatedLocation {
                    file: PathBuf::from("pkg/_helpers.py"),
                    position: None,
                    message: "helper".to_owned(),
                }],
            },
        ]
    };

    let issues1 = make_issues(4, 5);
    let pass1 = plan_untangle_mutations(
        &root,
        &sources,
        &selected,
        &issues1.iter().map(PlanIssue::from).collect::<Vec<_>>(),
        Applicability::Unsafe,
    );
    assert_eq!(pass1.len(), 1);
    let UntangleMutation::Edit { edits, .. } = &pass1[0].mutations[0] else {
        panic!("expected edit mutation");
    };
    let after1 = apply_byte_edits(user_src, edits);
    assert!(
        after1.contains("from pkg._helpers import is_int_scalar\n")
            && after1.contains("is_int_scalar(a)"),
        "{after1}"
    );
    assert!(
        !after1.contains("is_float_scalar(b)")
            || after1.contains("from pkg._helpers import is_float_scalar\n"),
        "must never rewrite a call without its import:\n{after1}"
    );

    sources.insert(user_abs, ParsedPythonFile::parse(&after1));
    let issues2 = make_issues(5, 6);
    let pass2 = plan_untangle_mutations(
        &root,
        &sources,
        &selected,
        &issues2.iter().map(PlanIssue::from).collect::<Vec<_>>(),
        Applicability::Unsafe,
    );
    let after2 = if pass2.is_empty() {
        after1
    } else {
        let UntangleMutation::Edit { edits, .. } = &pass2[0].mutations[0] else {
            panic!("expected edit mutation");
        };
        apply_byte_edits(&after1, edits)
    };
    assert!(
        after2.contains("from pkg._helpers import is_int_scalar\n")
            && after2.contains("from pkg._helpers import is_float_scalar\n")
            && after2.contains("is_int_scalar(a)")
            && after2.contains("is_float_scalar(b)"),
        "both imports and both calls must survive:\n{after2}"
    );
}

#[test]
fn s2_02_dunder_all_prefixed_single_char_strings_preserve_prefix() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = fs::canonicalize(dir.path()).expect("canonical root");
    let mod_path = root.join("mod.py");
    let src = "__all__ = [r\"r\"]\n\ndef r():\n    return 1\n";
    fs::write(&mod_path, src).expect("write mod.py");

    let tree = ParsedPythonFile::parse(src);
    let def_node = tree
        .root()
        .children()
        .find(|n| n.kind() == SynKind::FunctionDefinition)
        .expect("def r");

    let edits_x = plan_workspace_rename_symbol(&root, &mod_path, &def_node.range(), "x")
        .expect("rename r -> x succeeds");
    let after_x = apply_byte_edits(src, &edits_x[&mod_path]);
    assert_eq!(after_x, "__all__ = [r\"x\"]\n\ndef x():\n    return 1\n");

    let edits_b = plan_workspace_rename_symbol(&root, &mod_path, &def_node.range(), "b")
        .expect("rename r -> b succeeds");
    let after_b = apply_byte_edits(src, &edits_b[&mod_path]);
    assert_eq!(after_b, "__all__ = [r\"b\"]\n\ndef b():\n    return 1\n");

    let alias_src =
        "from other import x as r\n\n__all__ = [r\"r\"]\n\ndef use():\n    return r()\n";
    let mut sources = BTreeMap::new();
    sources.insert(mod_path.clone(), ParsedPythonFile::parse(alias_src));
    let alias_tree = &sources[&mod_path];
    let aliased = alias_tree
        .root()
        .dfs()
        .find(|n| n.kind() == SynKind::AliasedImport)
        .expect("aliased_import");
    let ws_edits = plan_with_index(&sources, None, &mod_path, "import-alias", aliased)
        .expect("import-alias plan");
    let alias_after = apply_byte_edits(alias_src, &ws_edits[&mod_path]);
    assert!(
        alias_after.contains("__all__ = [r\"x\"]"),
        "python_workspace export_strings must preserve raw prefix:\n{alias_after}"
    );
}

#[test]
fn s2_12_pep508_direct_url_and_parenthesized_requirements_normalize() {
    let pyproject = "[project]\nname = \"demo\"\nversion = \"0.1.0\"\ndependencies = [\n    \"foo@https://example.com/foo-1.0.whl\",\n    \"bar(>=1.0)\",\n    \"Keep_Me>=2.0\",\n]\n";
    let remove_answer = |pkg: &str| {
        let mut params = BTreeMap::new();
        params.insert("package".to_owned(), json!(pkg));
        PlanAnswer {
            plan_id: "dep".to_owned(),
            file_sha256: None,
            params,
        }
    };
    let after_foo =
        apply_remove_project_dependency(pyproject, &remove_answer("foo")).expect("remove foo");
    assert!(!after_foo.contains("foo@https://"), "{after_foo}");
    assert!(after_foo.contains("bar(>=1.0)"), "{after_foo}");

    let after_bar =
        apply_remove_project_dependency(&after_foo, &remove_answer("bar")).expect("remove bar");
    assert!(!after_bar.contains("bar(>=1.0)"), "{after_bar}");
    assert!(after_bar.contains("Keep_Me>=2.0"), "{after_bar}");

    let add_answer = |pkg: &str| {
        let mut params = BTreeMap::new();
        params.insert("package".to_owned(), json!(pkg));
        params.insert("group".to_owned(), json!("dependencies"));
        PlanAnswer {
            plan_id: "dep".to_owned(),
            file_sha256: None,
            params,
        }
    };
    let unchanged_foo =
        apply_add_project_dependency(pyproject, &add_answer("foo")).expect("add existing foo");
    assert_eq!(unchanged_foo, pyproject);
    let unchanged_bar =
        apply_add_project_dependency(pyproject, &add_answer("bar")).expect("add existing bar");
    assert_eq!(unchanged_bar, pyproject);
    let unchanged_keep = apply_add_project_dependency(pyproject, &add_answer("keep-me"))
        .expect("add normalized keep-me");
    assert_eq!(unchanged_keep, pyproject);
}

#[test]
fn module_move_outside_the_project_writes_nothing() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = fs::canonicalize(dir.path())
        .expect("canonical root")
        .join("project");
    fs::create_dir_all(root.join("pkg")).expect("create pkg");
    let init = root.join("pkg/__init__.py");
    let module = root.join("pkg/utils.py");
    let source = "def row_count(rows):\n    return len(rows) + 1\n";
    fs::write(&init, "").expect("write __init__");
    fs::write(&module, source).expect("write utils.py");
    let session = Session::with_rules(
        root.clone(),
        None,
        vec!["python/vague-module-name".to_owned()],
    );
    let paths = vec![PathBuf::from("pkg")];
    let planned = session.plan(&paths).expect("plan");
    let plan = planned.plans.first().expect("a module move plan");
    let apply = |new_path: &str| {
        let bundle = AnswerBundle {
            answers: vec![PlanAnswer {
                plan_id: plan.plan_id.clone(),
                file_sha256: Some(plan.file_sha256.clone()),
                params: BTreeMap::from([("new_path".to_owned(), json!(new_path))]),
            }],
        };
        session.apply_plan(&paths, &bundle)
    };

    let error = apply("../outside/deep/rows.py").expect_err("a path outside the project");
    assert!(
        format!("{error:#}").contains("outside the project root"),
        "{error:#}"
    );
    assert!(!dir.path().join("outside").exists());
    assert_eq!(fs::read_to_string(&module).expect("read utils.py"), source);

    let report = apply("pkg/deep/rows.py").expect("a path inside the project");
    assert_eq!(
        report.moved,
        [("pkg/utils.py".to_owned(), "pkg/deep/rows.py".to_owned())]
    );
    assert!(!module.exists() && root.join("pkg/deep/rows.py").is_file());
}
