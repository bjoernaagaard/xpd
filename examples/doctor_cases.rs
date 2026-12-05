//! End-to-end oracle harness driving the real `xpd doctor` and `xpd audit` binaries on disposable git repositories.
//!
//! ```text
//! cargo build --bin xpd
//! cargo run --example doctor_cases -- target/debug/xpd
//! ```

#[path = "doctor_cases/packaging.rs"]
mod packaging_cases;
#[path = "doctor_cases/pytest.rs"]
mod pytest_cases;
#[path = "doctor_cases/ruff.rs"]
mod ruff_cases;
#[path = "doctor_cases/ty.rs"]
mod ty_cases;
#[path = "doctor_cases/verify_workflow.rs"]
mod verify_workflow_cases;

use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Output};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;

use anyhow::{Context, Result, ensure};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// One named E2E oracle suite function registered in `doctor_cases`.
pub(crate) type SuiteFn = fn(&Harness) -> Result<()>;
/// Named oracle suite entry `(suite_name, function)`.
pub(crate) type SuiteEntry = (&'static str, SuiteFn);

fn main() -> ExitCode {
    match run() {
        Ok(passed) => {
            println!("doctor_cases: {passed} oracle suites passed, 0 failures");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("doctor_cases FAILED: {error:#}");
            ExitCode::FAILURE
        }
    }
}

pub(crate) struct Harness {
    pub(crate) xpd: PathBuf,
    pub(crate) scratch: PathBuf,
    pub(crate) xdg: PathBuf,
    pub(crate) uv_cache: PathBuf,
}

impl Harness {
    fn new(xpd: PathBuf) -> Result<Self> {
        let scratch = env::temp_dir().join(format!("xpd-doctor-oracles-{}", std::process::id()));
        let _ = fs::remove_dir_all(&scratch);
        let xdg = scratch.join("empty-xdg");
        fs::create_dir_all(&xdg)?;
        let uv_cache = scratch.join("uv-cache");
        fs::create_dir_all(&uv_cache)?;
        Ok(Self {
            xpd,
            scratch,
            xdg,
            uv_cache,
        })
    }

    pub(crate) fn repo(&self, name: &str) -> Result<PathBuf> {
        let dir = self.scratch.join(name);
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir)?;
        let out = self.cmd("git", &["init", "-q"], &dir)?;
        ensure!(out.status.success(), "git init failed in {}", dir.display());
        Ok(dir)
    }

    pub(crate) fn cmd(&self, program: &str, args: &[&str], dir: &Path) -> Result<Output> {
        let mut cmd = Command::new(program);
        cmd.args(args).current_dir(dir);
        for (key, _) in env::vars_os() {
            if key.to_string_lossy().starts_with("GIT_") {
                cmd.env_remove(&key);
            }
        }
        if program == self.xpd.to_string_lossy() {
            cmd.env("XDG_CONFIG_HOME", &self.xdg);
            cmd.env("UV_CACHE_DIR", &self.uv_cache);
            cmd.env("UV_LOCKED", "1");
        }
        cmd.output()
            .with_context(|| format!("cannot execute `{program}` in {}", dir.display()))
    }

    pub(crate) fn xpd(&self, args: &[&str], dir: &Path) -> Result<Output> {
        self.cmd(&self.xpd.to_string_lossy(), args, dir)
    }
}

impl Drop for Harness {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.scratch);
    }
}

fn run() -> Result<usize> {
    let mut xpd_arg: Option<PathBuf> = None;
    let mut filter: Option<String> = None;
    let mut args = env::args_os().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--filter" {
            let val = args
                .next()
                .context("--filter requires a substring argument")?;
            filter = Some(val.to_string_lossy().into_owned());
        } else if let Some(s) = arg.to_str().and_then(|s| s.strip_prefix("--filter=")) {
            filter = Some(s.to_owned());
        } else if xpd_arg.is_none() {
            xpd_arg = Some(PathBuf::from(arg));
        } else {
            anyhow::bail!("unexpected argument `{}`", arg.to_string_lossy());
        }
    }
    let xpd = xpd_arg
        .unwrap_or_else(|| {
            env::var_os("CARGO_TARGET_DIR")
                .map_or_else(|| PathBuf::from("target"), PathBuf::from)
                .join("debug/xpd")
        })
        .canonicalize()
        .context("cannot locate xpd binary")?;
    if !COOLDOWN_TY_FIXTURE.is_empty() {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .context("system clock precedes UNIX_EPOCH")?
            .as_secs();
        ensure!(
            now < COOLDOWN_TY_EXPIRY_UNIX_SECS,
            "COOLDOWN_TY_FIXTURE expired at 2026-12-06T11:10:27Z (now={now}); remove COOLDOWN_TY_FIXTURE from examples/doctor_cases*"
        );
    }

    let h = Harness::new(xpd)?;

    let mut suites: Vec<SuiteEntry> = vec![
        (
            "ownership_baseline_zero_ledger",
            case_ownership_baseline_zero_ledger,
        ),
        (
            "preservation_and_convergence",
            case_preservation_and_convergence,
        ),
        (
            "overlay_matrix_and_conflicts",
            case_overlay_matrix_and_conflicts,
        ),
        ("fail_closed_mutations", case_fail_closed_mutations),
        (
            "duroxide_rollback_resume_and_debt",
            case_duroxide_rollback_resume_and_debt,
        ),
        ("legacy_profile_rejected", case_legacy_profile_rejected),
        ("schema_free_doctor_table", case_schema_free_doctor_table),
        (
            "legacy_pytest_ini_options_rejected",
            case_legacy_pytest_ini_options_rejected,
        ),
        (
            "exclude_newer_package_user_owned",
            case_exclude_newer_package_user_owned,
        ),
        (
            "u57_convergence_parity_and_write_surface",
            case_u57_convergence_parity_and_write_surface,
        ),
    ];
    suites.extend(ruff_cases::suites());
    suites.extend(pytest_cases::suites());
    suites.extend(packaging_cases::suites());
    suites.extend(ty_cases::suites());
    suites.extend(verify_workflow_cases::suites());

    let selected: Vec<SuiteEntry> = suites
        .into_iter()
        .filter(|(name, _)| filter.as_deref().is_none_or(|needle| name.contains(needle)))
        .collect();
    ensure!(
        !selected.is_empty(),
        "filter {:?} matched zero oracle suites",
        filter.as_deref().unwrap_or("")
    );

    run_suites_parallel(&h, &selected)
}

fn run_suites_parallel(h: &Harness, selected: &[SuiteEntry]) -> Result<usize> {
    let total = selected.len();
    let workers = thread::available_parallelism()
        .map_or(4, std::num::NonZeroUsize::get)
        .clamp(1, 8)
        .min(total);
    let next_index = AtomicUsize::new(0);
    let failures: Mutex<Vec<(usize, String)>> = Mutex::new(Vec::new());

    thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    let idx = next_index.fetch_add(1, Ordering::Relaxed);
                    let Some(&(name, func)) = selected.get(idx) else {
                        break;
                    };
                    if let Err(err) =
                        func(h).with_context(|| format!("oracle suite `{name}` failed"))
                        && let Ok(mut list) = failures.lock()
                    {
                        list.push((idx, format!("{err:#}")));
                    }
                }
            });
        }
    });

    let mut failed = failures
        .into_inner()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    failed.sort_by_key(|(idx, _)| *idx);
    if !failed.is_empty() {
        let joined = failed
            .into_iter()
            .map(|(_, msg)| msg)
            .collect::<Vec<_>>()
            .join("\n---\n");
        anyhow::bail!("{joined}");
    }
    Ok(total)
}

/// Temporary `uv` cooldown opt-out while `ty 1.1.0` (`2026-12-03T11:10:27Z`) is inside the 3-day window.
pub(crate) const COOLDOWN_TY_FIXTURE: &str = "\n[tool.uv.exclude-newer-package]\nty = false\n";

/// UTC expiry (`2026-12-06T11:10:27Z`) of the 3-day `uv` cooldown window for `ty 1.1.0`.
const COOLDOWN_TY_EXPIRY_UNIX_SECS: u64 = 1_796_555_427;

const OWNERSHIP_PYPROJECT: &str = "# User top comment must survive\n\
[project]\n\
name = \"owned\"\n\
version = \"0.1.0\"\n\
requires-python = \">=3.14\"\n\
\n\
[tool.custom]\n\
keep_me = \"untouched\"\n\
\n\
[tool.ruff.lint]\n\
extend-select = [\"PYI033\"]\n\
\n\
[tool.ruff.lint.flake8-tidy-imports.banned-api]\n\
\"requests\".msg = \"Use httpx instead.\"\n\
\"pytest.skip\".msg = \"stale arbitrary text from an older doctor\"\n\
\n\
[tool.uv.exclude-newer-package]\n\
ty = false\n\
\n\
[tool.xpd.doctor]\n\
schema = 7\n\
revision = 1\n\
overlays = [\"py314\"]\n\
\n\
[[tool.xpd.doctor.waivers]]\n\
id = \"ruff:S608\"\n\
reason = \"table name is a module constant\"\n";

const PRESERVED_ROOT_LINES: [&str; 5] = [
    "# User top comment must survive",
    "[tool.custom]",
    "keep_me = \"untouched\"",
    "\"requests\".msg = \"Use httpx instead.\"",
    "reason = \"table name is a module constant\"",
];

const LEDGER_FILES: [&str; 4] = [
    "xpd-ledger.sqlite",
    "xpd-ledger.sqlite-wal",
    "xpd-ledger.sqlite-shm",
    "xpd-ledger.sqlite-journal",
];

fn write_ownership_fixture(dir: &Path) -> Result<()> {
    fs::create_dir_all(dir.join("src/owned"))?;
    fs::create_dir_all(dir.join("tests"))?;
    fs::write(
        dir.join("src/owned/__init__.py"),
        "def add(a: int, b: int) -> int:\n    return a + b\n",
    )?;
    fs::write(
        dir.join("tests/test_add.py"),
        "from owned import add\n\n\ndef test_add() -> None:\n    assert add(2, 3) == 5\n",
    )?;
    fs::write(dir.join("pyproject.toml"), OWNERSHIP_PYPROJECT)?;
    Ok(())
}

pub(crate) fn git_common_dir(h: &Harness, dir: &Path) -> Result<PathBuf> {
    let out = h.cmd("git", &["rev-parse", "--git-common-dir"], dir)?;
    ensure!(
        out.status.success(),
        "git rev-parse --git-common-dir failed"
    );
    let raw = String::from_utf8(out.stdout)?;
    Ok(dir.join(raw.trim()))
}

pub(crate) fn ledger_artifacts(common_dir: &Path) -> Vec<PathBuf> {
    LEDGER_FILES
        .iter()
        .map(|name| common_dir.join(name))
        .filter(|path| path.exists())
        .collect()
}

pub(crate) fn tree_digest(root: &Path) -> Result<BTreeMap<String, String>> {
    let mut digest = BTreeMap::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(current) = pending.pop() {
        for entry in fs::read_dir(&current)? {
            let path = entry?.path();
            let rel = path.strip_prefix(root)?.to_string_lossy().into_owned();
            if path.is_dir() {
                digest.insert(format!("{rel}/"), String::new());
                pending.push(path);
            } else {
                digest.insert(rel, sha256_hex(&fs::read(&path)?));
            }
        }
    }
    Ok(digest)
}

pub(crate) fn describe_tree_change(
    before: &BTreeMap<String, String>,
    after: &BTreeMap<String, String>,
) -> Vec<String> {
    let mut changed: Vec<String> = after
        .iter()
        .filter(|(path, hash)| before.get(*path) != Some(*hash))
        .map(|(path, _)| path.clone())
        .collect();
    changed.extend(
        before
            .keys()
            .filter(|path| !after.contains_key(*path))
            .map(|path| format!("{path} (removed)")),
    );
    changed
}

fn case_ownership_baseline_zero_ledger(h: &Harness) -> Result<()> {
    let dir = h.repo("ownership-baseline")?;
    write_ownership_fixture(&dir)?;
    let common_dir = git_common_dir(h, &dir)?;
    let baseline = tree_digest(&dir)?;
    ensure!(
        ledger_artifacts(&common_dir).is_empty(),
        "fresh fixture already holds a durable ledger in {}",
        common_dir.display()
    );

    let read_only: [(&str, &[&str], i32); 5] = [
        ("plan", &["doctor", "--format", "json"], 0),
        ("check", &["doctor", "--check", "--format", "json"], 1),
        ("dump", &["doctor", "--dump-spec"], 0),
        ("audit", &["audit", ".", "--format", "json"], 0),
        (
            "audit-strict",
            &["audit", ".", "--strict-clean", "--format", "json"],
            1,
        ),
    ];
    let mut plan_json = Value::Null;
    for (label, args, expected_exit) in read_only {
        let out = h.xpd(args, &dir)?;
        ensure!(
            out.status.code() == Some(expected_exit),
            "read-only `{label}` expected exit {expected_exit}, got {:?}: {}",
            out.status.code(),
            String::from_utf8_lossy(&out.stderr)
        );
        let json: Value = serde_json::from_slice(&out.stdout)
            .with_context(|| format!("read-only `{label}` emitted invalid JSON"))?;
        let ledgers = ledger_artifacts(&common_dir);
        ensure!(
            ledgers.is_empty(),
            "read-only `{label}` created durable ledger state: {ledgers:?}"
        );
        let changed = describe_tree_change(&baseline, &tree_digest(&dir)?);
        ensure!(
            changed.is_empty(),
            "read-only `{label}` changed project bytes: {changed:?}"
        );
        if label == "plan" {
            plan_json = json;
        }
    }

    verify_plan_ownership(&plan_json)?;

    let candidate_dir = h.repo("ownership-candidate")?;
    write_ownership_fixture(&candidate_dir)?;
    let apply = h.xpd(&["doctor", "--apply", "--format", "json"], &candidate_dir)?;
    ensure!(
        apply.status.success(),
        "ownership candidate --apply failed: {}{}",
        String::from_utf8_lossy(&apply.stdout),
        String::from_utf8_lossy(&apply.stderr)
    );
    let candidate_root = fs::read_to_string(candidate_dir.join("pyproject.toml"))?;
    ensure!(
        !candidate_dir.join("tests/ruff.toml").exists(),
        "single-TOML invariant forbids creating tests/ruff.toml"
    );
    verify_ownership_candidate(&candidate_root)
}

fn verify_plan_ownership(plan: &Value) -> Result<()> {
    let diff = plan["diff"].as_str().context("plan missing diff")?;
    for line in diff
        .lines()
        .filter(|line| line.starts_with('-') && !line.starts_with("---"))
    {
        let removed = line[1..].trim();
        ensure!(
            !PRESERVED_ROOT_LINES.contains(&removed),
            "plan diff removes user-owned line `{removed}`"
        );
    }
    ensure!(
        diff.contains("+select = [\"ALL\"]"),
        "plan diff must converge xpd-owned ruff select = [\"ALL\"]"
    );
    ensure!(
        plan["overlays"]
            .as_array()
            .is_some_and(|items| items.iter().any(|v| v.as_str() == Some("py314"))),
        "plan must keep stored py314 overlay"
    );
    let waivers = plan["waivers"].as_array().context("plan missing waivers")?;
    ensure!(
        waivers.len() == 1
            && waivers[0]["id"].as_str() == Some("ruff:S608")
            && waivers[0]["reason"].as_str() == Some("table name is a module constant"),
        "plan must preserve the explicit S608 waiver and its reason"
    );
    let managed = plan["managed_files"]
        .as_array()
        .context("plan missing managed_files")?;
    ensure!(
        managed
            .iter()
            .any(|f| f["path"].as_str() == Some("tests/conftest.py") && f["before"].is_null()),
        "plan must create managed child guard `tests/conftest.py`"
    );
    ensure!(
        !managed
            .iter()
            .any(|f| f["path"].as_str().is_some_and(|p| p.ends_with("ruff.toml"))),
        "single-TOML invariant forbids planning any ruff.toml file: {managed:?}"
    );
    Ok(())
}

fn verify_ownership_candidate(root: &str) -> Result<()> {
    for line in PRESERVED_ROOT_LINES {
        ensure!(
            root.lines().any(|candidate| candidate.trim() == line),
            "candidate pyproject.toml lost user-owned line `{line}`"
        );
    }
    ensure!(
        root.starts_with("# User top comment must survive\n"),
        "candidate pyproject.toml moved the user top comment"
    );
    ensure!(
        root.contains("overlays = [\"py314\"]"),
        "candidate pyproject.toml lost stored py314 overlay"
    );
    ensure!(
        root.contains("select = [\"ALL\"]"),
        "candidate pyproject.toml missing xpd-owned ruff select = [\"ALL\"]"
    );
    ensure!(
        root.contains("\"requests\".msg = \"Use httpx instead.\""),
        "candidate pyproject.toml lost the custom requests ban"
    );
    Ok(())
}

fn case_preservation_and_convergence(h: &Harness) -> Result<()> {
    let dir = h.repo("preservation")?;
    fs::create_dir_all(dir.join("src/demo"))?;
    fs::create_dir_all(dir.join("tests"))?;
    fs::write(
        dir.join("src/demo/__init__.py"),
        "def add(a: int, b: int) -> int:\n    return a + b\n",
    )?;
    fs::write(
        dir.join("tests/test_add.py"),
        "from demo import add\n\n\ndef test_add() -> None:\n    assert add(2, 3) == 5\n",
    )?;
    fs::write(
        dir.join("pyproject.toml"),
        "# User top comment must survive\n\
[project]\n\
name = \"demo\"\n\
version = \"0.1.0\"\n\
requires-python = \">=3.14\"\n\
\n\
[tool.custom]\n\
keep_me = \"untouched\"\n\
\n\
[tool.ruff.lint.flake8-tidy-imports.banned-api]\n\
\"requests\".msg = \"Use httpx instead.\"\n\
\n\
[tool.uv.exclude-newer-package]\n\
ty = false\n",
    )?;

    let sqlite_path = dir.join(".git/xpd-ledger.sqlite");
    let check_before = h.xpd(&["doctor", "--check", "--format", "json"], &dir)?;
    ensure!(
        check_before.status.code() == Some(1),
        "expected drift exit 1 before apply, got {:?}",
        check_before.status.code()
    );
    ensure!(
        !sqlite_path.exists(),
        "read-only `xpd doctor --check` must not create xpd-ledger.sqlite"
    );

    let audit_before = h.xpd(&["audit", ".", "--strict-clean", "--format", "json"], &dir)?;
    ensure!(
        audit_before.status.code() == Some(1),
        "expected audit --strict-clean exit 1 before apply"
    );
    ensure!(
        !sqlite_path.exists(),
        "read-only `xpd audit` must not create xpd-ledger.sqlite"
    );

    let apply = h.xpd(
        &[
            "doctor",
            "--apply",
            "--overlay",
            "uv-build",
            "--format",
            "json",
        ],
        &dir,
    )?;
    ensure!(
        apply.status.success(),
        "doctor --apply failed: {}{}",
        String::from_utf8_lossy(&apply.stdout),
        String::from_utf8_lossy(&apply.stderr)
    );
    ensure!(
        sqlite_path.is_file(),
        "doctor --apply must persist workflow in xpd-ledger.sqlite"
    );

    verify_preserved_outputs(h, &dir)
}

fn verify_preserved_outputs(h: &Harness, dir: &Path) -> Result<()> {
    let after_toml = fs::read_to_string(dir.join("pyproject.toml"))?;
    ensure!(
        after_toml.contains("# User top comment must survive"),
        "user comment was lost during --apply"
    );
    ensure!(
        after_toml.contains("[tool.custom]") && after_toml.contains("keep_me = \"untouched\""),
        "unrelated [tool.custom] table was lost during --apply"
    );
    ensure!(
        after_toml.contains("\"requests\".msg = \"Use httpx instead.\""),
        "custom banned-api entry was lost during --apply"
    );

    ensure!(
        !dir.join("tests/ruff.toml").exists(),
        "single-TOML invariant forbids creating tests/ruff.toml"
    );
    let conftest = fs::read_to_string(dir.join("tests/conftest.py"))?;
    ensure!(
        conftest.contains("def forbid_monkeypatch")
            && conftest.contains("pytest_collection_modifyitems")
            && conftest.contains("pytest_fixture_setup"),
        "managed tests/conftest.py missing monkeypatch guard"
    );

    let check_after = h.xpd(&["doctor", "--check", "--format", "json"], dir)?;
    ensure!(
        check_after.status.success(),
        "second `xpd doctor --check` must exit 0, got {:?}: {}{}",
        check_after.status.code(),
        String::from_utf8_lossy(&check_after.stdout),
        String::from_utf8_lossy(&check_after.stderr)
    );
    let plan: Value = serde_json::from_slice(&check_after.stdout)?;
    ensure!(
        plan["diff"].as_str() == Some(""),
        "second `xpd doctor --check` must have empty diff"
    );
    Ok(())
}

fn case_overlay_matrix_and_conflicts(h: &Harness) -> Result<()> {
    let dump_lib = h.xpd(
        &["doctor", "--dump-spec", "--overlay", "uv-build,pure-lib"],
        &h.scratch,
    )?;
    ensure!(dump_lib.status.success(), "dump-spec pure-lib failed");
    let lib_json: Value = serde_json::from_slice(&dump_lib.stdout)?;
    let lib_ignores = lib_json["ruff"]["ignore"]
        .as_array()
        .context("missing ruff.ignore")?;
    ensure!(
        !lib_ignores.iter().any(|v| v.as_str() == Some("ANN401")),
        "pure-lib overlay must enforce ANN401"
    );

    let dump_sci = h.xpd(
        &[
            "doctor",
            "--dump-spec",
            "--overlay",
            "scikit-build-core,scientific,bench",
        ],
        &h.scratch,
    )?;
    ensure!(
        dump_sci.status.success(),
        "dump-spec scientific+bench failed"
    );
    let sci_json: Value = serde_json::from_slice(&dump_sci.stdout)?;
    ensure!(
        sci_json["ruff"]["pydocstyle_convention"].as_str() == Some("numpy"),
        "scientific overlay must use numpy pydocstyle convention"
    );
    ensure!(
        !sci_json["bench_hints"].as_array().is_none_or(Vec::is_empty),
        "bench overlay must emit bench_hints"
    );

    let conflict = h.xpd(
        &["doctor", "--dump-spec", "--overlay", "uv-build,maturin"],
        &h.scratch,
    )?;
    ensure!(
        !conflict.status.success(),
        "conflicting backends uv-build + maturin must fail"
    );
    Ok(())
}

fn case_fail_closed_mutations(h: &Harness) -> Result<()> {
    let base = h.repo("mutations-base")?;
    fs::create_dir_all(base.join("src/app"))?;
    fs::create_dir_all(base.join("tests"))?;
    fs::write(
        base.join("src/app/__init__.py"),
        "def ok() -> int:\n    return 1\n",
    )?;
    fs::write(
        base.join("pyproject.toml"),
        dir_base_pyproject_with_ty_cooldown("app"),
    )?;
    let applied = h.xpd(&["doctor", "--apply", "--overlay", "uv-build"], &base)?;
    ensure!(applied.status.success(), "base apply failed");
    let clean_toml = fs::read_to_string(base.join("pyproject.toml"))?;

    let mutations: [(&str, &str, &str); 7] = [
        (
            "bare-type-ignore",
            "src/app/__init__.py",
            "x = 1  # type: ignore\n",
        ),
        (
            "unittest-mock",
            "src/app/__init__.py",
            "import unittest.mock\n",
        ),
        (
            "noconftest",
            "pyproject.toml",
            &clean_toml.replace("\"-ra\"", "\"-ra\", \"--noconftest\""),
        ),
        (
            "blanket-tc",
            "pyproject.toml",
            &clean_toml.replace("\"TC001\"", "\"TC\", \"TC001\""),
        ),
        (
            "weak-exclude-newer",
            "pyproject.toml",
            &clean_toml.replace("exclude-newer = \"3 days\"", "exclude-newer = false"),
        ),
        (
            "missing-uv-pm",
            "pyproject.toml",
            &clean_toml.replace("project = \"uv\"", "project = \"none\""),
        ),
        (
            "reasonless-waiver",
            "pyproject.toml",
            &format!(
                "{clean_toml}\n[[tool.xpd.doctor.waivers]]\nid = \"ruff:S608\"\nreason = \"\"\n"
            ),
        ),
    ];

    for (name, rel, content) in mutations {
        let dir = h.repo(&format!("mut-{name}"))?;
        fs::create_dir_all(dir.join("src/app"))?;
        fs::create_dir_all(dir.join("tests"))?;
        fs::write(
            dir.join("src/app/__init__.py"),
            "def ok() -> int:\n    return 1\n",
        )?;
        fs::write(dir.join("pyproject.toml"), &clean_toml)?;
        fs::copy(
            base.join("tests/conftest.py"),
            dir.join("tests/conftest.py"),
        )?;
        fs::copy(base.join("uv.lock"), dir.join("uv.lock"))?;
        fs::copy(base.join(".python-version"), dir.join(".python-version"))?;
        fs::write(dir.join(rel), content)?;

        let chk = h.xpd(&["doctor", "--check", "--format", "json"], &dir)?;
        ensure!(
            !chk.status.success(),
            "mutation `{name}` must cause `xpd doctor --check` to exit non-zero"
        );
        let aud = h.xpd(&["audit", ".", "--strict-clean", "--format", "json"], &dir)?;
        ensure!(
            !aud.status.success(),
            "mutation `{name}` must cause `xpd audit --strict-clean` to exit non-zero"
        );
    }
    Ok(())
}

fn case_duroxide_rollback_resume_and_debt(h: &Harness) -> Result<()> {
    let dir = h.repo("rollback")?;
    fs::create_dir_all(dir.join("src/broken_lock"))?;
    fs::write(
        dir.join("src/broken_lock/__init__.py"),
        "def ok() -> int:\n    return 1\n",
    )?;
    let initial_toml = "[project]\n\
name = \"broken-lock\"\n\
version = \"0.1.0\"\n\
requires-python = \">=3.14\"\n\
dependencies = [\"nonexistent-package-xpd-rollback-oracle-999999==99.99.99\"]\n";
    fs::write(dir.join("pyproject.toml"), initial_toml)?;
    let before_hash = sha256_hex(initial_toml.as_bytes());

    let failed_apply = h.xpd(
        &[
            "doctor",
            "--apply",
            "--overlay",
            "uv-build",
            "--format",
            "json",
        ],
        &dir,
    )?;
    ensure!(
        !failed_apply.status.success(),
        "fault-injected unresolvable dependency must fail apply"
    );
    let after_hash = sha256_hex(&fs::read(dir.join("pyproject.toml"))?);
    ensure!(
        before_hash == after_hash,
        "rollback must restore exact pre-apply pyproject.toml SHA-256"
    );

    let wf_dir = h.repo("workflow-resume")?;
    fs::create_dir_all(wf_dir.join("src/wf"))?;
    fs::write(
        wf_dir.join("src/wf/__init__.py"),
        "def f() -> int:\n    return 1\n",
    )?;
    fs::write(
        wf_dir.join("pyproject.toml"),
        dir_base_pyproject_with_ty_cooldown("wf"),
    )?;
    let started = h.xpd(
        &[
            "doctor",
            "start",
            "--overlay",
            "uv-build",
            "--format",
            "json",
        ],
        &wf_dir,
    )?;
    ensure!(started.status.success(), "doctor start failed");

    let waived = h.xpd(
        &[
            "doctor",
            "waive",
            "ruff:S608",
            "--reason",
            "table name is a module constant",
            "--format",
            "json",
        ],
        &wf_dir,
    )?;
    ensure!(waived.status.success(), "doctor waive failed");

    let resumed = h.xpd(&["doctor", "resume", "--format", "json"], &wf_dir)?;
    ensure!(
        resumed.status.success(),
        "doctor resume failed: {}{}",
        String::from_utf8_lossy(&resumed.stdout),
        String::from_utf8_lossy(&resumed.stderr)
    );
    let resume_json: Value = serde_json::from_slice(&resumed.stdout)?;
    ensure!(
        resume_json["stage"].as_str() == Some("completed"),
        "expected resumed workflow stage `completed`, got {}",
        resume_json["stage"]
    );

    let audit_debt = h.xpd(
        &["audit", ".", "--fail-on-debt-increase", "--format", "json"],
        &wf_dir,
    )?;
    ensure!(
        audit_debt.status.code() == Some(1),
        "expected `xpd audit --fail-on-debt-increase` exit 1 after new waiver, got {:?}: {}{}",
        audit_debt.status.code(),
        String::from_utf8_lossy(&audit_debt.stdout),
        String::from_utf8_lossy(&audit_debt.stderr)
    );
    Ok(())
}

const LEGACY_PROFILE_BASE: &str = "[project]\n\
name = \"legacy\"\n\
version = \"0.1.0\"\n\
requires-python = \">=3.14\"\n";

const LEGACY_PROFILE_TABLE: &str = "\n\
[tool.xpd.profile]\n\
revision = 7\n\
kind = \"application\"\n\
\n\
[[tool.xpd.profile.exceptions]]\n\
tool = \"ruff\"\n\
id = \"S608\"\n\
reason = \"constant table name\"\n";

const CURRENT_DOCTOR_TABLE: &str = "\n\
[tool.xpd.doctor]\n\
schema = 7\n\
revision = 1\n\
overlays = [\"uv-build\"]\n";

fn write_legacy_profile_fixture(dir: &Path, pyproject: &str) -> Result<()> {
    fs::create_dir_all(dir.join("src/legacy"))?;
    fs::create_dir_all(dir.join("tests"))?;
    fs::write(
        dir.join("src/legacy/__init__.py"),
        "def add(a: int, b: int) -> int:\n    return a + b\n",
    )?;
    fs::write(
        dir.join("tests/test_add.py"),
        "from legacy import add\n\n\ndef test_add() -> None:\n    assert add(2, 3) == 5\n",
    )?;
    fs::write(dir.join("pyproject.toml"), pyproject)?;
    Ok(())
}

fn case_legacy_profile_rejected(h: &Harness) -> Result<()> {
    let variants = [
        (
            "legacy-profile-alone",
            format!("{LEGACY_PROFILE_BASE}{LEGACY_PROFILE_TABLE}"),
        ),
        (
            "legacy-profile-with-doctor",
            format!("{LEGACY_PROFILE_BASE}{CURRENT_DOCTOR_TABLE}{LEGACY_PROFILE_TABLE}"),
        ),
    ];
    for (name, pyproject) in &variants {
        let dir = h.repo(name)?;
        write_legacy_profile_fixture(&dir, pyproject)?;
        verify_legacy_profile_blocks(h, &dir, name)?;
    }

    let control = h.repo("legacy-profile-control")?;
    write_legacy_profile_fixture(
        &control,
        &format!("{LEGACY_PROFILE_BASE}{COOLDOWN_TY_FIXTURE}{CURRENT_DOCTOR_TABLE}"),
    )?;
    let apply = h.xpd(&["doctor", "--apply", "--format", "json"], &control)?;
    ensure!(
        apply.status.success(),
        "legacy-profile control --apply failed: {}{}",
        String::from_utf8_lossy(&apply.stdout),
        String::from_utf8_lossy(&apply.stderr)
    );
    let check = h.xpd(&["doctor", "--check", "--format", "json"], &control)?;
    ensure!(
        check.status.success(),
        "legacy-profile control second --check must exit 0, got {:?}: {}{}",
        check.status.code(),
        String::from_utf8_lossy(&check.stdout),
        String::from_utf8_lossy(&check.stderr)
    );
    let json: Value = serde_json::from_slice(&check.stdout)
        .context("legacy-profile control --check emitted invalid JSON")?;
    ensure!(
        !has_legacy_profile_conflict(&json),
        "valid [tool.xpd.doctor] control must not report xpd:legacy-profile"
    );
    Ok(())
}

fn has_legacy_profile_conflict(plan: &Value) -> bool {
    plan["conflicts"].as_array().is_some_and(|items| {
        items.iter().any(|c| {
            c["severity"].as_str() == Some("blocking")
                && c["message"]
                    .as_str()
                    .is_some_and(|m| m.contains("xpd:legacy-profile"))
        })
    })
}

fn verify_legacy_profile_blocks(h: &Harness, dir: &Path, name: &str) -> Result<()> {
    let pyproject = dir.join("pyproject.toml");
    let before = sha256_hex(&fs::read(&pyproject)?);

    let plan = h.xpd(&["doctor", "--format", "json"], dir)?;
    ensure!(
        plan.status.code() == Some(0),
        "`{name}` plan expected exit 0, got {:?}: {}",
        plan.status.code(),
        String::from_utf8_lossy(&plan.stderr)
    );
    let json: Value = serde_json::from_slice(&plan.stdout)
        .with_context(|| format!("`{name}` plan emitted invalid JSON"))?;
    ensure!(
        json.get("migration").is_none(),
        "`{name}` plan must not emit json['migration'], got {}",
        json["migration"]
    );
    ensure!(
        has_legacy_profile_conflict(&json),
        "`{name}` plan must report a blocking xpd:legacy-profile conflict, got {}",
        json["conflicts"]
    );
    let diff = json["diff"].as_str().context("plan missing diff")?;
    ensure!(
        !diff
            .lines()
            .any(|line| line.starts_with("-[tool.xpd.profile")),
        "`{name}` plan must not delete or translate [tool.xpd.profile]"
    );

    let check = h.xpd(&["doctor", "--check", "--format", "json"], dir)?;
    ensure!(
        check.status.code() == Some(1),
        "`{name}` --check expected exit 1, got {:?}",
        check.status.code()
    );

    let apply = h.xpd(&["doctor", "--apply", "--format", "json"], dir)?;
    ensure!(
        !apply.status.success(),
        "`{name}` --apply must refuse while [tool.xpd.profile] exists"
    );
    let after = sha256_hex(&fs::read(&pyproject)?);
    ensure!(
        before == after,
        "`{name}` refused --apply changed pyproject.toml ({before} -> {after})"
    );
    Ok(())
}

const DOCTOR_TABLE_COMMENT: &str = "# doctor overlays chosen by hand";

const WAIVER_COMMENT: &str = "# reviewed waiver";

fn stale_doctor_table(version_keys: &str) -> String {
    format!(
        "\n{DOCTOR_TABLE_COMMENT}\n[tool.xpd.doctor]\n{version_keys}overlays = [\"uv-build\"]\n\n[[tool.xpd.doctor.waivers]]\n{WAIVER_COMMENT}\nid = \"ruff:S608\"\nreason = \"table name is a module constant\"\n"
    )
}

fn ensure_no_version_fields(label: &str, json: &Value) -> Result<()> {
    for key in ["schema", "revision"] {
        ensure!(
            json.get(key).is_none(),
            "{label} must not emit doctor `{key}`, got {}",
            json[key]
        );
    }
    Ok(())
}

pub(crate) fn has_blocking_change(plan: &Value, id: &str) -> bool {
    plan["changes"].as_array().is_some_and(|items| {
        items
            .iter()
            .any(|c| c["id"].as_str() == Some(id) && c["severity"].as_str() == Some("blocking"))
    })
}

fn has_unknown_doctor_key_conflict(plan: &Value) -> bool {
    plan["conflicts"].as_array().is_some_and(|items| {
        items.iter().any(|c| {
            c["severity"].as_str() == Some("blocking")
                && c["message"]
                    .as_str()
                    .is_some_and(|m| m.contains("xpd:unknown-doctor-key") && m.contains("foo"))
        })
    })
}

pub(crate) fn xpd_json(
    h: &Harness,
    dir: &Path,
    args: &[&str],
    expected_exit: i32,
) -> Result<Value> {
    let out = h.xpd(args, dir)?;
    ensure!(
        out.status.code() == Some(expected_exit),
        "`xpd {}` in {} expected exit {expected_exit}, got {:?}: {}{}",
        args.join(" "),
        dir.display(),
        out.status.code(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout)
        .with_context(|| format!("`xpd {}` emitted invalid JSON", args.join(" ")))
}

fn doctor_table_keys(pyproject: &str) -> Result<Vec<String>> {
    let doc: toml_edit::DocumentMut = pyproject.parse().context("cannot parse pyproject.toml")?;
    let table = doc["tool"]["xpd"]["doctor"]
        .as_table_like()
        .context("pyproject.toml lacks [tool.xpd.doctor]")?;
    Ok(table.iter().map(|(key, _)| key.to_owned()).collect())
}

fn case_schema_free_doctor_table(h: &Harness) -> Result<()> {
    let absent = h.repo("schema-free-absent")?;
    write_legacy_profile_fixture(
        &absent,
        &format!("{LEGACY_PROFILE_BASE}{COOLDOWN_TY_FIXTURE}"),
    )?;
    let plan = xpd_json(h, &absent, &["doctor", "--format", "json"], 0)?;
    ensure_no_version_fields("absent-table plan JSON", &plan)?;
    let spec = xpd_json(h, &absent, &["doctor", "--dump-spec"], 0)?;
    ensure_no_version_fields("--dump-spec", &spec)?;
    let audit = xpd_json(h, &absent, &["audit", ".", "--format", "json"], 0)?;
    ensure!(
        audit["doctor"].is_object(),
        "audit JSON must embed a doctor summary, got {}",
        audit["doctor"]
    );
    ensure_no_version_fields("audit doctor summary", &audit["doctor"])?;
    xpd_json(h, &absent, &["doctor", "--apply", "--format", "json"], 0)?;
    let keys = doctor_table_keys(&fs::read_to_string(absent.join("pyproject.toml"))?)?;
    ensure!(
        keys == ["overlays"],
        "absent-table --apply must write only overlays, got keys {keys:?}"
    );
    xpd_json(h, &absent, &["doctor", "--check", "--format", "json"], 0)?;

    let stale_variants = [
        ("schema-free-schema6", "schema = 6\n"),
        ("schema-free-schema7", "schema = 7\nrevision = 1\n"),
        ("schema-free-arbitrary", "schema = 913\nrevision = 42\n"),
    ];
    for (name, version_keys) in stale_variants {
        let dir = h.repo(name)?;
        let pyproject = format!(
            "{LEGACY_PROFILE_BASE}{COOLDOWN_TY_FIXTURE}{}",
            stale_doctor_table(version_keys)
        );
        write_legacy_profile_fixture(&dir, &pyproject)?;
        let plan = xpd_json(h, &dir, &["doctor", "--format", "json"], 0)?;
        ensure_no_version_fields(&format!("`{name}` plan JSON"), &plan)?;
        ensure!(
            has_blocking_change(&plan, "xpd:doctor-table"),
            "`{name}` plan must report blocking xpd:doctor-table drift, got {}",
            plan["changes"]
        );
        xpd_json(h, &dir, &["doctor", "--check", "--format", "json"], 1)?;
        xpd_json(h, &dir, &["doctor", "--apply", "--format", "json"], 0)?;
        let after = fs::read_to_string(dir.join("pyproject.toml"))?;
        let keys = doctor_table_keys(&after)?;
        ensure!(
            keys == ["overlays", "waivers"],
            "`{name}` --apply must strip schema/revision and keep overlays and waivers, got keys {keys:?}"
        );
        for kept in [
            DOCTOR_TABLE_COMMENT,
            WAIVER_COMMENT,
            "overlays = [\"uv-build\"]",
            "reason = \"table name is a module constant\"",
        ] {
            ensure!(
                after.lines().any(|line| line.trim() == kept),
                "`{name}` --apply dropped user line `{kept}`"
            );
        }
        let rerun = xpd_json(h, &dir, &["doctor", "--check", "--format", "json"], 0)?;
        ensure!(
            !has_blocking_change(&rerun, "xpd:doctor-table"),
            "`{name}` run 2 must converge without xpd:doctor-table drift"
        );
    }

    let unknown = h.repo("schema-free-unknown-key")?;
    let pyproject = format!("{LEGACY_PROFILE_BASE}{}", stale_doctor_table("foo = 1\n"));
    write_legacy_profile_fixture(&unknown, &pyproject)?;
    let path = unknown.join("pyproject.toml");
    let before = sha256_hex(&fs::read(&path)?);
    let plan = xpd_json(h, &unknown, &["doctor", "--format", "json"], 0)?;
    ensure!(
        has_unknown_doctor_key_conflict(&plan),
        "foo = 1 must report a blocking xpd:unknown-doctor-key conflict, got {}",
        plan["conflicts"]
    );
    xpd_json(h, &unknown, &["doctor", "--check", "--format", "json"], 1)?;
    let apply = h.xpd(&["doctor", "--apply", "--format", "json"], &unknown)?;
    ensure!(
        !apply.status.success(),
        "--apply must refuse while [tool.xpd.doctor] holds unknown key foo"
    );
    let after = sha256_hex(&fs::read(&path)?);
    ensure!(
        before == after,
        "refused --apply on foo = 1 changed pyproject.toml ({before} -> {after})"
    );
    Ok(())
}

pub(crate) fn has_conflict_matching(plan: &Value, needle: &str) -> bool {
    plan["conflicts"].as_array().is_some_and(|items| {
        items.iter().any(|c| {
            c["severity"].as_str() == Some("blocking")
                && c["message"].as_str().is_some_and(|m| m.contains(needle))
        })
    })
}

pub(crate) fn has_change_id(plan: &Value, id: &str) -> bool {
    plan["changes"]
        .as_array()
        .is_some_and(|items| items.iter().any(|c| c["id"].as_str() == Some(id)))
}

fn verify_legacy_ini_options_blocks(h: &Harness, dir: &Path, name: &str) -> Result<()> {
    let path = dir.join("pyproject.toml");
    let before = sha256_hex(&fs::read(&path)?);
    let plan = xpd_json(h, dir, &["doctor", "--format", "json"], 0)?;
    ensure!(
        has_conflict_matching(&plan, "pytest:legacy-ini-options"),
        "`{name}` must report blocking pytest:legacy-ini-options conflict, got {}",
        plan["conflicts"]
    );
    ensure!(
        !plan["changes"].as_array().is_some_and(|items| {
            items.iter().any(|c| {
                c["path"].as_str() == Some("tool.pytest.ini_options")
                    || c["id"]
                        .as_str()
                        .is_some_and(|id| id.contains("native-toml"))
            })
        }),
        "`{name}` must not emit legacy ini_options migration change, got {}",
        plan["changes"]
    );
    let diff = plan["diff"].as_str().context("plan missing diff")?;
    ensure!(
        !diff
            .lines()
            .any(|line| line.starts_with("-[tool.pytest.ini_options")),
        "`{name}` must not delete or translate [tool.pytest.ini_options]"
    );
    xpd_json(h, dir, &["doctor", "--check", "--format", "json"], 1)?;
    let apply = h.xpd(&["doctor", "--apply", "--format", "json"], dir)?;
    ensure!(
        !apply.status.success(),
        "`{name}` --apply must refuse while [tool.pytest.ini_options] exists"
    );
    let after = sha256_hex(&fs::read(&path)?);
    ensure!(
        before == after,
        "`{name}` refused --apply changed pyproject.toml ({before} -> {after})"
    );
    Ok(())
}

fn case_legacy_pytest_ini_options_rejected(h: &Harness) -> Result<()> {
    let ini_block = "\n[tool.pytest.ini_options]\naddopts = \"-ra\"\n";

    let dir_a = h.repo("legacy-ini-with-tests")?;
    write_legacy_profile_fixture(&dir_a, &format!("{LEGACY_PROFILE_BASE}{ini_block}"))?;
    verify_legacy_ini_options_blocks(h, &dir_a, "ini-with-tests")?;

    let dir_b = h.repo("legacy-ini-no-tests")?;
    fs::create_dir_all(dir_b.join("src/notests"))?;
    fs::write(
        dir_b.join("src/notests/__init__.py"),
        "def ok() -> int:\n    return 1\n",
    )?;
    fs::write(
        dir_b.join("pyproject.toml"),
        format!("{LEGACY_PROFILE_BASE}{ini_block}"),
    )?;
    verify_legacy_ini_options_blocks(h, &dir_b, "ini-without-tests")?;

    let dir_c = h.repo("legacy-ini-alongside-native")?;
    write_legacy_profile_fixture(
        &dir_c,
        &format!("{LEGACY_PROFILE_BASE}\n[tool.pytest]\nminversion = \"9.2\"\n{ini_block}"),
    )?;
    verify_legacy_ini_options_blocks(h, &dir_c, "ini-alongside-native")?;

    let control = h.repo("native-pytest-control")?;
    write_legacy_profile_fixture(
        &control,
        &format!("{LEGACY_PROFILE_BASE}\n[tool.pytest]\nminversion = \"9.2\"\n"),
    )?;
    let plan = xpd_json(h, &control, &["doctor", "--format", "json"], 0)?;
    ensure!(
        !has_conflict_matching(&plan, "pytest:legacy-ini-options"),
        "native-only [tool.pytest] control must not report pytest:legacy-ini-options"
    );
    ensure!(
        !plan["changes"].as_array().is_some_and(|items| {
            items.iter().any(|c| {
                c["path"].as_str() == Some("tool.pytest.ini_options")
                    || c["id"]
                        .as_str()
                        .is_some_and(|id| id.contains("native-toml"))
            })
        }),
        "native-only [tool.pytest] control must not emit ini_options migration change"
    );
    Ok(())
}

fn parsed_exclude_newer_package(pyproject: &str) -> Result<Option<BTreeMap<String, String>>> {
    let doc: toml_edit::DocumentMut = pyproject.parse().context("cannot parse pyproject.toml")?;
    let Some(tbl) = doc
        .get("tool")
        .and_then(|t| t.get("uv"))
        .and_then(|u| u.get("exclude-newer-package"))
        .and_then(toml_edit::Item::as_table_like)
    else {
        return Ok(None);
    };
    let mut map = BTreeMap::new();
    for (k, v) in tbl.iter() {
        map.insert(k.to_owned(), v.to_string().trim().to_owned());
    }
    Ok(Some(map))
}

fn verify_tool_only_exclude_newer_preserved(
    h: &Harness,
    name: &str,
    pyproject: &str,
    expected: Option<&BTreeMap<String, String>>,
) -> Result<()> {
    let dir = h.repo(name)?;
    fs::write(
        dir.join("tool.py"),
        "# /// script\n# requires-python = \">=3.14\"\n# dependencies = []\n# ///\nprint(1)\n",
    )?;
    fs::write(dir.join("pyproject.toml"), pyproject)?;
    for pass in [1, 2] {
        xpd_json(h, &dir, &["doctor", "--apply", "--format", "json"], 0)
            .with_context(|| format!("{name} apply pass {pass}"))?;
        let parsed =
            parsed_exclude_newer_package(&fs::read_to_string(dir.join("pyproject.toml"))?)?;
        ensure!(
            parsed.as_ref() == expected,
            "{name} pass {pass} altered exclude-newer-package: {parsed:?} != {expected:?}"
        );
    }
    Ok(())
}

fn has_exclude_newer_pkg_change(plan: &Value) -> bool {
    plan["changes"].as_array().is_some_and(|items| {
        items.iter().any(|c| {
            c["id"]
                .as_str()
                .is_some_and(|id| id.contains("exclude-newer-package"))
                || c["path"]
                    .as_str()
                    .is_some_and(|p| p.contains("exclude-newer-package"))
        })
    })
}

fn case_exclude_newer_package_user_owned(h: &Harness) -> Result<()> {
    let pkg_absent = h.repo("excl-pkg-absent")?;
    write_legacy_profile_fixture(&pkg_absent, LEGACY_PROFILE_BASE)?;
    let plan = xpd_json(h, &pkg_absent, &["doctor", "--format", "json"], 0)?;
    ensure!(
        !has_exclude_newer_pkg_change(&plan),
        "absent exclude-newer-package must never plan any override change, got {}",
        plan["changes"]
    );
    let diff = plan["diff"].as_str().context("plan missing diff")?;
    ensure!(
        !diff.contains("exclude-newer-package"),
        "absent exclude-newer-package diff must not inject table: {diff}"
    );
    verify_tool_only_exclude_newer_preserved(
        h,
        "excl-script-absent",
        "[tool.ruff]\nline-length = 100\n",
        None,
    )?;

    let pkg_user_ty = h.repo("excl-pkg-user-ty")?;
    write_legacy_profile_fixture(
        &pkg_user_ty,
        &format!("{LEGACY_PROFILE_BASE}\n[tool.uv.exclude-newer-package]\nty = false\n"),
    )?;
    let mut expected_ty = BTreeMap::new();
    expected_ty.insert("ty".to_owned(), "false".to_owned());
    for pass in [1, 2] {
        let plan = xpd_json(h, &pkg_user_ty, &["doctor", "--format", "json"], 0)?;
        ensure!(
            !has_exclude_newer_pkg_change(&plan),
            "user ty=false pass {pass} must not plan any exclude-newer-package change"
        );
        xpd_json(
            h,
            &pkg_user_ty,
            &["doctor", "--apply", "--format", "json"],
            0,
        )
        .with_context(|| format!("user ty=false apply pass {pass}"))?;
        let parsed =
            parsed_exclude_newer_package(&fs::read_to_string(pkg_user_ty.join("pyproject.toml"))?)?;
        ensure!(
            parsed.as_ref() == Some(&expected_ty),
            "user ty=false pass {pass} altered exclude-newer-package: {parsed:?}"
        );
    }
    xpd_json(
        h,
        &pkg_user_ty,
        &["doctor", "--check", "--format", "json"],
        0,
    )?;

    let mut expected_foo = BTreeMap::new();
    expected_foo.insert("foo".to_owned(), "\"2026-01-01T00:00:00Z\"".to_owned());
    verify_tool_only_exclude_newer_preserved(
        h,
        "excl-script-other-pkg",
        "[tool.uv.exclude-newer-package]\nfoo = \"2026-01-01T00:00:00Z\"\n",
        Some(&expected_foo),
    )?;

    let pkg_other_plan = h.repo("excl-pkg-other-cutoff")?;
    write_legacy_profile_fixture(
        &pkg_other_plan,
        &format!(
            "{LEGACY_PROFILE_BASE}\n[tool.uv.exclude-newer-package]\nfoo = \"2026-01-01T00:00:00Z\"\n"
        ),
    )?;
    let plan_other = xpd_json(h, &pkg_other_plan, &["doctor", "--format", "json"], 0)?;
    ensure!(
        !has_exclude_newer_pkg_change(&plan_other),
        "other-cutoff packaged plan must not plan any exclude-newer-package change"
    );
    let diff_other = plan_other["diff"].as_str().context("plan missing diff")?;
    ensure!(
        !diff_other.contains("exclude-newer-package"),
        "other-cutoff packaged plan diff must not touch exclude-newer-package: {diff_other}"
    );
    Ok(())
}

fn verify_u57_spec_parity(h: &Harness) -> Result<()> {
    let core = xpd_json(h, &h.scratch, &["doctor", "--dump-spec"], 0)?;
    ensure!(
        core["pins"]["ruff"].as_str() == Some("0.17.6")
            && core["pins"]["ty"].as_str() == Some("1.1.0")
            && core["pins"]["pytest"].as_str() == Some("9.2.0")
            && core["ty"]["return_type_inference"].is_null()
            && core["ruff"]["banned_api"]["typing.cast"].is_string()
            && core["ruff"]["banned_api"].get("pytest.skip").is_none(),
        "core dump-spec regressed protected pins, pure-python boundary, or banned-api"
    );
    let core_ignore: Vec<&str> = core["ruff"]["ignore"]
        .as_array()
        .context("core ruff.ignore")?
        .iter()
        .filter_map(Value::as_str)
        .collect();
    for expected in ["ANN401", "TC001", "TC002", "TC003"] {
        ensure!(
            core_ignore.contains(&expected),
            "core ruff.ignore missing {expected}"
        );
    }
    for protected in [
        "TC004", "TC005", "PGH003", "PYI010", "PYI033", "RUF045", "RUF100",
    ] {
        ensure!(
            !core_ignore.contains(&protected),
            "core ruff.ignore must not ignore protected rule {protected}"
        );
    }
    let lb = xpd_json(
        h,
        &h.scratch,
        &["doctor", "--dump-spec", "--overlay", "legacy-baseline"],
        0,
    )?;
    ensure!(
        lb["ty"]["baseline"].as_str() == Some("ty-baseline.json"),
        "legacy-baseline spec missing default baseline"
    );
    let pb = xpd_json(
        h,
        &h.scratch,
        &["doctor", "--dump-spec", "--overlay", "perf,bench"],
        0,
    )?;
    ensure!(
        pb["packaging"]["extra_groups"]["perf"]
            .as_array()
            .is_some_and(|a| a.len() == 4)
            && pb["packaging"]["extra_groups"]["bench"]
                .as_array()
                .is_some_and(|a| a.len() == 4),
        "perf/bench dependency group counts regressed"
    );
    let pure_py = xpd_json(
        h,
        &h.scratch,
        &["doctor", "--dump-spec", "--overlay", "pure-python"],
        0,
    )?;
    ensure!(
        pure_py["ty"]["return_type_inference"].as_str() == Some("always"),
        "pure-python overlay missing return_type_inference = always"
    );
    Ok(())
}

fn seed_unrelated_files(dir: &Path) -> Result<Vec<(String, String)>> {
    let unrelated = [
        (".editorconfig", "root = true\n"),
        (".github/workflows/ci.yml", "name: ci\n"),
        (".pre-commit-config.yaml", "repos: []\n"),
        ("mypy.ini", "[mypy]\nstrict = true\n"),
    ];
    let mut hashes = Vec::new();
    for (rel, body) in unrelated {
        let path = dir.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&path, body)?;
        hashes.push((rel.to_owned(), sha256_hex(body.as_bytes())));
    }
    Ok(hashes)
}

fn case_u57_convergence_parity_and_write_surface(h: &Harness) -> Result<()> {
    verify_u57_spec_parity(h)?;

    let pkg = h.repo("u57-pkg-write-surface")?;
    write_legacy_profile_fixture(&pkg, &format!("{LEGACY_PROFILE_BASE}{COOLDOWN_TY_FIXTURE}"))?;
    fs::write(pkg.join(".python-version"), "3.14\n")?;
    let unrelated_pkg = seed_unrelated_files(&pkg)?;
    let common_pkg = git_common_dir(h, &pkg)?;

    let plan = xpd_json(h, &pkg, &["doctor", "--format", "json"], 0)?;
    ensure!(
        !plan["overlays"]
            .as_array()
            .is_some_and(|o| o.iter().any(|v| v.as_str() == Some("pure-python"))),
        "Core package must not auto-enable pure-python"
    );
    ensure!(
        ledger_artifacts(&common_pkg).is_empty(),
        "read-only plan created durable ledger"
    );

    xpd_json(h, &pkg, &["doctor", "--apply", "--format", "json"], 0)?;
    for (rel, expected_hash) in &unrelated_pkg {
        let actual = sha256_hex(&fs::read(pkg.join(rel))?);
        ensure!(
            actual == *expected_hash,
            "package --apply mutated unrelated file `{rel}`"
        );
    }
    let after_first = tree_digest(&pkg)?;
    xpd_json(h, &pkg, &["doctor", "--apply", "--format", "json"], 0)?;
    let changed_second: Vec<String> = describe_tree_change(&after_first, &tree_digest(&pkg)?)
        .into_iter()
        .filter(|p| !p.starts_with(".git/"))
        .collect();
    ensure!(
        changed_second.is_empty(),
        "second package --apply changed project bytes: {changed_second:?}"
    );
    xpd_json(h, &pkg, &["doctor", "--check", "--format", "json"], 0)?;

    let script = h.repo("u57-script-write-surface")?;
    fs::write(
        script.join("tool.py"),
        "# /// script\n# requires-python = \">=3.14\"\n# dependencies = []\n# ///\nprint(1)\n",
    )?;
    fs::write(
        script.join("pyproject.toml"),
        "[tool.ty.project-manager]\nproject = \"uv\"\n",
    )?;
    let unrelated_script = seed_unrelated_files(&script)?;
    xpd_json(h, &script, &["doctor", "--apply", "--format", "json"], 0)?;
    for (rel, expected_hash) in &unrelated_script {
        let actual = sha256_hex(&fs::read(script.join(rel))?);
        ensure!(
            actual == *expected_hash,
            "script --apply mutated unrelated file `{rel}`"
        );
    }
    ensure!(
        !script.join("uv.lock").exists(),
        "tool-only PEP 723 script apply must not create root uv.lock"
    );
    let script_after_first = tree_digest(&script)?;
    xpd_json(h, &script, &["doctor", "--apply", "--format", "json"], 0)?;
    let script_changed: Vec<String> =
        describe_tree_change(&script_after_first, &tree_digest(&script)?)
            .into_iter()
            .filter(|p| !p.starts_with(".git/"))
            .collect();
    ensure!(
        script_changed.is_empty(),
        "second script --apply changed project bytes: {script_changed:?}"
    );
    let script_replan = xpd_json(h, &script, &["doctor", "--format", "json"], 0)?;
    ensure!(
        script_replan["diff"].as_str() == Some(""),
        "converged script replan must have empty diff: {}",
        script_replan["diff"]
    );
    Ok(())
}

fn dir_base_pyproject_with_ty_cooldown(name: &str) -> String {
    format!(
        "[project]\nname = \"{name}\"\nversion = \"0.1.0\"\nrequires-python = \">=3.14\"\n{COOLDOWN_TY_FIXTURE}"
    )
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}
