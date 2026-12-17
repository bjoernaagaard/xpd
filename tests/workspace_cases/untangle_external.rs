use std::collections::BTreeSet;

use super::{commit, report, write, xpd};

#[test]
fn subpath_respects_callers_outside_the_scan_with_and_without_cache() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    for (name, body) in [
        ("go.mod", "module example.com/mono\n\ngo 1.22\n"),
        (
            "internal/a/a.go",
            "package a\n\nfunc UsedElsewhere() int { return 1 }\n\nfunc UsedInside() int { return 2 }\n\nfunc NeverCalled() int { return 3 }\n",
        ),
        (
            "internal/c/c.go",
            "package c\n\nimport \"example.com/mono/internal/a\"\n\nfunc Inside() int { return a.UsedInside() }\n",
        ),
        (
            "internal/a/lib.js",
            "export function usedFromB() { return 1; }\nexport function usedHere() { return 2; }\nexport function neverImported() { return 3; }\n",
        ),
        (
            "internal/a/index.js",
            "import { usedHere } from \"./lib.js\";\n\nexport const here = usedHere();\n",
        ),
        (
            "cmd/b/main.go",
            "package main\n\nimport \"example.com/mono/internal/a\"\n\nfunc main() { _ = a.UsedElsewhere() }\n",
        ),
        (
            "cmd/b/index.js",
            "import { usedFromB } from \"../../internal/a/lib.js\";\n\nexport const value = usedFromB();\n",
        ),
        ("web/main.js", "import \"./p0/f0.js\";\n"),
    ] {
        write(root, name, body);
    }
    for p in 0..40 {
        for n in 0..5 {
            write(
                root,
                &format!("filler/p{p}/f{n}.go"),
                &format!("package p{p}\n\nfunc Filler{p}x{n}() int {{ return {n} }}\n"),
            );
            write(
                root,
                &format!("web/p{p}/f{n}.js"),
                &format!("export function filler{p}x{n}() {{ return {n}; }}\n"),
            );
        }
    }
    commit(root);
    let cache = tempfile::tempdir().unwrap();
    let findings = |cached: bool| {
        let mut cmd = xpd(root);
        cmd.env("XPD_CACHE_DIR", cache.path())
            .env_remove("XPD_NO_CACHE");
        if !cached {
            cmd.env("XPD_NO_CACHE", "1");
        }
        let data = report(cmd.args(["check", "internal", "--rule", "untangle/unreferenced"]));
        data["issues"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|issue| issue["rule"] == "unreferenced")
            .map(|issue| issue["message"].as_str().unwrap().to_owned())
            .collect::<BTreeSet<_>>()
    };
    let cold = findings(false);
    assert_eq!(cold, findings(true), "populate cache");
    assert_eq!(cold, findings(true), "warm cache");
    for (name, expected) in [
        ("NeverCalled", true),
        ("neverImported", true),
        ("UsedElsewhere", false),
        ("usedFromB", false),
        ("UsedInside", false),
        ("usedHere", false),
    ] {
        assert_eq!(
            cold.iter().any(|message| message.contains(name)),
            expected,
            "{name}: {cold:?}"
        );
    }
}
