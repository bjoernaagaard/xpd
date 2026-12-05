//! Live verification probe and transactional workflow rollback oracles (U47-U54).

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use anyhow::{Context, Result, ensure};
use serde_json::Value;
use toml_edit::DocumentMut;

use crate::{
    COOLDOWN_TY_FIXTURE, Harness, SuiteEntry, describe_tree_change, sha256_hex, tree_digest,
};

pub(crate) fn suites() -> Vec<SuiteEntry> {
    vec![
        ("verify_u47_ruff_formatter_stdin", case_u47_formatter_stdin),
        (
            "verify_u47_ruff_formatter_conflict",
            case_u47_formatter_conflict,
        ),
        (
            "verify_u47_ruff_formatter_classes",
            case_u47_formatter_classes,
        ),
        ("verify_u48_ruff_host_fix", case_u48_host_fix),
        ("verify_u48_ruff_host_precedence", case_u48_host_precedence),
        (
            "verify_u49_tool_only_root_lock",
            case_u49_tool_only_root_lock,
        ),
        ("verify_u49_sidecar_inventory", case_u49_sidecar_inventory),
        ("verify_u49_missing_sidecar", case_u49_missing_sidecar),
        ("verify_u49_ty_nonzero_exit", case_u49_ty_nonzero_exit),
        ("verify_u49_ty_config_warnings", case_u49_ty_config_warnings),
        (
            "verify_u50_pytest_custom_testpaths",
            case_u50_custom_testpaths,
        ),
        ("verify_u50_pytest_isolated", case_u50_isolated),
        ("verify_u51_uv_audit_online", case_u51_audit_online),
        ("verify_u51_offline_skipped", case_u51_offline_skipped),
        ("verify_u52_ty_config_verify", case_u52_ty_config_verify),
        ("verify_u53_existing_lock_rollback", case_u53_existing_lock),
        ("verify_u53_absent_lock_rollback", case_u53_absent_lock),
        ("verify_u53_refresh_success", case_u53_refresh_success),
        (
            "verify_u54_rollback_failure_persisted",
            case_u54_rollback_failure,
        ),
    ]
}

/// Ruff config pulled in through `[tool.ruff].extend`, enabling the formatter-hostile `COM812`.
const COM812_BASE: &str = "[lint]\nextend-select = [\"COM812\"]\n";

/// Keeps the `extend`ed base config authoritative: the waiver stops `lint.ignore` from absorbing `COM812`.
const RUFF_BASE_EXTEND: &str = "\n[tool.ruff]\nextend = \"ruff-base.toml\"\n\n[[tool.xpd.doctor.waivers]]\nid = \"ruff:lint.ignore\"\nreason = \"oracle keeps the extended base Ruff config authoritative\"\n";

/// Invalid `[tool.ty]` key that survives planning but fails every live `ty check`.
const BOGUS_TY_ENVIRONMENT: &str = "\n[tool.ty.environment]\nbogus = 1\n";

/// Locked PEP 723 script with no third-party dependencies.
const SCRIPT_NO_DEPS: &str =
    "# /// script\n# requires-python = \">=3.14\"\n# dependencies = []\n# ///\nprint(1)\n";

/// The same script after a dependency change that makes its sidecar lock stale.
const SCRIPT_WITH_SIX: &str =
    "# /// script\n# requires-python = \">=3.14\"\n# dependencies = [\"six\"]\n# ///\nprint(1)\n";

/// Tool-only pyproject managing PEP 723 scripts through uv.
const TOOL_ONLY_PYPROJECT: &str = "[tool.ty.project-manager]\nscript = \"uv\"\n";

fn harness_env(h: &Harness, cmd: &mut Command) {
    for (key, _) in env::vars_os() {
        if key.to_string_lossy().starts_with("GIT_") {
            cmd.env_remove(&key);
        }
    }
    cmd.env("XDG_CONFIG_HOME", &h.xdg);
    cmd.env("UV_CACHE_DIR", &h.uv_cache);
    cmd.env("UV_LOCKED", "1");
}

/// `xpd` command in `dir` with the harness environment; callers add args and env overrides.
fn xpd_command(h: &Harness, dir: &Path) -> Command {
    let mut cmd = Command::new(&h.xpd);
    cmd.current_dir(dir);
    harness_env(h, &mut cmd);
    cmd
}

fn run(cmd: &mut Command, label: &str) -> Result<Output> {
    cmd.output()
        .with_context(|| format!("{label}: cannot execute {cmd:?}"))
}

fn out_text(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

fn json_exit(out: &Output, expected: i32, label: &str) -> Result<Value> {
    ensure!(
        out.status.code() == Some(expected),
        "{label}: expected exit {expected}, got {:?}: {}",
        out.status.code(),
        out_text(out)
    );
    serde_json::from_slice(&out.stdout).with_context(|| format!("{label}: invalid JSON"))
}

fn xpd_args(h: &Harness, dir: &Path, args: &[&str], expected: i32, label: &str) -> Result<Value> {
    let out = run(xpd_command(h, dir).args(args), label)?;
    json_exit(&out, expected, label)
}

fn check_json(h: &Harness, dir: &Path, expected: i32, label: &str) -> Result<Value> {
    xpd_args(
        h,
        dir,
        &["doctor", "--check", "--format", "json"],
        expected,
        label,
    )
}

fn plan_json(h: &Harness, dir: &Path, label: &str) -> Result<Value> {
    xpd_args(h, dir, &["doctor", "--format", "json"], 0, label)
}

fn apply_json(h: &Harness, dir: &Path, expected: i32, label: &str) -> Result<Value> {
    xpd_args(
        h,
        dir,
        &["doctor", "--apply", "--format", "json"],
        expected,
        label,
    )
}

/// `(severity, message)` of every conflict whose message starts with `prefix`.
fn findings(plan: &Value, prefix: &str) -> Vec<(String, String)> {
    plan["conflicts"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|c| {
                    let message = c["message"].as_str()?;
                    message.starts_with(prefix).then(|| {
                        (
                            c["severity"].as_str().unwrap_or_default().to_owned(),
                            message.to_owned(),
                        )
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn unverified(plan: &Value) -> Vec<String> {
    plan["probes"]["unverified"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default()
}

fn packaged_repo(h: &Harness, name: &str, extra: &str) -> Result<PathBuf> {
    let dir = h.repo(name)?;
    let pkg = name.replace('-', "_");
    fs::create_dir_all(dir.join("src").join(&pkg))?;
    fs::create_dir_all(dir.join("tests"))?;
    fs::write(
        dir.join("src").join(&pkg).join("__init__.py"),
        "def add(a: int, b: int) -> int:\n    return a + b\n",
    )?;
    fs::write(
        dir.join("tests/test_add.py"),
        format!("from {pkg} import add\n\n\ndef test_add() -> None:\n    assert add(2, 3) == 5\n"),
    )?;
    fs::write(
        dir.join("pyproject.toml"),
        format!(
            "[project]\nname = \"{name}\"\nversion = \"0.1.0\"\nrequires-python = \">=3.14\"\n{COOLDOWN_TY_FIXTURE}{extra}"
        ),
    )?;
    Ok(dir)
}

fn converged_repo(h: &Harness, name: &str, extra: &str) -> Result<PathBuf> {
    let dir = packaged_repo(h, name, extra)?;
    let state = apply_json(h, &dir, 0, &format!("{name} apply"))?;
    ensure!(
        state["stage"].as_str() == Some("completed"),
        "{name}: apply must complete, got {state}"
    );
    Ok(dir)
}

fn com812_repo(h: &Harness, name: &str, base: &str) -> Result<PathBuf> {
    let dir = packaged_repo(h, name, RUFF_BASE_EXTEND)?;
    fs::write(dir.join("ruff-base.toml"), base)?;
    Ok(dir)
}

fn edit_pyproject(dir: &Path, edit: impl FnOnce(&mut DocumentMut)) -> Result<()> {
    let path = dir.join("pyproject.toml");
    let mut doc: DocumentMut = fs::read_to_string(&path)?.parse()?;
    edit(&mut doc);
    fs::write(&path, doc.to_string())?;
    Ok(())
}

fn file_hash(path: &Path) -> Option<String> {
    fs::read(path).ok().map(|bytes| sha256_hex(&bytes))
}

/// Runs a real tool in `dir` with the harness cache and isolated XDG, without `UV_LOCKED`.
fn tool(h: &Harness, dir: &Path, program: &str, args: &[&str]) -> Result<Output> {
    let mut cmd = Command::new(program);
    cmd.args(args).current_dir(dir);
    harness_env(h, &mut cmd);
    cmd.env_remove("UV_LOCKED");
    run(&mut cmd, program)
}

fn lock_script(h: &Harness, dir: &Path, script: &str) -> Result<()> {
    let out = tool(h, dir, "uv", &["lock", "--script", script, "-q"])?;
    ensure!(
        out.status.success(),
        "uv lock --script {script} failed: {}",
        out_text(&out)
    );
    Ok(())
}

fn lock_hashes(dir: &Path) -> Result<BTreeMap<String, String>> {
    Ok(tree_digest(dir)?
        .into_iter()
        .filter(|(path, _)| {
            !path.starts_with(".git") && (path == "uv.lock" || path.ends_with(".py.lock"))
        })
        .collect())
}

/// One `xpd` run paused at a gdb breakpoint while `shell` mutates the fixture.
#[derive(Debug)]
struct GdbBarrier<'a> {
    breakpoint: &'a str,
    skip_hits: u32,
    shell: String,
}

/// Runs `xpd` under gdb, executes the barrier shell at the breakpoint, and returns xpd's exit code.
fn xpd_under_gdb(
    h: &Harness,
    dir: &Path,
    args: &[&str],
    barrier: &GdbBarrier<'_>,
) -> Result<(i32, String)> {
    let mut cmd = Command::new("gdb");
    cmd.current_dir(dir);
    harness_env(h, &mut cmd);
    let break_cmd = format!("break {}", barrier.breakpoint);
    let ignore_cmd = format!("ignore 1 {}", barrier.skip_hits);
    let shell_cmd = format!("shell {}", barrier.shell);
    cmd.args(["-q", "-batch", "-nx", "-iex", "set debuginfod enabled off"]);
    for step in [
        "set startup-with-shell off",
        "set pagination off",
        "handle SIGPIPE nostop noprint pass",
        &break_cmd,
        &ignore_cmd,
        "run",
        &shell_cmd,
        "delete",
        "continue",
    ] {
        cmd.args(["-ex", step]);
    }
    cmd.arg("--args").arg(&h.xpd).args(args);
    let out = run(&mut cmd, "gdb")?;
    let transcript = out_text(&out);
    ensure!(
        transcript.contains("Breakpoint 1, ") && transcript.contains(barrier.breakpoint),
        "gdb never paused xpd at `{}`: {transcript}",
        barrier.breakpoint
    );
    let code = gdb_exit_code(&transcript)
        .with_context(|| format!("gdb transcript lacks the inferior exit status: {transcript}"))?;
    Ok((code, transcript))
}

/// Parses gdb's `[Inferior 1 (process N) exited ...]` line; gdb prints the code in octal.
fn gdb_exit_code(transcript: &str) -> Option<i32> {
    if transcript.contains("exited normally]") {
        return Some(0);
    }
    let tail = transcript.split("exited with code ").nth(1)?;
    let digits: String = tail.chars().take_while(char::is_ascii_digit).collect();
    i32::from_str_radix(&digits, 8).ok()
}

fn doctor_status(h: &Harness, dir: &Path, label: &str) -> Result<Value> {
    xpd_args(h, dir, &["doctor", "status", "--format", "json"], 0, label)
}

fn case_u47_formatter_stdin(h: &Harness) -> Result<()> {
    let dir = packaged_repo(h, "u47-syntax", "")?;
    let broken = dir.join("src/u47_syntax/broken.py");
    fs::write(&broken, "def broken(:\n")?;
    let whole = tool(h, &dir, "ruff", &["format", "--check", "--no-cache"])?;
    ensure!(
        whole.status.code() == Some(2),
        "positive control: whole-tree `ruff format --check` must exit 2 on `def broken(:`, got {:?}: {}",
        whole.status.code(),
        out_text(&whole)
    );
    let plan = plan_json(h, &dir, "u47 syntax plan")?;
    ensure!(
        findings(&plan, "ruff:format").is_empty(),
        "stdin formatter probe must ignore repository source syntax, got {:?}",
        findings(&plan, "ruff:format")
    );
    let state = apply_json(h, &dir, 0, "u47 syntax apply")?;
    ensure!(
        state["stage"].as_str() == Some("completed") && state["error"].is_null(),
        "source syntax error must not roll back apply, got {state}"
    );
    ensure!(
        fs::read_to_string(&broken)? == "def broken(:\n",
        "apply must keep broken.py bytes"
    );
    let check = check_json(h, &dir, 1, "u47 syntax check")?;
    ensure!(
        findings(&check, "ruff:format").is_empty(),
        "converged syntax fixture must have zero formatter findings in --check, got {:?}",
        findings(&check, "ruff:format")
    );
    Ok(())
}

fn case_u47_formatter_conflict(h: &Harness) -> Result<()> {
    let dir = com812_repo(h, "u47-com812", COM812_BASE)?;
    let pyproject = fs::read(dir.join("pyproject.toml"))?;
    let plan = plan_json(h, &dir, "u47 com812 plan")?;
    let conflict = findings(&plan, "ruff:format-conflict");
    ensure!(
        conflict.len() == 1 && conflict[0].0 == "blocking" && conflict[0].1.contains("COM812"),
        "COM812 enabled through `extend` must block as one formatter conflict, got {conflict:?}"
    );
    ensure!(
        plan["conflicts"]
            .as_array()
            .is_some_and(|items| items.iter().all(|c| c["severity"] != "blocking"
                || c["message"]
                    .as_str()
                    .is_some_and(|m| m.starts_with("ruff:format-conflict")))),
        "the formatter conflict must be the only blocking conflict, got {}",
        plan["conflicts"]
    );
    let state = apply_json(h, &dir, 1, "u47 com812 apply")?;
    ensure!(
        state["stage"].as_str() == Some("rolled-back")
            && state["error"]
                .as_str()
                .is_some_and(|e| e.contains("ruff:format-conflict")),
        "COM812 conflict must roll back apply in ACT_VERIFY, got {state}"
    );
    ensure!(
        fs::read(dir.join("pyproject.toml"))? == pyproject && !dir.join("uv.lock").exists(),
        "rolled-back COM812 apply must restore pyproject.toml bytes and remove the new uv.lock"
    );
    let control = packaged_repo(
        h,
        "u47-com812-control",
        "\n[tool.ruff]\nextend = \"ruff-base.toml\"\n",
    )?;
    fs::write(control.join("ruff-base.toml"), COM812_BASE)?;
    let state = apply_json(h, &control, 0, "u47 clean control apply")?;
    let clean = plan_json(h, &control, "u47 com812 clean control")?;
    ensure!(
        findings(&clean, "ruff:format").is_empty(),
        "control whose unwaived `lint.ignore` absorbs COM812 must have zero formatter findings, got {:?}",
        findings(&clean, "ruff:format")
    );
    ensure!(
        state["stage"].as_str() == Some("completed"),
        "clean control apply must complete, got {state}"
    );
    Ok(())
}

fn case_u47_formatter_classes(h: &Harness) -> Result<()> {
    let unknown = com812_repo(h, "u47-unknown-option", "[lint]\nbogus = 1\n")?;
    let plan = plan_json(h, &unknown, "u47 unknown option plan")?;
    let error = findings(&plan, "ruff:format-error");
    ensure!(
        error.len() == 1 && error[0].0 == "blocking" && error[0].1.contains("bogus"),
        "unknown Ruff option must block the formatter probe with its stderr, got {error:?}"
    );

    let warning_base =
        "[lint]\nextend-select = [\"Q000\"]\n\n[lint.flake8-quotes]\ninline-quotes = \"single\"\n";
    let warned = com812_repo(h, "u47-format-warning", warning_base)?;
    let plan = plan_json(h, &warned, "u47 unrelated warning plan")?;
    let advice = findings(&plan, "ruff:format-warning");
    ensure!(
        advice.len() == 1 && advice[0].0 == "advisory" && advice[0].1.contains("inline-quotes"),
        "unrelated formatter warning must be one advisory finding, got {advice:?}"
    );
    ensure!(
        findings(&plan, "ruff:format-conflict").is_empty()
            && findings(&plan, "ruff:format-error").is_empty(),
        "unrelated formatter warning must not block the formatter probe"
    );

    let missing = packaged_repo(h, "u47-missing-ruff", "")?;
    let path = "/usr/bin:/bin";
    ensure!(
        env::split_paths(OsStr::new(path)).all(|d| !d.join("ruff").exists()),
        "precondition: `{path}` must not contain ruff"
    );
    let out = run(
        xpd_command(h, &missing)
            .args(["doctor", "--format", "json"])
            .env("PATH", path),
        "u47 missing ruff plan",
    )?;
    let plan = json_exit(&out, 0, "u47 missing ruff plan")?;
    let skipped = unverified(&plan);
    ensure!(
        skipped
            .iter()
            .any(|u| u.starts_with("ruff format probe unverified: ruff not found")),
        "missing Ruff must leave the formatter probe unverified, got {skipped:?}"
    );
    ensure!(
        findings(&plan, "ruff:format").is_empty(),
        "missing Ruff must never produce a formatter verdict"
    );
    Ok(())
}

/// Disposable host config tree standing in for the incoming `XDG_CONFIG_HOME` and `HOME`.
#[derive(Debug)]
struct HostDirs {
    xdg: PathBuf,
    home: PathBuf,
}

/// Whether a host case exports `XDG_CONFIG_HOME` or leaves Ruff to fall back to `HOME`.
#[derive(Debug, Clone, Copy)]
enum HostXdg {
    Exported,
    Unset,
}

fn host_dirs(h: &Harness, name: &str, files: &[(&str, String)]) -> Result<HostDirs> {
    let base = h.scratch.join(name);
    let _ = fs::remove_dir_all(&base);
    let dirs = HostDirs {
        xdg: base.join("xdg"),
        home: base.join("home"),
    };
    fs::create_dir_all(dirs.xdg.join("ruff"))?;
    fs::create_dir_all(dirs.home.join(".config/ruff"))?;
    for (rel, text) in files {
        let path = base.join(rel);
        fs::create_dir_all(path.parent().context("host file has no parent")?)?;
        fs::write(path, text)?;
    }
    Ok(dirs)
}

/// Points Ruff's user-config discovery at the fixture: XDG when exported, else a disposable `HOME`.
fn host_env(cmd: &mut Command, dirs: &HostDirs, xdg: HostXdg) {
    match xdg {
        HostXdg::Exported => cmd.env("XDG_CONFIG_HOME", &dirs.xdg),
        HostXdg::Unset => cmd.env_remove("XDG_CONFIG_HOME").env("HOME", &dirs.home),
    };
}

/// Ruff's own verdict for the host: `(fix, settings path)` from a non-project dir with `_probe.py`.
fn host_reference(h: &Harness, dirs: &HostDirs, xdg: HostXdg) -> Result<(bool, Option<String>)> {
    let probe_dir = dirs
        .home
        .parent()
        .context("host dir has no parent")?
        .join("probe");
    fs::create_dir_all(&probe_dir)?;
    fs::write(probe_dir.join("_probe.py"), "")?;
    let mut cmd = Command::new("ruff");
    cmd.current_dir(&probe_dir)
        .args(["check", "--no-cache", "--show-settings", "_probe.py"]);
    harness_env(h, &mut cmd);
    host_env(&mut cmd, dirs, xdg);
    let out = run(&mut cmd, "reference ruff")?;
    ensure!(
        out.status.success(),
        "reference ruff failed: {}",
        out_text(&out)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let fix = stdout.lines().any(|line| line.trim_end() == "fix = true");
    let path = stdout
        .lines()
        .find_map(|line| line.strip_prefix("Settings path: "))
        .map(|raw| raw.trim().trim_matches('"').to_owned());
    Ok((fix, path))
}

fn host_plan(h: &Harness, dir: &Path, dirs: &HostDirs, xdg: HostXdg, label: &str) -> Result<Value> {
    let mut cmd = xpd_command(h, dir);
    cmd.args(["doctor", "--format", "json"]);
    host_env(&mut cmd, dirs, xdg);
    json_exit(&run(&mut cmd, label)?, 0, label)
}

/// Every probe outcome except the host advisory, which must not move when host config changes.
fn project_probe_view(plan: &Value) -> (Vec<String>, Vec<String>) {
    let project: Vec<String> = plan["conflicts"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|c| c["message"].as_str())
                .filter(|m| !m.starts_with("ruff:host-fix"))
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    (project, unverified(plan))
}

fn case_u48_host_fix(h: &Harness) -> Result<()> {
    let dirs = host_dirs(
        h,
        "u48-host-true",
        &[("xdg/ruff/ruff.toml", "fix = true\n".to_owned())],
    )?;
    let before = tree_digest(&dirs.xdg)?;
    let dir = packaged_repo(h, "u48-host-apply", "")?;
    let mut apply = xpd_command(h, &dir);
    apply.args(["doctor", "--apply", "--format", "json"]);
    host_env(&mut apply, &dirs, HostXdg::Exported);
    let state = json_exit(&run(&mut apply, "u48 apply")?, 0, "u48 apply")?;
    ensure!(
        state["stage"].as_str() == Some("completed"),
        "host fix = true must not block apply, got {state}"
    );
    let mut check = xpd_command(h, &dir);
    check.args(["doctor", "--check", "--format", "json"]);
    host_env(&mut check, &dirs, HostXdg::Exported);
    let json = json_exit(&run(&mut check, "u48 check")?, 0, "u48 check")?;
    let advice = findings(&json, "ruff:host-fix");
    let expected_path = dirs.xdg.join("ruff/ruff.toml").display().to_string();
    ensure!(
        advice.len() == 1 && advice[0].0 == "advisory" && advice[0].1.contains(&expected_path),
        "host fix = true must yield exactly one advisory naming {expected_path}, got {advice:?}"
    );
    let mut text = xpd_command(h, &dir);
    text.args(["doctor", "--check", "--format", "text"]);
    host_env(&mut text, &dirs, HostXdg::Exported);
    let text_out = run(&mut text, "u48 text check")?;
    let rendered = out_text(&text_out);
    ensure!(
        text_out.status.code() == Some(0)
            && rendered
                .lines()
                .any(|l| l.contains("[ADVICE]") && l.contains("ruff:host-fix")),
        "text --check must exit 0 and render the host advice as [ADVICE]: {rendered}"
    );
    ensure!(
        describe_tree_change(&before, &tree_digest(&dirs.xdg)?).is_empty(),
        "host Ruff config must stay untouched"
    );
    Ok(())
}

/// One host-config precedence case: fixture name, XDG mode, and `(relative path, contents)` files.
type HostCase = (&'static str, HostXdg, Vec<(&'static str, String)>);

fn precedence_cases(root: &Path) -> Vec<HostCase> {
    let base = root
        .join("u48-prec-extend-true/base.toml")
        .display()
        .to_string();
    let override_base = root
        .join("u48-prec-extend-override/base.toml")
        .display()
        .to_string();
    vec![
        ("u48-prec-none", HostXdg::Exported, vec![]),
        (
            "u48-prec-ruff-true",
            HostXdg::Exported,
            vec![("xdg/ruff/ruff.toml", "fix = true\n".to_owned())],
        ),
        (
            "u48-prec-ruff-false",
            HostXdg::Exported,
            vec![("xdg/ruff/ruff.toml", "fix = false\n".to_owned())],
        ),
        (
            "u48-prec-pyproject-true",
            HostXdg::Exported,
            vec![(
                "xdg/ruff/pyproject.toml",
                "[tool.ruff]\nfix = true\n".to_owned(),
            )],
        ),
        (
            "u48-prec-ruff-over-pyproject",
            HostXdg::Exported,
            vec![
                (
                    "xdg/ruff/pyproject.toml",
                    "[tool.ruff]\nfix = true\n".to_owned(),
                ),
                ("xdg/ruff/ruff.toml", "fix = false\n".to_owned()),
            ],
        ),
        (
            "u48-prec-dot-ruff-wins",
            HostXdg::Exported,
            vec![
                (
                    "xdg/ruff/pyproject.toml",
                    "[tool.ruff]\nfix = false\n".to_owned(),
                ),
                ("xdg/ruff/ruff.toml", "fix = false\n".to_owned()),
                ("xdg/ruff/.ruff.toml", "fix = true\n".to_owned()),
            ],
        ),
        (
            "u48-prec-extend-true",
            HostXdg::Exported,
            vec![
                ("base.toml", "fix = true\n".to_owned()),
                ("xdg/ruff/ruff.toml", format!("extend = \"{base}\"\n")),
            ],
        ),
        (
            "u48-prec-extend-override",
            HostXdg::Exported,
            vec![
                ("base.toml", "fix = true\n".to_owned()),
                (
                    "xdg/ruff/ruff.toml",
                    format!("extend = \"{override_base}\"\nfix = false\n"),
                ),
            ],
        ),
        (
            "u48-prec-home-fallback",
            HostXdg::Unset,
            vec![("home/.config/ruff/ruff.toml", "fix = true\n".to_owned())],
        ),
    ]
}

fn case_u48_host_precedence(h: &Harness) -> Result<()> {
    let dir = converged_repo(h, "u48-prec-project", "")?;
    let mut baseline: Option<(Vec<String>, Vec<String>)> = None;
    let mut enabled_cases = 0;
    for (name, xdg, files) in precedence_cases(&h.scratch) {
        let dirs = host_dirs(h, name, &files)?;
        let (fix, settings_path) = host_reference(h, &dirs, xdg)?;
        let plan = host_plan(h, &dir, &dirs, xdg, name)?;
        let advice = findings(&plan, "ruff:host-fix");
        if fix {
            enabled_cases += 1;
            let path =
                settings_path.with_context(|| format!("{name}: ruff printed no settings path"))?;
            ensure!(
                advice.len() == 1 && advice[0].0 == "advisory" && advice[0].1.contains(&path),
                "{name}: Ruff resolved fix = true from {path}; expected one advisory naming it, got {advice:?}"
            );
        } else {
            ensure!(
                advice.is_empty(),
                "{name}: Ruff resolved fix = false; expected zero host advisories, got {advice:?}"
            );
        }
        let view = project_probe_view(&plan);
        match &baseline {
            Some(first) => ensure!(
                *first == view,
                "{name}: project probe results moved with host config: {first:?} vs {view:?}"
            ),
            None => baseline = Some(view),
        }
    }
    ensure!(
        enabled_cases == 5,
        "precedence matrix must hold exactly five fix = true winners, got {enabled_cases}"
    );
    Ok(())
}

fn tool_only_repo(h: &Harness, name: &str, scripts: &[(&str, &str)]) -> Result<PathBuf> {
    let dir = h.repo(name)?;
    fs::write(dir.join("pyproject.toml"), TOOL_ONLY_PYPROJECT)?;
    for (rel, text) in scripts {
        let path = dir.join(rel);
        fs::create_dir_all(path.parent().context("script has no parent")?)?;
        fs::write(path, text)?;
    }
    let state = apply_json(h, &dir, 0, &format!("{name} apply"))?;
    ensure!(
        state["stage"].as_str() == Some("completed"),
        "{name}: tool-only apply must complete, got {state}"
    );
    Ok(dir)
}

fn has_missing_lock_finding(plan: &Value) -> bool {
    !findings(plan, "missing `uv.lock`").is_empty()
}

fn case_u49_tool_only_root_lock(h: &Harness) -> Result<()> {
    let tool_only = tool_only_repo(h, "u49-tool-only", &[("run.py", SCRIPT_NO_DEPS)])?;
    lock_script(h, &tool_only, "run.py")?;
    let check = check_json(h, &tool_only, 0, "u49 tool-only check")?;
    ensure!(
        !has_missing_lock_finding(&check) && !tool_only.join("uv.lock").exists(),
        "tool-only script project must not require a root uv.lock, got {}",
        check["conflicts"]
    );

    let packaged = converged_repo(h, "u49-packaged-lock", "")?;
    fs::remove_file(packaged.join("uv.lock"))?;
    let unlocked = check_json(h, &packaged, 1, "u49 unlocked packaged check")?;
    ensure!(
        has_missing_lock_finding(&unlocked),
        "packaged project without uv.lock must report it, got {}",
        unlocked["conflicts"]
    );
    let relock = tool(h, &packaged, "uv", &["lock", "-q"])?;
    ensure!(
        relock.status.success(),
        "uv lock failed: {}",
        out_text(&relock)
    );
    fs::create_dir_all(packaged.join("tools"))?;
    fs::write(packaged.join("tools/job.py"), SCRIPT_NO_DEPS)?;
    lock_script(h, &packaged, "tools/job.py")?;
    let locks = lock_hashes(&packaged)?;
    ensure!(
        locks.len() == 2,
        "mixed fixture must hold root and script locks, got {locks:?}"
    );
    let locked = check_json(h, &packaged, 0, "u49 relocked mixed check")?;
    ensure!(
        findings(&locked, "ty:lock-mutated").is_empty() && lock_hashes(&packaged)? == locks,
        "mixed root and script locks must survive `ty check` byte-identical, got {}",
        locked["conflicts"]
    );
    Ok(())
}

fn case_u49_sidecar_inventory(h: &Harness) -> Result<()> {
    let dir = tool_only_repo(
        h,
        "u49-sidecars",
        &[
            ("top.py", SCRIPT_NO_DEPS),
            ("tools/a/run.py", SCRIPT_NO_DEPS),
        ],
    )?;
    lock_script(h, &dir, "top.py")?;
    lock_script(h, &dir, "tools/a/run.py")?;
    let locks = lock_hashes(&dir)?;
    ensure!(
        locks.len() == 2,
        "two sidecar locks expected, got {locks:?}"
    );
    check_json(h, &dir, 0, "u49 locked sidecars check")?;
    ensure!(
        lock_hashes(&dir)? == locks,
        "clean check must not touch sidecars"
    );

    fs::write(dir.join("tools/a/run.py"), SCRIPT_WITH_SIX)?;
    let stale = check_json(h, &dir, 1, "u49 stale sidecar check")?;
    let failed = findings(&stale, "ty:check-failed");
    ensure!(
        failed.iter().any(|(_, m)| m.contains("run.py.lock")),
        "stale nested sidecar must fail ty under UV_LOCKED=1, got {failed:?}"
    );
    ensure!(
        findings(&stale, "ty:lock-mutated").is_empty() && lock_hashes(&dir)? == locks,
        "stale sidecar must never be rewritten by the probe"
    );
    fs::write(dir.join("tools/a/run.py"), SCRIPT_NO_DEPS)?;

    let target = dir.join("tools/a/run.py.lock");
    let (code, transcript) = xpd_under_gdb(
        h,
        &dir,
        &["doctor", "--check", "--format", "json"],
        &GdbBarrier {
            breakpoint: "xpd::doctor::verify::post_ty_lock_inventory",
            skip_hits: 0,
            shell: format!(
                "printf '# mutated before post-inventory\\n' >> '{}'",
                target.display()
            ),
        },
    )?;
    ensure!(
        code == 1
            && transcript
                .contains("ty:lock-mutated: `UV_LOCKED=1 ty check` changed `tools/a/run.py.lock`"),
        "nested sidecar mutated after ty exit must block naming it (exit {code}): {transcript}"
    );
    Ok(())
}

fn case_u49_missing_sidecar(h: &Harness) -> Result<()> {
    let dir = tool_only_repo(
        h,
        "u49-missing",
        &[
            ("a.py", SCRIPT_NO_DEPS),
            ("scripts/b.py", SCRIPT_NO_DEPS),
            ("plain.py", "VALUE = 1\n"),
        ],
    )?;
    lock_script(h, &dir, "a.py")?;
    let mixed = check_json(h, &dir, 1, "u49 mixed sidecar check")?;
    let missing = findings(&mixed, "ty:missing-script-lock");
    ensure!(
        missing.len() == 1 && missing[0].1.contains("run `uv lock --script scripts/b.py`"),
        "only the unlocked nested script must be reported with its actual path, got {missing:?}"
    );
    ensure!(
        !dir.join("scripts/b.py.lock").exists(),
        "the probe must report the missing sidecar without creating it"
    );
    fs::remove_file(dir.join("a.py.lock"))?;
    let none = check_json(h, &dir, 1, "u49 unlocked scripts check")?;
    let reported: BTreeSet<String> = findings(&none, "ty:missing-script-lock")
        .into_iter()
        .map(|(_, m)| m)
        .collect();
    ensure!(
        reported.len() == 2
            && reported
                .iter()
                .any(|m| m.contains("uv lock --script a.py`"))
            && reported
                .iter()
                .any(|m| m.contains("uv lock --script scripts/b.py`"))
            && !reported.iter().any(|m| m.contains("plain.py")),
        "both scripts and never the plain module must be reported, got {reported:?}"
    );
    ensure!(
        lock_hashes(&dir)?.is_empty(),
        "unlocked check must create zero locks"
    );
    lock_script(h, &dir, "a.py")?;
    lock_script(h, &dir, "scripts/b.py")?;
    check_json(h, &dir, 0, "u49 fully locked scripts check")?;

    let packaged = converged_repo(h, "u49-packaged-missing-sidecar", "")?;
    fs::create_dir_all(packaged.join("scripts"))?;
    fs::write(packaged.join("scripts/helper.py"), SCRIPT_NO_DEPS)?;
    let pkg_missing = check_json(h, &packaged, 1, "u49 packaged unlocked script check")?;
    let pkg_findings = findings(&pkg_missing, "ty:missing-script-lock");
    ensure!(
        pkg_findings.len() == 1
            && pkg_findings[0]
                .1
                .contains("run `uv lock --script scripts/helper.py`"),
        "packaged repo with unlocked PEP 723 script must block with ty:missing-script-lock, got {pkg_findings:?}"
    );
    lock_script(h, &packaged, "scripts/helper.py")?;
    check_json(h, &packaged, 0, "u49 packaged locked script check")?;
    Ok(())
}

fn case_u49_ty_nonzero_exit(h: &Harness) -> Result<()> {
    let dir = converged_repo(h, "u49-ty-nonzero", "")?;
    let original = fs::read(dir.join("pyproject.toml"))?;
    edit_pyproject(&dir, |doc| {
        doc["project"]["dependencies"] = toml_edit::value(toml_edit::Array::from_iter(["six"]));
    })?;
    let stale = check_json(h, &dir, 1, "u49 stale locked dependency check")?;
    let failed = findings(&stale, "ty:check-failed");
    ensure!(
        failed.len() == 1 && failed[0].1.contains("needs to be updated"),
        "stale locked dependency must block ty, got {failed:?}"
    );
    ensure!(
        ["invalid", "unknown", "error["]
            .iter()
            .all(|needle| !failed[0].1.contains(needle)),
        "prerequisite: this real failure output lacks every legacy filter substring: {}",
        failed[0].1
    );
    fs::write(dir.join("pyproject.toml"), &original)?;
    edit_pyproject(&dir, |doc| {
        doc["tool"]["ty"]["environment"]["bogus"] = toml_edit::value(1);
    })?;
    let invalid = check_json(h, &dir, 1, "u49 invalid ty config check")?;
    ensure!(
        findings(&invalid, "ty:check-failed")
            .iter()
            .any(|(_, m)| m.contains("bogus")),
        "invalid ty configuration must block with ty's own output, got {}",
        invalid["conflicts"]
    );
    Ok(())
}

fn live_ty(h: &Harness, dir: &Path) -> Result<Output> {
    tool(
        h,
        dir,
        "uv",
        &[
            "run",
            "--locked",
            "--isolated",
            "ty",
            "check",
            "--output-format",
            "concise",
        ],
    )
}

/// Unlocked packaged project without tests: bare ty exits 0 yet warns `project-manager`.
fn verify_project_manager_warning(h: &Harness) -> Result<()> {
    let dir = packaged_repo(h, "u49-ty-project-manager", "")?;
    fs::remove_dir_all(dir.join("tests"))?;
    let state = apply_json(h, &dir, 0, "u49 project-manager apply")?;
    ensure!(
        state["stage"].as_str() == Some("completed"),
        "apply must complete, got {state}"
    );
    fs::remove_file(dir.join("uv.lock"))?;
    let direct = tool(h, &dir, "ty", &["check", "--output-format", "concise"])?;
    ensure!(
        direct.status.success() && out_text(&direct).contains("warning[project-manager]"),
        "prerequisite: bare ty must exit 0 with warning[project-manager]: {}",
        out_text(&direct)
    );
    let unlocked = check_json(h, &dir, 1, "u49 project-manager check")?;
    ensure!(
        findings(&unlocked, "ty:config-diagnostic")
            .iter()
            .any(|(_, m)| m.contains("warning[project-manager]")),
        "exit-0 project-manager warning must block, got {}",
        unlocked["conflicts"]
    );
    Ok(())
}

fn case_u49_ty_config_warnings(h: &Harness) -> Result<()> {
    let dir = converged_repo(h, "u49-ty-warnings", "")?;
    let original = fs::read(dir.join("pyproject.toml"))?;
    for (code, key) in [
        ("renamed-rule", "unresolved-attribute"),
        ("unknown-rule", "not-a-rule"),
    ] {
        edit_pyproject(&dir, |doc| {
            doc["tool"]["ty"]["rules"][key] = toml_edit::value("warn");
        })?;
        let direct = live_ty(h, &dir)?;
        let text = out_text(&direct);
        ensure!(
            text.contains(&format!("warning[{code}]")),
            "live ty must emit warning[{code}]: {text}"
        );
        ensure!(
            code != "renamed-rule" || direct.status.success(),
            "renamed-rule must be a real exit-0 warning, got {:?}: {text}",
            direct.status.code()
        );
        let check = check_json(h, &dir, 1, &format!("u49 {code} check"))?;
        ensure!(
            findings(&check, "ty:config-diagnostic")
                .iter()
                .any(|(s, m)| s == "blocking" && m.contains(&format!("warning[{code}]"))),
            "{code} must block as a ty config diagnostic, got {}",
            check["conflicts"]
        );
        fs::write(dir.join("pyproject.toml"), &original)?;
    }
    verify_project_manager_warning(h)?;
    fs::write(
        dir.join("src/u49_ty_warnings/maybe.py"),
        "def pick(flag: int) -> int:\n    if flag:\n        value = 1\n    return value\n",
    )?;
    let direct = live_ty(h, &dir)?;
    ensure!(
        direct.status.success()
            && out_text(&direct).contains("warning[possibly-unresolved-reference]"),
        "control must emit a real exit-0 source advisory: {}",
        out_text(&direct)
    );
    let clean = check_json(h, &dir, 0, "u49 source advisory control")?;
    ensure!(
        findings(&clean, "ty:").is_empty(),
        "source-only advisories must stay non-blocking, got {}",
        clean["conflicts"]
    );
    Ok(())
}

fn case_u50_custom_testpaths(h: &Harness) -> Result<()> {
    let dir = packaged_repo(
        h,
        "u50-testpaths",
        "\n[tool.pytest]\ntestpaths = [\"integration\"]\n",
    )?;
    fs::remove_dir_all(dir.join("tests"))?;
    fs::create_dir_all(dir.join("integration"))?;
    fs::write(
        dir.join("integration/test_ok.py"),
        "def test_ok() -> None:\n    assert True\n",
    )?;
    let state = apply_json(h, &dir, 0, "u50 testpaths apply")?;
    ensure!(
        state["stage"].as_str() == Some("completed")
            && !dir.join("tests").exists()
            && !dir.join("e2e").exists(),
        "custom testpaths fixture must converge without tests/ or e2e/, got {state}"
    );
    check_json(h, &dir, 0, "u50 clean custom testpaths check")?;
    fs::write(
        dir.join("integration/test_broken.py"),
        "def test_broken(:\n    pass\n",
    )?;
    let broken = check_json(h, &dir, 1, "u50 broken custom testpath check")?;
    ensure!(
        findings(&broken, "`uv run --locked --isolated")
            .iter()
            .any(|(s, m)| s == "blocking" && m.contains("pytest --collect-only")),
        "collection error under [tool.pytest].testpaths must block, got {}",
        broken["conflicts"]
    );
    Ok(())
}

/// Collection-time tracer: records `sys.prefix`, the imported package path, and ancestor argv.
const TRACE_MODULE: &str = r#"import json
import os
import sys
from pathlib import Path


def _ancestors(pid: int, depth: int) -> list[list[str]]:
    chain: list[list[str]] = []
    for _ in range(depth):
        status = Path(f"/proc/{pid}/status").read_text()
        pid = int(next(line.split()[1] for line in status.splitlines() if line.startswith("PPid:")))
        if pid <= 1:
            break
        raw = Path(f"/proc/{pid}/cmdline").read_bytes()
        chain.append([part.decode() for part in raw.split(b"\0") if part])
    return chain


TRACE = os.environ.get("XPD_U50_TRACE")
if TRACE:
    module: str | None = None
__IMPORT__
    Path(TRACE).write_text(
        json.dumps({"prefix": sys.prefix, "module": module, "ancestors": _ancestors(os.getpid(), 4)})
    )


def test_trace() -> None:
    assert True
"#;

fn trace_module(package: Option<&str>) -> String {
    let import = package.map_or_else(String::new, |pkg| {
        format!("    import {pkg} as target\n\n    module = target.__file__\n")
    });
    TRACE_MODULE.replace("__IMPORT__\n", &import)
}

/// SHA-256 of the manifest, lock, and every `.venv` entry that a read-only probe must preserve.
fn preserved_inventory(dir: &Path) -> Result<BTreeMap<String, String>> {
    let mut inventory: BTreeMap<String, String> = tree_digest(&dir.join(".venv"))?
        .into_iter()
        .map(|(path, hash)| (format!(".venv/{path}"), hash))
        .collect();
    for file in ["pyproject.toml", "uv.lock"] {
        inventory.insert(
            file.to_owned(),
            file_hash(&dir.join(file)).unwrap_or_default(),
        );
    }
    Ok(inventory)
}

fn traced_check(h: &Harness, dir: &Path, label: &str, expected: i32) -> Result<Value> {
    let trace = h.scratch.join(format!("{label}-trace.json"));
    let _ = fs::remove_file(&trace);
    let out = run(
        xpd_command(h, dir)
            .args(["doctor", "--check", "--format", "json"])
            .env("XPD_U50_TRACE", &trace),
        label,
    )?;
    json_exit(&out, expected, label)?;
    serde_json::from_slice(&fs::read(&trace).with_context(|| format!("{label}: pytest never ran"))?)
        .with_context(|| format!("{label}: invalid trace"))
}

fn launcher_argv(trace: &Value) -> Vec<String> {
    trace["ancestors"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_array)
        .map(|argv| {
            argv.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .find(|argv| argv.iter().any(|a| a == "run") && argv.iter().any(|a| a == "pytest"))
        .unwrap_or_default()
}

fn make_venv(h: &Harness, dir: &Path) -> Result<()> {
    let out = tool(h, dir, "uv", &["venv", ".venv", "-q"])?;
    ensure!(out.status.success(), "uv venv failed: {}", out_text(&out));
    Ok(())
}

fn ensure_isolated_prefix(trace: &Value, dir: &Path, label: &str) -> Result<()> {
    let prefix = PathBuf::from(trace["prefix"].as_str().context("trace lacks prefix")?);
    let venv = dir.join(".venv").canonicalize()?;
    ensure!(
        !prefix.starts_with(&venv) && !prefix.starts_with(dir.join(".venv")),
        "{label}: pytest ran inside the project .venv: {}",
        prefix.display()
    );
    Ok(())
}

fn case_u50_isolated(h: &Harness) -> Result<()> {
    let built = converged_repo(h, "u50-isolated-build", "")?;
    fs::write(
        built.join("tests/test_trace.py"),
        trace_module(Some("u50_isolated_build")),
    )?;
    make_venv(h, &built)?;
    let before = preserved_inventory(&built)?;
    let trace = traced_check(h, &built, "u50-build", 0)?;
    let changed = describe_tree_change(&before, &preserved_inventory(&built)?);
    ensure!(changed.is_empty(), "u50-build: probe changed {changed:?}");
    ensure_isolated_prefix(&trace, &built, "u50-build")?;
    let module = trace["module"].as_str().unwrap_or_default();
    ensure!(
        module.contains("site-packages") && !module.starts_with(&*built.to_string_lossy()),
        "non-editable collection must import the installed package, got {module}"
    );
    let argv = launcher_argv(&trace);
    ensure!(
        ["--locked", "--isolated", "--no-editable"]
            .iter()
            .all(|flag| argv.iter().any(|a| a == flag)),
        "build-system project must collect via `uv run --locked --isolated --no-editable`, got {argv:?}"
    );

    let virt = h.repo("u50-isolated-virtual")?;
    fs::create_dir_all(virt.join("tests"))?;
    fs::write(virt.join("tests/test_trace.py"), trace_module(None))?;
    fs::write(
        virt.join("pyproject.toml"),
        format!(
            "[project]\nname = \"u50-virtual\"\nversion = \"0.1.0\"\nrequires-python = \">=3.14\"\ndependencies = []\n\n[dependency-groups]\ndev = [\"pytest>=9.2.0\"]\n{COOLDOWN_TY_FIXTURE}"
        ),
    )?;
    let locked = tool(h, &virt, "uv", &["lock", "-q"])?;
    ensure!(
        locked.status.success(),
        "uv lock failed: {}",
        out_text(&locked)
    );
    make_venv(h, &virt)?;
    let before = preserved_inventory(&virt)?;
    let trace = traced_check(h, &virt, "u50-virtual", 1)?;
    let changed = describe_tree_change(&before, &preserved_inventory(&virt)?);
    ensure!(changed.is_empty(), "u50-virtual: probe changed {changed:?}");
    ensure_isolated_prefix(&trace, &virt, "u50-virtual")?;
    let argv = launcher_argv(&trace);
    ensure!(
        argv.iter().any(|a| a == "--isolated") && !argv.iter().any(|a| a == "--no-editable"),
        "project without [build-system] must collect with --isolated and without --no-editable, got {argv:?}"
    );
    Ok(())
}

type AuditKey = (String, String, String);

fn direct_audit(h: &Harness, dir: &Path) -> Result<BTreeSet<AuditKey>> {
    let out = tool(
        h,
        dir,
        "uv",
        &["audit", "--locked", "--output-format", "json"],
    )?;
    let json: Value = serde_json::from_slice(&out.stdout)
        .with_context(|| format!("direct uv audit printed no JSON: {}", out_text(&out)))?;
    Ok(json["vulnerabilities"]
        .as_array()
        .context("direct uv audit lacks vulnerabilities")?
        .iter()
        .filter_map(|v| {
            Some((
                v["dependency"]["name"].as_str()?.to_owned(),
                v["dependency"]["version"].as_str()?.to_owned(),
                v["id"].as_str()?.to_owned(),
            ))
        })
        .collect())
}

fn doctor_audit(plan: &Value) -> BTreeSet<AuditKey> {
    findings(plan, "uv:audit-vulnerability: ")
        .into_iter()
        .filter(|(severity, _)| severity == "blocking")
        .filter_map(|(_, message)| {
            let rest = message.strip_prefix("uv:audit-vulnerability: ")?;
            let (head, id) = rest.split_once(" is affected by ")?;
            let (name, version) = head.split_once(' ')?;
            let id = id.split_whitespace().next()?;
            Some((name.to_owned(), version.to_owned(), id.to_owned()))
        })
        .collect()
}

fn audit_unverified(plan: &Value) -> bool {
    unverified(plan)
        .iter()
        .any(|u| u.starts_with("uv audit probe unverified"))
}

fn case_u51_audit_online(h: &Harness) -> Result<()> {
    let clean = converged_repo(h, "u51-clean", "")?;
    ensure!(
        direct_audit(h, &clean)?.is_empty(),
        "clean lock must audit clean"
    );
    let check = check_json(h, &clean, 0, "u51 clean check")?;
    ensure!(
        doctor_audit(&check).is_empty() && !audit_unverified(&check),
        "clean lock must audit clean in doctor too, got {}",
        check["conflicts"]
    );

    let vulnerable = converged_repo(
        h,
        "u51-vulnerable",
        "\n[project.optional-dependencies]\nweb = [\"jinja2==3.1.2\"]\n",
    )?;
    let direct = direct_audit(h, &vulnerable)?;
    ensure!(
        direct
            .iter()
            .any(|(name, version, _)| name == "jinja2" && version == "3.1.2"),
        "prerequisite: direct uv audit must flag jinja2 3.1.2, got {direct:?}"
    );
    let check = check_json(h, &vulnerable, 1, "u51 vulnerable check")?;
    ensure!(
        doctor_audit(&check) == direct,
        "doctor audit findings must match direct uv audit: {:?} vs {direct:?}",
        doctor_audit(&check)
    );

    let mut cmd = xpd_command(h, &vulnerable);
    cmd.args(["doctor", "--check", "--format", "json"]);
    for key in ["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy"] {
        cmd.env(key, "http://127.0.0.1:9");
    }
    for key in ["NO_PROXY", "no_proxy"] {
        cmd.env(key, "pypi.org,files.pythonhosted.org");
    }
    let unreachable = json_exit(
        &run(&mut cmd, "u51 unreachable")?,
        0,
        "u51 unreachable advisory check",
    )?;
    ensure!(
        doctor_audit(&unreachable).is_empty() && audit_unverified(&unreachable),
        "unreachable advisory service must be unverified, never clean or vulnerable: conflicts {} unverified {:?}",
        unreachable["conflicts"],
        unverified(&unreachable)
    );
    Ok(())
}

const OFFLINE_SKIPS: [&str; 4] = [
    "uv lock check skipped in offline mode",
    "ty check skipped in offline mode",
    "pytest collect skipped in offline mode",
    "uv audit skipped in offline mode",
];

/// File names of every program the traced process tree tried to `execve`.
fn traced_programs(trace: &Path) -> Result<Vec<String>> {
    Ok(fs::read_to_string(trace)?
        .lines()
        .filter_map(|line| line.split_once("execve(\"").map(|(_, rest)| rest))
        .filter_map(|rest| rest.split_once('"').map(|(path, _)| path))
        .filter_map(|path| Path::new(path).file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .collect())
}

fn offline_command(h: &Harness, program: &OsStr, dir: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.current_dir(dir);
    harness_env(h, &mut cmd);
    cmd.env("UV_OFFLINE", "1");
    for key in [
        "HTTPS_PROXY",
        "https_proxy",
        "HTTP_PROXY",
        "http_proxy",
        "ALL_PROXY",
        "all_proxy",
    ] {
        cmd.env(key, "http://127.0.0.1:9");
    }
    cmd
}

fn case_u51_offline_skipped(h: &Harness) -> Result<()> {
    let dir = packaged_repo(h, "u51-offline", "")?;
    let trace = h.scratch.join("u51-offline.strace");
    let mut cmd = offline_command(h, OsStr::new("strace"), &dir);
    cmd.args(["-f", "-qq", "-e", "trace=execve", "-o"])
        .arg(&trace)
        .arg(&h.xpd)
        .args(["doctor", "--format", "json"]);
    let plan = json_exit(&run(&mut cmd, "u51 offline")?, 0, "u51 offline plan")?;
    let programs = traced_programs(&trace)?;
    ensure!(
        programs.iter().any(|p| p == "ruff"),
        "offline plan must keep local Ruff probes active, traced {programs:?}"
    );
    ensure!(
        !programs
            .iter()
            .any(|p| matches!(p.as_str(), "uv" | "ty" | "pytest")),
        "offline plan must invoke zero online probes, traced {programs:?}"
    );
    let skipped = unverified(&plan);
    ensure!(
        OFFLINE_SKIPS.iter().all(|s| skipped.iter().any(|u| u == s)),
        "offline plan must name all 4 skipped probes, got {skipped:?}"
    );
    let text = run(
        offline_command(h, h.xpd.as_os_str(), &dir).args(["doctor", "--format", "text"]),
        "u51 offline text",
    )?;
    let rendered = out_text(&text);
    ensure!(
        OFFLINE_SKIPS
            .iter()
            .all(|s| rendered.contains(&format!("[UNVERIFIED] {s}"))),
        "offline text must render every skipped probe: {rendered}"
    );
    Ok(())
}

fn case_u52_ty_config_verify(h: &Harness) -> Result<()> {
    let repaired = packaged_repo(h, "u52-bad-source", "")?;
    let bad = repaired.join("src/u52_bad_source/bad.py");
    fs::write(&bad, "x: int = \"bad\"\n")?;
    let state = apply_json(h, &repaired, 0, "u52 repair beside bad.py")?;
    ensure!(
        state["stage"].as_str() == Some("completed"),
        "repair beside a sibling source error must commit, got {state}"
    );
    ensure!(
        fs::read_to_string(&bad)? == "x: int = \"bad\"\n",
        "bad.py must stay untouched"
    );
    let whole = live_ty(h, &repaired)?;
    ensure!(
        !whole.status.success() && out_text(&whole).contains("invalid-assignment"),
        "positive control: whole-project ty must fail on bad.py: {}",
        out_text(&whole)
    );

    let invalid = packaged_repo(h, "u52-invalid-ty", BOGUS_TY_ENVIRONMENT)?;
    let before = fs::read(invalid.join("pyproject.toml"))?;
    let plan = plan_json(h, &invalid, "u52 invalid ty plan")?;
    ensure!(
        findings(&plan, "").iter().all(|(s, _)| s != "blocking"),
        "invalid [tool.ty] fixture must survive planning, got {}",
        plan["conflicts"]
    );
    let state = apply_json(h, &invalid, 1, "u52 invalid ty apply")?;
    ensure!(
        state["stage"].as_str() == Some("rolled-back")
            && state["error"].as_str().is_some_and(|e| {
                e.contains("post-apply ty config check failed") && e.contains("bogus")
            }),
        "invalid [tool.ty] must fail ACT_VERIFY and roll back, got {state}"
    );
    ensure!(
        fs::read(invalid.join("pyproject.toml"))? == before && !invalid.join("uv.lock").exists(),
        "rolled-back invalid ty apply must restore pyproject.toml and remove the new uv.lock"
    );
    Ok(())
}

fn read_witness(path: &Path) -> Result<String> {
    let text =
        fs::read_to_string(path).with_context(|| format!("missing witness {}", path.display()))?;
    let hash = text
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_owned();
    ensure!(
        hash.len() == 64,
        "witness {} holds no SHA-256: {text:?}",
        path.display()
    );
    Ok(hash)
}

fn witness_apply(h: &Harness, dir: &Path, witness: &Path) -> Result<i32> {
    let _ = fs::remove_file(witness);
    let (code, _) = xpd_under_gdb(
        h,
        dir,
        &["doctor", "--apply", "--format", "json"],
        &GdbBarrier {
            breakpoint: "xpd::doctor::workflow::act_verify",
            skip_hits: 0,
            shell: format!(
                "sha256sum '{}' > '{}'",
                dir.join("uv.lock").display(),
                witness.display()
            ),
        },
    )?;
    Ok(code)
}

fn case_u53_existing_lock(h: &Harness) -> Result<()> {
    let dir = packaged_repo(h, "u53-existing-lock", BOGUS_TY_ENVIRONMENT)?;
    let locked = tool(h, &dir, "uv", &["lock", "-q"])?;
    ensure!(
        locked.status.success(),
        "uv lock failed: {}",
        out_text(&locked)
    );
    let lock_before = file_hash(&dir.join("uv.lock")).context("fixture lock missing")?;
    let manifest_before = file_hash(&dir.join("pyproject.toml")).context("manifest missing")?;
    let witness = h.scratch.join("u53-existing-witness.txt");
    let code = witness_apply(h, &dir, &witness)?;
    let intermediate = read_witness(&witness)?;
    ensure!(
        code == 1 && intermediate != lock_before,
        "refresh must change uv.lock before ACT_VERIFY fails (exit {code}): {lock_before} -> {intermediate}"
    );
    let status = doctor_status(h, &dir, "u53 existing status")?;
    ensure!(
        status["stage"].as_str() == Some("rolled-back")
            && status["snapshot_hashes"]["uv.lock"].as_str() == Some(lock_before.as_str()),
        "status must be rolled-back with the pre-refresh lock digest, got {status}"
    );
    ensure!(
        file_hash(&dir.join("uv.lock")).as_deref() == Some(lock_before.as_str())
            && file_hash(&dir.join("pyproject.toml")).as_deref() == Some(manifest_before.as_str()),
        "rollback must restore uv.lock and pyproject.toml to their original SHA-256"
    );
    Ok(())
}

fn case_u53_absent_lock(h: &Harness) -> Result<()> {
    let dir = com812_repo(h, "u53-absent-lock", COM812_BASE)?;
    let manifest_before = file_hash(&dir.join("pyproject.toml")).context("manifest missing")?;
    ensure!(
        !dir.join("uv.lock").exists(),
        "fixture must start without uv.lock"
    );
    let witness = h.scratch.join("u53-absent-witness.txt");
    let code = witness_apply(h, &dir, &witness)?;
    read_witness(&witness).context("refresh must create uv.lock before ACT_VERIFY")?;
    ensure!(code == 1, "COM812 apply must exit 1, got {code}");
    let status = doctor_status(h, &dir, "u53 absent status")?;
    ensure!(
        status["stage"].as_str() == Some("rolled-back")
            && status["snapshot_hashes"]
                .as_object()
                .is_some_and(|m| m.get("uv.lock") == Some(&Value::Null)),
        "status must be rolled-back recording the lock as absent, got {status}"
    );
    ensure!(
        !dir.join("uv.lock").exists()
            && file_hash(&dir.join("pyproject.toml")).as_deref() == Some(manifest_before.as_str()),
        "rollback must remove the created uv.lock and restore pyproject.toml"
    );
    Ok(())
}

fn project_tree(dir: &Path) -> Result<BTreeMap<String, String>> {
    Ok(tree_digest(dir)?
        .into_iter()
        .filter(|(path, _)| !path.starts_with(".git"))
        .collect())
}

fn case_u53_refresh_success(h: &Harness) -> Result<()> {
    let dir = packaged_repo(h, "u53-refresh-ok", "")?;
    let locked = tool(h, &dir, "uv", &["lock", "-q"])?;
    ensure!(
        locked.status.success(),
        "uv lock failed: {}",
        out_text(&locked)
    );
    let lock_before = file_hash(&dir.join("uv.lock")).context("fixture lock missing")?;
    let state = apply_json(h, &dir, 0, "u53 first apply")?;
    let lock_after = file_hash(&dir.join("uv.lock")).context("refreshed lock missing")?;
    ensure!(
        state["stage"].as_str() == Some("completed") && lock_after != lock_before,
        "successful apply must keep a really refreshed lock, got {state}"
    );
    let check = tool(h, &dir, "uv", &["lock", "--check"])?;
    ensure!(
        check.status.success(),
        "refreshed lock must pass uv lock --check: {}",
        out_text(&check)
    );
    let tree = project_tree(&dir)?;
    let second = apply_json(h, &dir, 0, "u53 second apply")?;
    ensure!(
        second["stage"].as_str() == Some("completed")
            && second["snapshot_hashes"]["uv.lock"].as_str() == Some(lock_after.as_str()),
        "second apply must complete from the refreshed lock, got {second}"
    );
    let changed = describe_tree_change(&tree, &project_tree(&dir)?);
    ensure!(
        changed.is_empty(),
        "second apply must be a no-op, changed {changed:?}"
    );
    Ok(())
}

/// Restores `0755` on a directory a suite made read-only, even when the suite fails.
#[derive(Debug)]
struct RestoreWritable(PathBuf);

impl Drop for RestoreWritable {
    fn drop(&mut self) {
        let _ = Command::new("chmod").arg("0755").arg(&self.0).status();
    }
}

fn case_u54_rollback_failure(h: &Harness) -> Result<()> {
    let dir = com812_repo(h, "u54-restore-denied", COM812_BASE)?;
    let manifest_before = file_hash(&dir.join("pyproject.toml")).context("manifest missing")?;
    let guard = RestoreWritable(dir.clone());
    let (code, _) = xpd_under_gdb(
        h,
        &dir,
        &["doctor", "--apply", "--format", "json"],
        &GdbBarrier {
            breakpoint: "xpd::doctor::workflow::act_rollback",
            skip_hits: 0,
            shell: format!("chmod 0555 '{}'", dir.display()),
        },
    )?;
    drop(guard);
    ensure!(
        code == 1,
        "apply with a denied restore must exit 1, got {code}"
    );
    let status = doctor_status(h, &dir, "u54 status")?;
    let lock_path = dir.join("uv.lock").display().to_string();
    ensure!(
        status["stage"].as_str() == Some("failed")
            && status["error"].as_str().is_some_and(|e| {
                e.contains("ruff:format-conflict")
                    && e.contains("rollback failed")
                    && e.contains(&format!("cannot remove newly created {lock_path}"))
            }),
        "status must be failed with the trigger, the restore error, and {lock_path}, got {status}"
    );
    ensure!(
        file_hash(&dir.join("pyproject.toml")).as_deref() == Some(manifest_before.as_str())
            && dir.join("uv.lock").exists(),
        "rollback must still restore every reachable file while the denied lock stays behind"
    );

    let control = com812_repo(h, "u54-ordinary-rollback", COM812_BASE)?;
    apply_json(h, &control, 1, "u54 ordinary rollback apply")?;
    let status = doctor_status(h, &control, "u54 control status")?;
    ensure!(
        status["stage"].as_str() == Some("rolled-back"),
        "ordinary rollback must still report rolled-back, got {status}"
    );
    Ok(())
}
