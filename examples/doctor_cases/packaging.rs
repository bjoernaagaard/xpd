//! Packaging overlays, guidance, PEP 639, Docker, PEP 508 backends, and switch oracles (U26-U38).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::OnceLock;

use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use xpd::doctor::spec::{UV_BUILD_VERSION_SPEC, UV_RELEASE};

use crate::{Harness, SuiteEntry, has_change_id, tree_digest, xpd_json};

pub(crate) fn suites() -> Vec<SuiteEntry> {
    vec![
        ("packaging_u26_source_include", case_u26_source_include),
        ("packaging_u27_project_urls", case_u27_project_urls),
        (
            "packaging_u28_uv_environments_user_owned",
            case_u28_environments,
        ),
        (
            "packaging_u29_advice_and_unverified",
            case_u29_advice_unverified,
        ),
        (
            "packaging_u30_perf_bench_guidance",
            case_u30_perf_bench_guidance,
        ),
        ("packaging_u31_pep639_license", case_u31_pep639_license),
        (
            "packaging_u32_py_typed_container_files",
            case_u32_py_typed_container,
        ),
        (
            "packaging_u33_dockerignore_venv",
            case_u33_dockerignore_venv,
        ),
        (
            "packaging_u34_python_version_src_layout",
            case_u34_python_version_src,
        ),
        ("packaging_u35_reasoned_waivers", case_u35_reasoned_waivers),
        ("packaging_u36_backend_floors", case_u36_backend_floors),
        ("packaging_u37_backend_switches", case_u37_backend_switches),
        ("packaging_u38_uv_build_traps", case_u38_uv_build_traps),
    ]
}

fn uv_build_system() -> &'static str {
    static BLOCK: OnceLock<String> = OnceLock::new();
    BLOCK.get_or_init(|| {
        format!(
            "\n[build-system]\nrequires = [\"{UV_BUILD_VERSION_SPEC}\"]\nbuild-backend = \"uv_build\"\n"
        )
    })
}

const PURE_LIB_PROJECT: &str = "license = \"MIT\"\nlicense-files = [\"LICENSE\"]\n\n[project.urls]\nHomepage = \"https://example.invalid/demo\"\n";

/// `pyproject.toml` text: `[project]` named `name` plus `project_lines`, then `tail`.
fn pyproject(name: &str, project_lines: &str, tail: &str) -> String {
    format!(
        "[project]\nname = \"{name}\"\nversion = \"0.1.0\"\nrequires-python = \">=3.14\"\n{project_lines}\n{tail}"
    )
}

fn doctor_overlays(overlays: &[&str]) -> String {
    let quoted: Vec<String> = overlays.iter().map(|o| format!("\"{o}\"")).collect();
    format!("\n[tool.xpd.doctor]\noverlays = [{}]\n", quoted.join(", "))
}

fn write_files(dir: &Path, files: &[(&str, &str)]) -> Result<()> {
    for (rel, content) in files {
        let path = dir.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&path, content)?;
    }
    Ok(())
}

/// A git repository holding `src/demo/__init__.py`, `.python-version`, `pyproject` and `extra` files.
fn demo_repo(h: &Harness, name: &str, pyproject: &str, extra: &[(&str, &str)]) -> Result<PathBuf> {
    let dir = h.repo(name)?;
    write_files(
        &dir,
        &[
            (
                "src/demo/__init__.py",
                "def add(a: int, b: int) -> int:\n    return a + b\n",
            ),
            (".python-version", "3.14\n"),
            ("pyproject.toml", pyproject),
        ],
    )?;
    write_files(&dir, extra)?;
    Ok(dir)
}

/// Pure-lib files beyond the demo package: `LICENSE` and `src/demo/py.typed`.
const PURE_LIB_FILES: [(&str, &str); 2] = [("LICENSE", "MIT License\n"), ("src/demo/py.typed", "")];

fn plan(h: &Harness, dir: &Path) -> Result<Value> {
    xpd_json(h, dir, &["doctor", "--format", "json"], 0)
}

/// Severity of the finding whose change `id` or conflict message prefix equals `id`.
fn finding_severity(plan: &Value, id: &str) -> Option<String> {
    let prefix = format!("{id}:");
    let change = plan["changes"].as_array().and_then(|items| {
        items
            .iter()
            .find(|c| c["id"].as_str() == Some(id))
            .and_then(|c| c["severity"].as_str())
    });
    let conflict = plan["conflicts"].as_array().and_then(|items| {
        items
            .iter()
            .find(|c| {
                c["message"]
                    .as_str()
                    .is_some_and(|m| m.starts_with(&prefix))
            })
            .and_then(|c| c["severity"].as_str())
    });
    change.or(conflict).map(str::to_owned)
}

fn expect_finding(plan: &Value, id: &str, expected: Option<&str>, label: &str) -> Result<()> {
    let actual = finding_severity(plan, id);
    ensure!(
        actual.as_deref() == expected,
        "`{label}`: expected {id} severity {expected:?}, got {actual:?}; changes={} conflicts={}",
        plan["changes"],
        plan["conflicts"]
    );
    Ok(())
}

fn uv(h: &Harness, dir: &Path, args: &[&str]) -> Result<Output> {
    let mut cmd = Command::new("uv");
    cmd.args(args)
        .current_dir(dir)
        .env("UV_CACHE_DIR", &h.uv_cache);
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            cmd.env_remove(&key);
        }
    }
    cmd.output().context("cannot execute `uv`")
}

/// Member names of the single `*.{ext}` artifact `uv build` wrote into `dist`.
fn built_members(dist: &Path, ext: &str) -> Result<Vec<String>> {
    let artifact = fs::read_dir(dist)?
        .flatten()
        .map(|entry| entry.path())
        .find(|path| path.to_string_lossy().ends_with(ext))
        .with_context(|| format!("no `*{ext}` in {}", dist.display()))?;
    let out = if ext == ".tar.gz" {
        Command::new("tar").arg("tzf").arg(&artifact).output()?
    } else {
        Command::new("python3")
            .args(["-I", "-m", "zipfile", "-l"])
            .arg(&artifact)
            .output()?
    };
    ensure!(out.status.success(), "cannot list {}", artifact.display());
    Ok(String::from_utf8(out.stdout)?
        .lines()
        .map(|line| {
            line.split_whitespace()
                .next()
                .unwrap_or_default()
                .to_owned()
        })
        .collect())
}

fn apply_ok(h: &Harness, dir: &Path, label: &str) -> Result<Value> {
    xpd_json(h, dir, &["doctor", "--apply", "--format", "json"], 0)
        .with_context(|| format!("`{label}` --apply"))
}

fn read_toml(dir: &Path) -> Result<toml_edit::DocumentMut> {
    fs::read_to_string(dir.join("pyproject.toml"))?
        .parse()
        .context("cannot parse pyproject.toml")
}

fn str_array(doc: &toml_edit::DocumentMut, path: &[&str], key: &str) -> Vec<String> {
    let mut item = doc.as_item();
    for segment in path {
        item = &item[segment];
    }
    item[key]
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

fn case_u26_source_include(h: &Harness) -> Result<()> {
    let tail = format!(
        "{}\n[tool.uv.build-backend]\nsource-include = [\"notes/**\"]\n{}",
        uv_build_system(),
        doctor_overlays(&["pure-lib", "uv-build"])
    );
    let dir = demo_repo(
        h,
        "u26-source-include",
        &pyproject("demo", PURE_LIB_PROJECT, &tail),
        &[
            ("LICENSE", "MIT License\n"),
            ("src/demo/py.typed", ""),
            (
                "tests/test_example.py",
                "def test_example() -> None:\n    assert 1 + 1 == 2\n",
            ),
            ("notes/extra.txt", "user-owned sdist file\n"),
        ],
    )?;
    apply_ok(h, &dir, "u26 run 1")?;
    let first = fs::read(dir.join("pyproject.toml"))?;
    apply_ok(h, &dir, "u26 run 2")?;
    ensure!(
        first == fs::read(dir.join("pyproject.toml"))?,
        "u26 second --apply must leave pyproject.toml unchanged"
    );
    let include = str_array(
        &read_toml(&dir)?,
        &["tool", "uv", "build-backend"],
        "source-include",
    );
    ensure!(
        include == ["notes/**", "tests/**"],
        "u26 source-include must keep the user glob and add tests/** once, got {include:?}"
    );
    let dist = h.scratch.join("u26-dist");
    let _ = fs::remove_dir_all(&dist);
    let built = uv(
        h,
        &dir,
        &["build", "--sdist", "-o", &dist.to_string_lossy()],
    )?;
    ensure!(
        built.status.success(),
        "u26 uv build --sdist failed: {}",
        String::from_utf8_lossy(&built.stderr)
    );
    let members = built_members(&dist, ".tar.gz")?;
    for wanted in [
        "demo-0.1.0/tests/test_example.py",
        "demo-0.1.0/notes/extra.txt",
    ] {
        ensure!(
            members.iter().any(|m| m == wanted),
            "u26 sdist lacks `{wanted}`: {members:?}"
        );
    }

    let other = demo_repo(
        h,
        "u26-non-uv",
        &pyproject(
            "demo",
            PURE_LIB_PROJECT,
            &doctor_overlays(&["maturin", "pure-lib"]),
        ),
        &PURE_LIB_FILES,
    )?;
    let other_plan = plan(h, &other)?;
    let diff = other_plan["diff"].as_str().unwrap_or_default();
    ensure!(
        !has_change_id(&other_plan, "packaging:source-include") && !diff.contains("build-backend]"),
        "u26 non-uv backend must gain no uv build-backend table: {diff}"
    );
    Ok(())
}

fn case_u27_project_urls(h: &Harness) -> Result<()> {
    let tail = format!(
        "{}{}",
        uv_build_system(),
        doctor_overlays(&["pure-lib", "uv-build"])
    );
    let license = "license = \"MIT\"\nlicense-files = [\"LICENSE\"]\n";
    let variants = [
        ("u27-missing", license.to_owned(), Some("blocking")),
        (
            "u27-empty",
            format!("{license}\n[project.urls]\n"),
            Some("blocking"),
        ),
        ("u27-populated", PURE_LIB_PROJECT.to_owned(), None),
    ];
    for (name, project_lines, expected) in variants {
        let dir = demo_repo(
            h,
            name,
            &pyproject("demo", &project_lines, &tail),
            &PURE_LIB_FILES,
        )?;
        let found = plan(h, &dir)?;
        expect_finding(&found, "packaging:project-urls", expected, name)?;
        let diff = found["diff"].as_str().unwrap_or_default();
        ensure!(
            !diff
                .lines()
                .any(|l| l.starts_with('+') && l.contains("http")),
            "`{name}` plan must never invent a URL: {diff}"
        );
    }
    let populated = h.scratch.join("u27-populated");
    apply_ok(h, &populated, "u27 populated")?;
    let after = fs::read_to_string(populated.join("pyproject.toml"))?;
    ensure!(
        after.contains("Homepage = \"https://example.invalid/demo\""),
        "u27 populated apply must preserve the real URL"
    );
    Ok(())
}

fn case_u28_environments(h: &Harness) -> Result<()> {
    let dump = xpd_json(
        h,
        &h.scratch,
        &["doctor", "--dump-spec", "--overlay", "cli-app"],
        0,
    )?;
    ensure!(
        dump["packaging"].get("uv_environments").is_none()
            && !dump.to_string().contains("platform_machine"),
        "u28 cli-app dump-spec must not narrow platforms: {}",
        dump["packaging"]
    );
    let scripts = "\n[project.scripts]\ndemo = \"demo:main\"\n";
    let main = (
        "src/demo/__init__.py",
        "def main() -> None:\n    return None\n",
    );
    let absent = demo_repo(
        h,
        "u28-absent",
        &pyproject("demo", scripts, uv_build_system()),
        &[main],
    )?;
    let absent_plan = plan(h, &absent)?;
    ensure!(
        absent_plan["overlays"]
            .as_array()
            .is_some_and(|o| o.iter().any(|v| v.as_str() == Some("cli-app"))),
        "u28 fixture must infer cli-app"
    );
    ensure!(
        !absent_plan["diff"]
            .as_str()
            .unwrap_or_default()
            .contains("environments"),
        "u28 absent plan must not add environments"
    );
    apply_ok(h, &absent, "u28 absent")?;
    ensure!(
        !fs::read_to_string(absent.join("pyproject.toml"))?.contains("environments"),
        "u28 applied TOML must not gain tool.uv.environments"
    );

    let owned = "\n[tool.uv]\nenvironments = [\"sys_platform == 'linux'\"]\nrequired-environments = [\"sys_platform == 'linux' and platform_machine == 'x86_64'\"]\n\n[tool.uv.sources]\ntorch = [{ index = \"pytorch-cpu\", marker = \"sys_platform == 'linux'\" }]\n\n[[tool.uv.index]]\nname = \"pytorch-cpu\"\nurl = \"https://download.pytorch.org/whl/cpu\"\nexplicit = true\n";
    let present = demo_repo(
        h,
        "u28-present",
        &pyproject("demo", scripts, &format!("{}{owned}", uv_build_system())),
        &[main],
    )?;
    let present_plan = plan(h, &present)?;
    let diff = present_plan["diff"].as_str().unwrap_or_default();
    for line in diff
        .lines()
        .filter(|l| l.starts_with('-') || l.starts_with('+'))
    {
        ensure!(
            !line.contains("environments")
                && !line.contains("pytorch-cpu")
                && !line.contains("marker"),
            "u28 plan must leave user environments and source markers alone, touched `{line}`"
        );
    }
    Ok(())
}

const OFFLINE_SKIPS: [&str; 4] = [
    "uv lock check skipped in offline mode",
    "ty check skipped in offline mode",
    "pytest collect skipped in offline mode",
    "uv audit skipped in offline mode",
];

fn case_u29_advice_unverified(h: &Harness) -> Result<()> {
    let tail = format!(
        "{}{}",
        uv_build_system(),
        doctor_overlays(&["perf", "uv-build"])
    );
    let dir = demo_repo(h, "u29-perf", &pyproject("demo", "", &tail), &[])?;
    let json = plan(h, &dir)?;
    let notes: Vec<&str> = json["advice_notes"]
        .as_array()
        .context("u29 plan JSON lacks advice_notes")?
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let unverified: Vec<&str> = json["probes"]["unverified"]
        .as_array()
        .context("u29 plan JSON lacks probes.unverified")?
        .iter()
        .filter_map(Value::as_str)
        .collect();
    ensure!(!notes.is_empty(), "u29 perf plan must carry advice notes");
    for skip in OFFLINE_SKIPS {
        ensure!(
            unverified.contains(&skip),
            "u29 JSON probes.unverified lacks `{skip}`: {unverified:?}"
        );
    }
    let conflicts = json["conflicts"].to_string();
    ensure!(
        notes
            .iter()
            .chain(&unverified)
            .all(|text| !conflicts.contains(*text)),
        "u29 advice and unverified probes must stay out of blocking conflicts"
    );
    let text_out = h.xpd(&["doctor", "--format", "text"], &dir)?;
    ensure!(text_out.status.success(), "u29 text plan must exit 0");
    let text = String::from_utf8(text_out.stdout)?;
    let advice_at = text
        .find("Advice notes")
        .context("u29 text lacks Advice notes label")?;
    let probes_at = text
        .find("Unverified probes")
        .context("u29 text lacks Unverified probes label")?;
    ensure!(
        text.contains(&format!("[NOTE] {}", notes[0])),
        "u29 text must print the actual advice note"
    );
    for skip in OFFLINE_SKIPS {
        ensure!(
            text.contains(&format!("[UNVERIFIED] {skip}")),
            "u29 text must name skipped probe `{skip}`"
        );
    }
    ensure!(
        text.lines()
            .filter(|l| l.contains("[DRIFT]") || l.contains("[CONFLICT]"))
            .all(|l| !l.contains("[NOTE]") && !l.contains("[UNVERIFIED]"))
            && advice_at != probes_at,
        "u29 text must keep advice and unverified probes distinct from blocking findings"
    );

    let clean = demo_repo(
        h,
        "u29-clean",
        &pyproject("demo", "", uv_build_system()),
        &[],
    )?;
    let clean_plan = plan(h, &clean)?;
    ensure!(
        clean_plan["advice_notes"]
            .as_array()
            .is_some_and(Vec::is_empty),
        "u29 clean control must carry no perf advice"
    );
    Ok(())
}

const BASELINE_PERF: [&str; 4] = [
    "memray>=1.21.0; sys_platform != 'win32'",
    "scalene>=2.4.0",
    "viztracer>=1.1.1",
    "line-profiler>=5.1.0",
];
const BASELINE_BENCH: [&str; 4] = [
    "pyperf>=2.11.0",
    "pytest-benchmark>=5.3.1",
    "pytest-codspeed>=5.0.4",
    "pytest-memray>=1.11.0; sys_platform != 'win32'",
];

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// Every backtick-quoted span in `text`.
fn backticked(text: &str) -> Vec<String> {
    text.split('`')
        .skip(1)
        .step_by(2)
        .map(str::to_owned)
        .collect()
}

fn case_u30_perf_bench_guidance(h: &Harness) -> Result<()> {
    let perf = xpd_json(
        h,
        &h.scratch,
        &["doctor", "--dump-spec", "--overlay", "perf"],
        0,
    )?;
    ensure!(
        strings(&perf["packaging"]["extra_groups"]["perf"]) == BASELINE_PERF,
        "u30 perf dependency list must equal baseline"
    );
    let notes = strings(&perf["advice_notes"]);
    let joined = notes.join("\n");
    for needle in [
        "baseline first",
        "__file__",
        "py-spy record --native",
        "memray run --native",
        "not RSS",
        "replay --diff-flamegraph base.bin -o diff.html after.bin",
    ] {
        ensure!(
            joined.contains(needle),
            "u30 perf advice lacks `{needle}`: {notes:?}"
        );
    }
    ensure!(
        notes
            .iter()
            .all(|n| !n.contains("diff-flamegraph")
                || (!n.contains("py-spy") && !n.contains("memray"))),
        "u30 perf advice must not suggest py-spy or Memray computes the Tachyon diff"
    );
    run_tachyon_recipe(h, &notes)?;

    let bench = xpd_json(
        h,
        &h.scratch,
        &["doctor", "--dump-spec", "--overlay", "bench"],
        0,
    )?;
    ensure!(
        strings(&bench["packaging"]["extra_groups"]["bench"]) == BASELINE_BENCH,
        "u30 bench dependency list must equal baseline"
    );
    let hints = strings(&bench["bench_hints"]);
    let has = |needle: &str| hints.iter().any(|h| h.contains(needle));
    ensure!(
        has("BENCH_MODE=") && has("--inherit-environ BENCH_MODE"),
        "u30 bench hints lack BENCH_MODE with --inherit-environ BENCH_MODE: {hints:?}"
    );
    ensure!(
        has("pytest --codspeed"),
        "u30 bench hints lack pytest --codspeed"
    );
    ensure!(
        has("pytest --memray") && has("limit_memory") && has("limit_leaks"),
        "u30 bench hints lack pytest --memray with limit_memory/limit_leaks markers"
    );
    let hyperfine = hints
        .iter()
        .find(|h| h.starts_with("hyperfine "))
        .context("u30 bench hints lack a hyperfine recipe")?;
    run_hyperfine_recipe(h, hyperfine)
}

fn run_tachyon_recipe(h: &Harness, notes: &[String]) -> Result<()> {
    let found = Command::new("uv")
        .args(["python", "find", "3.15"])
        .output()?;
    ensure!(
        found.status.success(),
        "u30 needs a local CPython 3.15 for the real Tachyon recipe (`uv python install 3.15`)"
    );
    let python = String::from_utf8(found.stdout)?.trim().to_owned();
    let work = h.scratch.join("u30-tachyon");
    let _ = fs::remove_dir_all(&work);
    fs::create_dir_all(&work)?;
    fs::write(
        work.join("script.py"),
        "def work() -> int:\n    return sum(i * i for i in range(200_000))\n\n\nfor _ in range(15):\n    work()\n",
    )?;
    let commands: Vec<String> = notes
        .iter()
        .flat_map(|n| backticked(n))
        .filter(|c| c.starts_with("python3.15 -m profiling.sampling"))
        .collect();
    ensure!(
        commands.len() == 3,
        "u30 expects capture, capture, replay commands: {commands:?}"
    );
    for command in &commands {
        let real = command.replacen("python3.15", &python, 1);
        let out = Command::new("sh")
            .args(["-c", &real])
            .current_dir(&work)
            .output()?;
        ensure!(
            out.status.success(),
            "u30 Tachyon step `{command}` failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let html = fs::read_to_string(work.join("diff.html"))?;
    ensure!(
        html.len() > 1000,
        "u30 diff.html must hold a real differential flamegraph"
    );
    Ok(())
}

fn run_hyperfine_recipe(h: &Harness, recipe: &str) -> Result<()> {
    ensure!(
        recipe.matches('\'').count() == 4,
        "u30 hyperfine recipe must hold two quoted commands: {recipe}"
    );
    let real = recipe
        .replace("'<baseline command>'", "'git --version'")
        .replace("'<candidate command>'", "'uv --version'");
    ensure!(
        real != recipe,
        "u30 hyperfine recipe lacks substitutable placeholders: {recipe}"
    );
    let work = h.scratch.join("u30-hyperfine");
    let _ = fs::remove_dir_all(&work);
    fs::create_dir_all(&work)?;
    let out = Command::new("sh")
        .args(["-c", &real])
        .current_dir(&work)
        .output()?;
    ensure!(
        out.status.success(),
        "u30 hyperfine failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let json: Value = serde_json::from_str(&fs::read_to_string(work.join("hyperfine.json"))?)?;
    let results = json["results"]
        .as_array()
        .context("hyperfine JSON lacks results")?;
    ensure!(
        results.len() == 2
            && results[0]["command"].as_str() == Some("git --version")
            && results[1]["command"].as_str() == Some("uv --version"),
        "u30 hyperfine must produce two JSON results in order, got {results:?}"
    );
    Ok(())
}

/// One `[project]` license variant and whether doctor must reject it.
struct LicenseVariant {
    name: &'static str,
    lines: &'static str,
    rejected: bool,
    uv_differential: bool,
}

const LICENSE_VARIANTS: [LicenseVariant; 15] = [
    LicenseVariant {
        name: "missing",
        lines: "license-files = [\"LICENSE\"]\n",
        rejected: true,
        uv_differential: false,
    },
    LicenseVariant {
        name: "whitespace",
        lines: "license = \"   \"\nlicense-files = [\"LICENSE\"]\n",
        rejected: true,
        uv_differential: true,
    },
    LicenseVariant {
        name: "legacy-text",
        lines: "license = { text = \"MIT\" }\nlicense-files = [\"LICENSE\"]\n",
        rejected: true,
        uv_differential: false,
    },
    LicenseVariant {
        name: "legacy-file",
        lines: "license = { file = \"LICENSE\" }\nlicense-files = [\"LICENSE\"]\n",
        rejected: true,
        uv_differential: false,
    },
    LicenseVariant {
        name: "unknown-id",
        lines: "license = \"MIT OR Foo-1.0\"\nlicense-files = [\"LICENSE\"]\n",
        rejected: true,
        uv_differential: true,
    },
    LicenseVariant {
        name: "dangling-or",
        lines: "license = \"MIT OR\"\nlicense-files = [\"LICENSE\"]\n",
        rejected: true,
        uv_differential: true,
    },
    LicenseVariant {
        name: "deprecated-id",
        lines: "license = \"GPL-2.0\"\nlicense-files = [\"LICENSE\"]\n",
        rejected: true,
        uv_differential: true,
    },
    LicenseVariant {
        name: "compound",
        lines: "license = \"(MIT OR Apache-2.0) AND BSD-3-Clause\"\nlicense-files = [\"LICENSE\"]\n",
        rejected: false,
        uv_differential: true,
    },
    LicenseVariant {
        name: "with-exception",
        lines: "license = \"Apache-2.0 WITH LLVM-exception\"\nlicense-files = [\"LICENSE\"]\n",
        rejected: false,
        uv_differential: true,
    },
    LicenseVariant {
        name: "license-ref",
        lines: "license = \"LicenseRef-Proprietary\"\nlicense-files = [\"LICENSE\"]\n",
        rejected: false,
        uv_differential: true,
    },
    LicenseVariant {
        name: "files-missing",
        lines: "license = \"MIT\"\n",
        rejected: true,
        uv_differential: false,
    },
    LicenseVariant {
        name: "files-scalar",
        lines: "license = \"MIT\"\nlicense-files = \"LICENSE\"\n",
        rejected: true,
        uv_differential: false,
    },
    LicenseVariant {
        name: "files-empty",
        lines: "license = \"MIT\"\nlicense-files = []\n",
        rejected: true,
        uv_differential: false,
    },
    LicenseVariant {
        name: "files-blank",
        lines: "license = \"MIT\"\nlicense-files = [\" \"]\n",
        rejected: true,
        uv_differential: false,
    },
    LicenseVariant {
        name: "files-mixed",
        lines: "license = \"MIT\"\nlicense-files = [\"LICENSE\", 1]\n",
        rejected: true,
        uv_differential: false,
    },
];

fn case_u31_pep639_license(h: &Harness) -> Result<()> {
    let tail = format!(
        "{}{}",
        uv_build_system(),
        doctor_overlays(&["pure-lib", "uv-build"])
    );
    let urls = "\n[project.urls]\nHomepage = \"https://example.invalid/demo\"\n";
    for variant in &LICENSE_VARIANTS {
        let name = format!("u31-{}", variant.name);
        let lines = format!("{}{urls}", variant.lines);
        let dir = demo_repo(h, &name, &pyproject("demo", &lines, &tail), &PURE_LIB_FILES)?;
        let expected = variant.rejected.then_some("blocking");
        expect_finding(&plan(h, &dir)?, "packaging:pep639-license", expected, &name)?;
        if variant.uv_differential {
            let dist = h.scratch.join(format!("{name}-dist"));
            let built = uv(
                h,
                &dir,
                &["build", "--wheel", "-o", &dist.to_string_lossy()],
            )?;
            ensure!(
                built.status.success() != variant.rejected,
                "`{name}`: doctor rejected={} but real uv build success={}: {}",
                variant.rejected,
                built.status.success(),
                String::from_utf8_lossy(&built.stderr)
            );
        }
    }
    let control = h.scratch.join("u31-compound");
    let dist = h.scratch.join("u31-control-wheel");
    let built = uv(
        h,
        &control,
        &["build", "--wheel", "-o", &dist.to_string_lossy()],
    )?;
    ensure!(built.status.success(), "u31 valid control must build");
    let members = built_members(&dist, ".whl")?;
    ensure!(
        members
            .iter()
            .any(|m| m.ends_with(".dist-info/licenses/LICENSE")),
        "u31 wheel must carry LICENSE under *.dist-info/licenses/: {members:?}"
    );
    Ok(())
}

fn case_u32_py_typed_container(h: &Harness) -> Result<()> {
    let lib_tail = format!(
        "{}{}",
        uv_build_system(),
        doctor_overlays(&["pure-lib", "uv-build"])
    );
    let lib = demo_repo(
        h,
        "u32-pure-lib",
        &pyproject("demo", PURE_LIB_PROJECT, &lib_tail),
        &[("LICENSE", "MIT License\n")],
    )?;
    expect_finding(
        &plan(h, &lib)?,
        "packaging:py-typed",
        Some("blocking"),
        "u32 missing py.typed",
    )?;
    fs::write(lib.join("src/demo/py.typed"), "")?;
    expect_finding(
        &plan(h, &lib)?,
        "packaging:py-typed",
        None,
        "u32 restored py.typed",
    )?;

    let box_tail = format!(
        "{}{}",
        uv_build_system(),
        doctor_overlays(&["container", "uv-build"])
    );
    let container = demo_repo(h, "u32-container", &pyproject("demo", "", &box_tail), &[])?;
    let states: [(bool, bool, Option<&str>); 3] = [
        (false, true, Some("Dockerfile")),
        (true, false, Some(".dockerignore")),
        (true, true, None),
    ];
    for (dockerfile, dockerignore, missing) in states {
        for (present, file, content) in [
            (dockerfile, "Dockerfile", "FROM scratch\nCOPY . /\n"),
            (dockerignore, ".dockerignore", ".venv\n"),
        ] {
            let path = container.join(file);
            if present {
                fs::write(&path, content)?;
            } else if path.exists() {
                fs::remove_file(&path)?;
            }
        }
        let found = plan(h, &container)?;
        let label = format!("u32 container missing {missing:?}");
        expect_finding(
            &found,
            "packaging:container-files",
            missing.map(|_| "blocking"),
            &label,
        )?;
        if let Some(file) = missing {
            ensure!(
                found["conflicts"]
                    .to_string()
                    .contains(&format!("requires `{file}`")),
                "`{label}` must name the missing file"
            );
        }
    }

    let plain = demo_repo(
        h,
        "u32-not-applicable",
        &pyproject("demo", "", uv_build_system()),
        &[],
    )?;
    let plain_plan = plan(h, &plain)?;
    expect_finding(
        &plain_plan,
        "packaging:py-typed",
        None,
        "u32 non-applicable py-typed",
    )?;
    expect_finding(
        &plain_plan,
        "packaging:container-files",
        None,
        "u32 non-applicable container",
    )?;
    Ok(())
}

/// `.dockerignore` variants and whether the build context admits `.venv/pyvenv.cfg`.
const DOCKERIGNORE_VARIANTS: [(&str, &str, bool); 10] = [
    ("blank", "", true),
    ("venv", ".venv\n", false),
    ("venv-slash-negated", ".venv/\n!.venv\n", true),
    ("venv-slash-negated-slash", ".venv/\n!.venv/\n", true),
    ("negation-then-venv", "!.venv\n.venv\n", false),
    ("double-star", "**/.venv\n", false),
    ("wildcard", ".v*\n", false),
    ("comment-only", "# .venv\n", true),
    ("contents-star", ".venv/*\n", false),
    ("cfg-renegated", ".venv\n!.venv/pyvenv.cfg\n", true),
];

fn docker_available() -> bool {
    Command::new("docker")
        .args(["info", "--format", "{{.ServerVersion}}"])
        .output()
        .is_ok_and(|out| out.status.success())
}

fn case_u33_dockerignore_venv(h: &Harness) -> Result<()> {
    let tail = format!(
        "{}{}",
        uv_build_system(),
        doctor_overlays(&["container", "uv-build"])
    );
    ensure!(
        docker_available(),
        "u33: docker daemon unavailable; real Docker build context parity is required"
    );
    for (variant, rules, admits) in DOCKERIGNORE_VARIANTS {
        let name = format!("u33-{variant}");
        let dir = demo_repo(
            h,
            &name,
            &pyproject("demo", "", &tail),
            &[
                ("Dockerfile", "FROM scratch\nCOPY . /\n"),
                (".dockerignore", rules),
                (".venv/pyvenv.cfg", "home = /usr/bin\n"),
            ],
        )?;
        let expected = admits.then_some("blocking");
        expect_finding(
            &plan(h, &dir)?,
            "packaging:container-dockerignore-venv",
            expected,
            &name,
        )?;
        let out = h.scratch.join(format!("{name}-context"));
        let _ = fs::remove_dir_all(&out);
        let dest = format!("type=local,dest={}", out.display());
        let built = h.cmd("docker", &["build", "-q", "--output", &dest, "."], &dir)?;
        ensure!(
            built.status.success(),
            "`{name}` docker build failed: {}",
            String::from_utf8_lossy(&built.stderr)
        );
        let in_context = out.join(".venv/pyvenv.cfg").is_file();
        ensure!(
            in_context == admits,
            "`{name}` real Docker context admits .venv/pyvenv.cfg={in_context}, expected {admits}"
        );
    }
    Ok(())
}

/// One `src/` layout fixture: variant name, files to write, and expected `packaging:src-layout` severity.
type LayoutCase = (
    &'static str,
    &'static [(&'static str, &'static str)],
    Option<&'static str>,
);

fn case_u34_python_version_src(h: &Harness) -> Result<()> {
    let normal = demo_repo(
        h,
        "u34-python-version",
        &pyproject("demo", "", uv_build_system()),
        &[],
    )?;
    fs::remove_file(normal.join(".python-version"))?;
    let missing = plan(h, &normal)?;
    expect_finding(
        &missing,
        "packaging:python-version",
        Some("blocking"),
        "u34 missing .python-version",
    )?;
    ensure!(
        missing["managed_files"]
            .as_array()
            .is_some_and(|files| files.iter().any(|f| {
                f["path"].as_str() == Some(".python-version")
                    && f["after"].as_str() == Some("3.14\n")
            })),
        "u34 plan must create .python-version pinned to 3.14"
    );
    fs::write(normal.join(".python-version"), "3.14\n")?;
    expect_finding(
        &plan(h, &normal)?,
        "packaging:python-version",
        None,
        "u34 restored .python-version",
    )?;

    let layouts: [LayoutCase; 6] = [
        ("src-missing", &[], Some("blocking")),
        ("src-empty", &[("src/.keep", "")], Some("blocking")),
        (
            "src-text-only",
            &[("src/README.txt", "not python\n")],
            Some("blocking"),
        ),
        (
            "src-dir-without-init",
            &[("src/pkg/data.txt", "not python\n")],
            Some("blocking"),
        ),
        ("src-module", &[("src/module.py", "VALUE = 1\n")], None),
        ("src-package", &[("src/pkg/__init__.py", "")], None),
    ];
    for (variant, files, expected) in layouts {
        let name = format!("u34-{variant}");
        let dir = h.repo(&name)?;
        write_files(
            &dir,
            &[
                ("pyproject.toml", &pyproject("demo", "", uv_build_system())),
                (".python-version", "3.14\n"),
            ],
        )?;
        write_files(&dir, files)?;
        if variant == "src-empty" {
            fs::remove_file(dir.join("src/.keep"))?;
        }
        expect_finding(&plan(h, &dir)?, "packaging:src-layout", expected, &name)?;
    }

    let script = h.repo("u34-pep723")?;
    write_files(
        &script,
        &[
            ("pyproject.toml", "[tool.ruff]\nline-length = 100\n"),
            (
                "tool.py",
                "# /// script\n# requires-python = \">=3.14\"\n# dependencies = []\n# ///\nprint(\"hi\")\n",
            ),
        ],
    )?;
    let binary = h.repo("u34-maturin-bin")?;
    write_files(
        &binary,
        &[
            (
                "pyproject.toml",
                &pyproject(
                    "demo",
                    "",
                    "\n[build-system]\nrequires = [\"maturin>=1.16,<2\"]\nbuild-backend = \"maturin\"\n\n[tool.maturin]\nbindings = \"bin\"\n",
                ),
            ),
            (
                "Cargo.toml",
                "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
            ),
        ],
    )?;
    for (label, dir) in [
        ("u34 pep723 exemption", &script),
        ("u34 maturin bin exemption", &binary),
    ] {
        let found = plan(h, dir)?;
        expect_finding(&found, "packaging:python-version", None, label)?;
        expect_finding(&found, "packaging:src-layout", None, label)?;
    }
    Ok(())
}

/// Removes `[project.urls]` from the pyproject in `dir`.
fn drop_project_urls(dir: &Path) -> Result<()> {
    let mut doc = read_toml(dir)?;
    doc["project"]
        .as_table_mut()
        .context("pyproject lacks [project]")?
        .remove("urls");
    fs::write(dir.join("pyproject.toml"), doc.to_string())?;
    Ok(())
}

fn set_bad_license(dir: &Path) -> Result<()> {
    let mut doc = read_toml(dir)?;
    doc["project"]["license"] = toml_edit::value("MIT OR Foo-1.0");
    fs::write(dir.join("pyproject.toml"), doc.to_string())?;
    Ok(())
}

/// Applies one isolated packaging defect to a converged copy.
fn isolate_defect(dir: &Path, id: &str) -> Result<()> {
    match id {
        "packaging:project-urls" => drop_project_urls(dir),
        "packaging:pep639-license" => set_bad_license(dir),
        "packaging:py-typed" => Ok(fs::remove_file(dir.join("src/demo/py.typed"))?),
        "packaging:container-files" => Ok(fs::remove_file(dir.join("Dockerfile"))?),
        "packaging:container-dockerignore-venv" => Ok(fs::write(dir.join(".dockerignore"), "")?),
        "packaging:python-version" => Ok(fs::remove_file(dir.join(".python-version"))?),
        "packaging:src-layout" => Ok(fs::remove_file(dir.join("src/demo/__init__.py"))?),
        other => bail!("no isolated defect for {other}"),
    }
}

const PACKAGING_IDS: [&str; 7] = [
    "packaging:project-urls",
    "packaging:pep639-license",
    "packaging:py-typed",
    "packaging:container-files",
    "packaging:container-dockerignore-venv",
    "packaging:python-version",
    "packaging:src-layout",
];

fn copy_tree(from: &Path, to: &Path) -> Result<()> {
    for entry in fs::read_dir(from)? {
        let path = entry?.path();
        let name = path.file_name().context("unnamed entry")?;
        if name == ".git" || name == ".venv" {
            continue;
        }
        let target = to.join(name);
        if path.is_dir() {
            fs::create_dir_all(&target)?;
            copy_tree(&path, &target)?;
        } else {
            fs::copy(&path, &target)?;
        }
    }
    Ok(())
}

fn strict_clean_exit(h: &Harness, dir: &Path) -> Result<Option<i32>> {
    Ok(
        h.xpd(&["audit", ".", "--strict-clean", "--format", "json"], dir)?
            .status
            .code(),
    )
}

fn converged_waiver_base(h: &Harness) -> Result<PathBuf> {
    let tail = format!(
        "{}{}",
        uv_build_system(),
        doctor_overlays(&["container", "pure-lib", "uv-build"])
    );
    let base = demo_repo(
        h,
        "u35-base",
        &pyproject("demo", PURE_LIB_PROJECT, &tail),
        &[
            ("LICENSE", "MIT License\n"),
            ("src/demo/py.typed", ""),
            ("Dockerfile", "FROM scratch\nCOPY . /\n"),
            (".dockerignore", ".venv\n"),
        ],
    )?;
    apply_ok(h, &base, "u35 base")?;
    let clean = plan(h, &base)?;
    for id in PACKAGING_IDS {
        expect_finding(&clean, id, None, "u35 converged base")?;
    }
    let code = strict_clean_exit(h, &base)?;
    ensure!(
        code == Some(0),
        "u35 converged base must pass audit --strict-clean, got {code:?}"
    );
    Ok(base)
}

fn case_u35_reasoned_waivers(h: &Harness) -> Result<()> {
    let base = converged_waiver_base(h)?;
    for id in PACKAGING_IDS {
        let slug = id.replace(':', "-");
        let states: [(&str, String, Option<&str>, Option<i32>); 4] = [
            ("unwaived", String::new(), Some("blocking"), Some(1)),
            (
                "exact",
                format!("\n[[tool.xpd.doctor.waivers]]\nid = \"{id}\"\nreason = \"reviewed exception for {id}\"\n"),
                Some("waived"),
                Some(0),
            ),
            (
                "unrelated",
                "\n[[tool.xpd.doctor.waivers]]\nid = \"ruff:S608\"\nreason = \"table name is a module constant\"\n".to_owned(),
                Some("blocking"),
                Some(1),
            ),
            ("empty-reason", format!("\n[[tool.xpd.doctor.waivers]]\nid = \"{id}\"\nreason = \"\"\n"), None, None),
        ];
        for (state, waiver, severity, exit) in states {
            let name = format!("u35-{slug}-{state}");
            let dir = h.repo(&name)?;
            copy_tree(&base, &dir)?;
            isolate_defect(&dir, id)?;
            let mut text = fs::read_to_string(dir.join("pyproject.toml"))?;
            text.push_str(&waiver);
            fs::write(dir.join("pyproject.toml"), text)?;
            if state == "empty-reason" {
                let out = h.xpd(&["doctor", "--format", "json"], &dir)?;
                ensure!(
                    !out.status.success()
                        && String::from_utf8_lossy(&out.stderr)
                            .contains("requires a non-empty `reason`"),
                    "`{name}` must reject the empty waiver reason"
                );
                continue;
            }
            let found = plan(h, &dir)?;
            expect_finding(&found, id, severity, &name)?;
            for other in PACKAGING_IDS.iter().filter(|other| **other != id) {
                expect_finding(&found, other, None, &format!("{name} isolation"))?;
            }
            let code = strict_clean_exit(h, &dir)?;
            ensure!(
                code == exit,
                "`{name}` audit --strict-clean expected {exit:?}, got {code:?}"
            );
        }
    }
    Ok(())
}

/// The `build-system.requires` array a plan's diff writes, or the original when untouched.
fn planned_requires(plan: &Value, original: &[&str]) -> Result<Vec<String>> {
    let diff = plan["diff"].as_str().unwrap_or_default();
    let Some(line) = diff.lines().find(|l| l.starts_with("+requires = ")) else {
        return Ok(original.iter().map(|s| (*s).to_owned()).collect());
    };
    let doc: toml_edit::DocumentMut = line[1..].parse().context("planned requires line")?;
    Ok(str_array(&doc, &[], "requires"))
}

/// One backend floor fixture: overlay, module, user requires, expected verdict, expected requires.
type FloorCase = (
    &'static str,
    &'static str,
    &'static [&'static str],
    Floor,
    &'static [&'static str],
);

/// Expected `packaging:build-backend` verdict for a floor fixture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Floor {
    Clean,
    Drift,
    Disjoint,
}

const FLOOR_CASES: [FloorCase; 16] = [
    (
        "uv-build",
        "uv_build",
        &["nanobind>=2", "cython; python_version < '3.15'"],
        Floor::Drift,
        &[
            "nanobind>=2",
            "cython; python_version < '3.15'",
            UV_BUILD_VERSION_SPEC,
        ],
    ),
    (
        "uv-build",
        "uv_build",
        &["uv_build>=0.13.1"],
        Floor::Drift,
        &[UV_BUILD_VERSION_SPEC],
    ),
    (
        "uv-build",
        "uv_build",
        &["uv_build<0.13"],
        Floor::Disjoint,
        &["uv_build<0.13"],
    ),
    (
        "hatch-vcs",
        "hatchling.build",
        &["hatchling>=1.20", "hatch-vcs>=0.5.0"],
        Floor::Drift,
        &["hatchling>=1.33.0", "hatch-vcs>=0.5.0"],
    ),
    (
        "hatch-vcs",
        "hatchling.build",
        &["Hatchling>=1.33.0", "hatch_vcs>=0.5.0"],
        Floor::Clean,
        &["Hatchling>=1.33.0", "hatch_vcs>=0.5.0"],
    ),
    (
        "hatch-vcs",
        "hatchling.build",
        &["hatchling>=1.40"],
        Floor::Drift,
        &["hatchling>=1.40", "hatch-vcs>=0.5.0"],
    ),
    (
        "maturin",
        "maturin",
        &["maturin>=1.9,<2"],
        Floor::Drift,
        &["maturin>=1.16,<2"],
    ),
    (
        "maturin",
        "maturin",
        &["maturin~=1.17"],
        Floor::Clean,
        &["maturin~=1.17"],
    ),
    (
        "maturin",
        "maturin",
        &["maturin>=2"],
        Floor::Disjoint,
        &["maturin>=2"],
    ),
    (
        "maturin",
        "maturin",
        &["nanobind>=2"],
        Floor::Drift,
        &["nanobind>=2", "maturin>=1.16,<2"],
    ),
    (
        "scikit-build-core",
        "scikit_build_core.build",
        &["scikit-build-core>=0.10", "nanobind>=2"],
        Floor::Drift,
        &["scikit-build-core>=1.1.2", "nanobind>=2"],
    ),
    (
        "scikit-build-core",
        "scikit_build_core.build",
        &["scikit_build_core>=1.1.2"],
        Floor::Clean,
        &["scikit_build_core>=1.1.2"],
    ),
    (
        "scikit-build-core",
        "scikit_build_core.build",
        &["scikit-build-core==1.0.0"],
        Floor::Disjoint,
        &["scikit-build-core==1.0.0"],
    ),
    (
        "meson-python",
        "mesonpy",
        &["meson-python>=0.18", "cython>=3"],
        Floor::Drift,
        &["meson-python>=0.22.1", "cython>=3"],
    ),
    (
        "meson-python",
        "mesonpy",
        &["meson_python>=0.22.1"],
        Floor::Clean,
        &["meson_python>=0.22.1"],
    ),
    (
        "meson-python",
        "mesonpy",
        &[],
        Floor::Drift,
        &["meson-python>=0.22.1"],
    ),
];

fn floor_fixture(overlay: &str, module: &str, requires: &[&str]) -> String {
    let quoted: Vec<String> = requires.iter().map(|r| format!("\"{r}\"")).collect();
    let hatch = if module == "hatchling.build" {
        "\n[tool.hatch.build.hooks.custom]\npath = \"hooks.py\"\n"
    } else {
        ""
    };
    pyproject(
        "demo",
        "",
        &format!(
            "\n[build-system]\nrequires = [{}]\nbuild-backend = \"{module}\"\n{hatch}{}",
            quoted.join(", "),
            doctor_overlays(&[overlay])
        ),
    )
}

fn assert_floor_case(
    h: &Harness,
    name: &str,
    overlay: &str,
    module: &str,
    requires: &[&str],
    verdict: Floor,
    expected: &[&str],
) -> Result<()> {
    let dir = demo_repo(h, name, &floor_fixture(overlay, module, requires), &[])?;
    let found = plan(h, &dir)?;
    let drift = finding_severity(&found, "packaging:build-backend");
    let want = match verdict {
        Floor::Clean => None,
        Floor::Drift | Floor::Disjoint => Some("blocking"),
    };
    ensure!(
        drift.as_deref() == want,
        "`{name}` {requires:?}: expected packaging:build-backend {want:?}, got {drift:?}: {}",
        found["conflicts"]
    );
    let disjoint = found["conflicts"]
        .to_string()
        .contains("is disjoint from required");
    ensure!(
        disjoint == (verdict == Floor::Disjoint),
        "`{name}` disjoint verdict mismatch: {}",
        found["conflicts"]
    );
    let planned = planned_requires(&found, requires)?;
    ensure!(
        planned == expected,
        "`{name}` planned requires {planned:?}, expected {expected:?}"
    );
    Ok(())
}

fn case_u36_backend_floors(h: &Harness) -> Result<()> {
    for (index, (overlay, module, requires, verdict, expected)) in FLOOR_CASES.iter().enumerate() {
        let name = format!("u36-{index}-{overlay}");
        assert_floor_case(h, &name, overlay, module, requires, *verdict, expected)?;
    }

    let mut uv_parts = UV_RELEASE.split('.').filter_map(|p| p.parse::<u64>().ok());
    let (uv_maj, uv_min, uv_pat) = (
        uv_parts.next().context("UV_RELEASE major")?,
        uv_parts.next().context("UV_RELEASE minor")?,
        uv_parts.next().context("UV_RELEASE patch")?,
    );
    let uv_upper = format!("{uv_maj}.{}", uv_min + 1);
    let uv_weak_capped = if uv_pat > 0 {
        format!("uv_build>={uv_maj}.{uv_min}.{},<{uv_upper}", uv_pat - 1)
    } else {
        format!(
            "uv_build>={uv_maj}.{}.0,<{uv_upper}",
            uv_min.saturating_sub(1)
        )
    };
    let uv_spaced = format!("UV.Build >= {UV_RELEASE}, < {uv_upper}");
    let uv_stricter_low = format!("uv_build>={uv_maj}.{uv_min}.{}", uv_pat + 2);
    let uv_stricter_capped = format!("{uv_stricter_low},<{uv_upper}");
    let uv_stricter_range = format!("{uv_stricter_low},<{uv_maj}.{uv_min}.{}", uv_pat + 87);
    assert_floor_case(
        h,
        "u36-uv-weak-capped",
        "uv-build",
        "uv_build",
        &[&uv_weak_capped],
        Floor::Drift,
        &[UV_BUILD_VERSION_SPEC],
    )?;
    assert_floor_case(
        h,
        "u36-uv-spaced",
        "uv-build",
        "uv_build",
        &[&uv_spaced],
        Floor::Clean,
        &[&uv_spaced],
    )?;
    assert_floor_case(
        h,
        "u36-uv-stricter-open",
        "uv-build",
        "uv_build",
        &[&uv_stricter_low],
        Floor::Drift,
        &[&uv_stricter_capped],
    )?;
    assert_floor_case(
        h,
        "u36-uv-stricter-range",
        "uv-build",
        "uv_build",
        &[&uv_stricter_range],
        Floor::Clean,
        &[&uv_stricter_range],
    )?;

    let manfred = demo_repo(
        h,
        "u36-manfred-apply",
        &pyproject(
            "demo",
            "",
            "\n[build-system]\nrequires = [\"uv_build>=0.13.1\", \"cython; python_version < '3.15'\"]\nbuild-backend = \"uv_build\"\n",
        ),
        &[],
    )?;
    apply_ok(h, &manfred, "u36 manfred")?;
    let applied = str_array(&read_toml(&manfred)?, &["build-system"], "requires");
    ensure!(
        applied == [UV_BUILD_VERSION_SPEC, "cython; python_version < '3.15'"],
        "u36 apply must raise the floor and keep the marked dependency, got {applied:?}"
    );
    ensure!(
        !has_change_id(&plan(h, &manfred)?, "packaging:build-backend"),
        "u36 run 2 must converge with no packaging:build-backend drift"
    );
    Ok(())
}

/// Tree digest without the `.git` directory, where durable ledgers live.
fn worktree_digest(dir: &Path) -> Result<BTreeMap<String, String>> {
    Ok(tree_digest(dir)?
        .into_iter()
        .filter(|(path, _)| !path.starts_with(".git"))
        .collect())
}

fn case_u37_backend_switches(h: &Harness) -> Result<()> {
    u37_safe_hatchling_switch(h)?;
    u37_hatch_vcs_metadata(h)?;
    u37_unsafe_switches(h)
}

fn u37_safe_hatchling_switch(h: &Harness) -> Result<()> {
    let dir = demo_repo(
        h,
        "u37-safe-hatchling",
        &pyproject(
            "demo",
            "",
            "\n[build-system]\nrequires = [\"hatchling>=1.27\", \"packaging>=24\"]\nbuild-backend = \"hatchling.build\"\n",
        ),
        &[],
    )?;
    let first = plan(h, &dir)?;
    ensure!(
        first["overlays"]
            .as_array()
            .is_some_and(|o| o.iter().any(|v| v.as_str() == Some("uv-build"))),
        "u37 static Hatchling must target uv-build, got {}",
        first["overlays"]
    );
    apply_ok(h, &dir, "u37 safe switch")?;
    let doc = read_toml(&dir)?;
    let requires = str_array(&doc, &["build-system"], "requires");
    ensure!(
        doc["build-system"]["build-backend"].as_str() == Some("uv_build")
            && requires == ["packaging>=24", UV_BUILD_VERSION_SPEC],
        "u37 safe switch must set uv_build and replace hatchling, got {requires:?}"
    );
    let dist = h.scratch.join("u37-wheel");
    let built = uv(
        h,
        &dir,
        &["build", "--wheel", "-o", &dist.to_string_lossy()],
    )?;
    ensure!(
        built.status.success(),
        "u37 uv build failed: {}",
        String::from_utf8_lossy(&built.stderr)
    );
    let members = built_members(&dist, ".whl")?;
    ensure!(
        members.iter().any(|m| m == "demo/__init__.py"),
        "u37 wheel must contain demo/__init__.py: {members:?}"
    );
    ensure!(
        !has_change_id(&plan(h, &dir)?, "packaging:build-backend"),
        "u37 run 2 must have zero backend drift"
    );
    Ok(())
}

fn u37_hatch_vcs_metadata(h: &Harness) -> Result<()> {
    let hatch_system = "\n[build-system]\nrequires = [\"hatchling>=1.33.0\", \"hatch-vcs>=0.5.0\"]\nbuild-backend = \"hatchling.build\"\n";
    let dynamic_head =
        "[project]\nname = \"demo\"\ndynamic = [\"version\"]\nrequires-python = \">=3.14\"\n";
    let cases: [(&str, String, Option<&str>); 4] = [
        (
            "explicit-missing",
            pyproject(
                "demo",
                "",
                &format!("{hatch_system}{}", doctor_overlays(&["hatch-vcs"])),
            ),
            Some("blocking"),
        ),
        (
            "inferred-missing",
            pyproject("demo", "", hatch_system),
            Some("blocking"),
        ),
        (
            "vcs-complete",
            format!("{dynamic_head}{hatch_system}\n[tool.hatch.version]\nsource = \"vcs\"\n"),
            None,
        ),
        (
            "hooks-complete",
            pyproject(
                "demo",
                "",
                &format!("{hatch_system}\n[tool.hatch.build.hooks.custom]\npath = \"hooks.py\"\n"),
            ),
            None,
        ),
    ];
    for (variant, text, expected) in cases {
        let name = format!("u37-hatch-{variant}");
        let dir = demo_repo(h, &name, &text, &[])?;
        let found = plan(h, &dir)?;
        expect_finding(&found, "packaging:hatch-vcs-config", expected, &name)?;
        ensure!(
            found["overlays"]
                .as_array()
                .is_some_and(|o| o.iter().any(|v| v.as_str() == Some("hatch-vcs"))),
            "`{name}` must stay on hatch-vcs, got {}",
            found["overlays"]
        );
    }
    Ok(())
}

/// Unsafe switch fixture: name, build-system tail, extra files, extra CLI overlay.
type UnsafeCase = (
    &'static str,
    &'static str,
    &'static [(&'static str, &'static str)],
    Option<&'static str>,
);

const HATCH_STATIC: &str =
    "\n[build-system]\nrequires = [\"hatchling>=1.33.0\"]\nbuild-backend = \"hatchling.build\"\n";

fn unsafe_cases() -> [UnsafeCase; 9] {
    [
        (
            "dynamic-version",
            "\n[build-system]\nrequires = [\"hatchling>=1.33.0\"]\nbuild-backend = \"hatchling.build\"\n\n[tool.hatch.version]\npath = \"src/demo/__init__.py\"\n",
            &[],
            None,
        ),
        (
            "hatch-hooks",
            "\n[build-system]\nrequires = [\"hatchling>=1.33.0\"]\nbuild-backend = \"hatchling.build\"\n\n[tool.hatch.build.hooks.custom]\npath = \"hooks.py\"\n",
            &[],
            Some("uv-build"),
        ),
        (
            "non-src-remap",
            "\n[build-system]\nrequires = [\"hatchling>=1.33.0\"]\nbuild-backend = \"hatchling.build\"\n\n[tool.hatch.build.targets.wheel]\npackages = [\"lib/demo\"]\n",
            &[],
            None,
        ),
        (
            "cargo-manifest",
            HATCH_STATIC,
            &[("Cargo.toml", "[package]\nname = \"demo\"\n")],
            None,
        ),
        (
            "cmake-manifest",
            HATCH_STATIC,
            &[("CMakeLists.txt", "project(demo)\n")],
            None,
        ),
        (
            "meson-manifest",
            HATCH_STATIC,
            &[("meson.build", "project('demo')\n")],
            None,
        ),
        (
            "maturin-missing-cargo",
            uv_build_system(),
            &[],
            Some("maturin"),
        ),
        (
            "meson-missing-manifest",
            uv_build_system(),
            &[],
            Some("meson-python"),
        ),
        (
            "native-mismatch",
            "\n[build-system]\nrequires = [\"maturin>=1.16,<2\"]\nbuild-backend = \"maturin\"\n",
            &[
                ("Cargo.toml", "[package]\nname = \"demo\"\n"),
                ("CMakeLists.txt", "project(demo)\n"),
            ],
            Some("scikit-build-core"),
        ),
    ]
}

fn u37_unsafe_switches(h: &Harness) -> Result<()> {
    for (variant, tail, files, overlay) in unsafe_cases() {
        let name = format!("u37-unsafe-{variant}");
        let text = if variant == "dynamic-version" {
            format!(
                "[project]\nname = \"demo\"\ndynamic = [\"version\"]\nrequires-python = \">=3.14\"\n{tail}"
            )
        } else {
            pyproject("demo", "", tail)
        };
        let dir = demo_repo(h, &name, &text, files)?;
        let extra: Vec<&str> = overlay.map(|o| vec!["--overlay", o]).unwrap_or_default();
        let plan_args: Vec<&str> = [&["doctor", "--format", "json"][..], &extra].concat();
        let found = xpd_json(h, &dir, &plan_args, 0)?;
        expect_finding(
            &found,
            "packaging:unsafe-backend-switch",
            Some("blocking"),
            &name,
        )?;
        let before = worktree_digest(&dir)?;
        let args: Vec<&str> = [&["doctor", "--apply", "--format", "json"][..], &extra].concat();
        let apply = h.xpd(&args, &dir)?;
        ensure!(
            !apply.status.success(),
            "`{name}` --apply must refuse the unsafe switch"
        );
        ensure!(
            before == worktree_digest(&dir)?,
            "`{name}` refused --apply must leave files byte-identical"
        );
    }
    let skbuild = demo_repo(
        h,
        "u37-skbuild-unchanged",
        &pyproject(
            "demo",
            "",
            "\n[build-system]\nrequires = [\"scikit-build-core>=1.1.2\"]\nbuild-backend = \"scikit_build_core.build\"\n",
        ),
        &[],
    )?;
    let found = plan(h, &skbuild)?;
    expect_finding(
        &found,
        "packaging:unsafe-backend-switch",
        None,
        "u37 unchanged scikit-build-core",
    )?;
    expect_finding(
        &found,
        "packaging:build-backend",
        None,
        "u37 unchanged scikit-build-core",
    )?;
    Ok(())
}

fn case_u38_uv_build_traps(h: &Harness) -> Result<()> {
    let wheel_include = "\n[tool.uv.build-backend]\nwheel-include = [\"extra/**\"]\n";
    let dynamic_head =
        "[project]\nname = \"demo\"\ndynamic = [\"version\"]\nrequires-python = \">=3.14\"\n";
    let waiver = |id: &str| {
        format!(
            "\n[[tool.xpd.doctor.waivers]]\nid = \"{id}\"\nreason = \"reviewed uv_build trap {id}\"\n"
        )
    };
    let include_id = "packaging:uv-build-wheel-include";
    let dynamic_id = "packaging:uv-build-dynamic-version";
    let overlays = doctor_overlays(&["uv-build"]);
    let cases: [(&str, String, Option<&str>, Option<&str>); 5] = [
        (
            "wheel-include",
            pyproject(
                "demo",
                "",
                &format!("{}{wheel_include}{overlays}", uv_build_system()),
            ),
            Some("blocking"),
            None,
        ),
        (
            "wheel-include-waived",
            pyproject(
                "demo",
                "",
                &format!(
                    "{}{wheel_include}{overlays}{}",
                    uv_build_system(),
                    waiver(include_id)
                ),
            ),
            Some("waived"),
            None,
        ),
        (
            "dynamic",
            format!("{dynamic_head}{}{overlays}", uv_build_system()),
            None,
            Some("blocking"),
        ),
        (
            "dynamic-waived",
            format!(
                "{dynamic_head}{}{overlays}{}",
                uv_build_system(),
                waiver(dynamic_id)
            ),
            None,
            Some("waived"),
        ),
        (
            "non-uv-control",
            format!(
                "{dynamic_head}\n[build-system]\nrequires = [\"maturin>=1.16,<2\"]\nbuild-backend = \"maturin\"\n{wheel_include}{}",
                doctor_overlays(&["maturin"])
            ),
            None,
            None,
        ),
    ];
    for (variant, text, include, dynamic) in cases {
        let name = format!("u38-{variant}");
        let files: &[(&str, &str)] = if variant == "non-uv-control" {
            &[("Cargo.toml", "[package]\nname = \"demo\"\n")]
        } else {
            &[]
        };
        let dir = demo_repo(h, &name, &text, files)?;
        let found = plan(h, &dir)?;
        expect_finding(&found, include_id, include, &name)?;
        expect_finding(&found, dynamic_id, dynamic, &name)?;
    }
    let control = demo_repo(
        h,
        "u38-valid-control",
        &pyproject("demo", "", &format!("{}{overlays}", uv_build_system())),
        &[],
    )?;
    let found = plan(h, &control)?;
    expect_finding(&found, include_id, None, "u38 valid control")?;
    expect_finding(&found, dynamic_id, None, "u38 valid control")?;
    let dist = h.scratch.join("u38-control-wheel");
    let built = uv(
        h,
        &control,
        &["build", "--wheel", "-o", &dist.to_string_lossy()],
    )?;
    ensure!(
        built.status.success(),
        "u38 valid control must build: {}",
        String::from_utf8_lossy(&built.stderr)
    );
    Ok(())
}
