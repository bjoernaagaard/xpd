use std::env;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Deserialize;
use serde_json::json;

#[derive(Deserialize)]
struct EditEvent {
    hook_event_name: String,
    tool_name: String,
    cwd: PathBuf,
    tool_input: EditInput,
}

#[derive(Deserialize)]
struct EditInput {
    file_path: Option<PathBuf>,
    command: Option<String>,
}

impl EditEvent {
    fn files(&self) -> Vec<PathBuf> {
        match self.tool_name.as_str() {
            "Edit" | "Write" => self.tool_input.file_path.iter().cloned().collect(),
            "apply_patch" => self
                .tool_input
                .command
                .iter()
                .flat_map(|patch| {
                    patch.lines().filter_map(|line| {
                        ["*** Add File: ", "*** Update File: ", "*** Move to: "]
                            .iter()
                            .find_map(|header| line.strip_prefix(header))
                            .map(PathBuf::from)
                    })
                })
                .collect(),
            _ => Vec::new(),
        }
    }
}

fn project_marker(dir: &Path) -> bool {
    (dir.join(".git").exists() && gix::open(dir).is_ok())
        || dir.join("pyproject.toml").is_file()
        || dir.join("setup.py").is_file()
        || dir.join("setup.cfg").is_file()
        || crate::project::config_in(dir).is_some()
}

pub(crate) fn run() {
    let Ok(event) = serde_json::from_reader::<_, EditEvent>(io::stdin().lock()) else {
        return;
    };
    if event.hook_event_name != "PostToolUse" || !event.cwd.is_absolute() {
        return;
    }
    let Ok(cwd) = event.cwd.canonicalize() else {
        return;
    };
    let Some(project) = cwd.ancestors().find(|dir| project_marker(dir)) else {
        return;
    };
    let files: Vec<_> = event
        .files()
        .into_iter()
        .filter(|file| crate::source::is_python(file))
        .filter_map(|file| cwd.join(file).canonicalize().ok())
        .filter(|file| {
            file.starts_with(project) && file.is_file() && crate::source::is_python(file)
        })
        .collect();
    if files.is_empty() {
        return;
    }
    let Ok(binary) = env::current_exe() else {
        return;
    };
    let Ok(check) = Command::new(binary)
        .current_dir(cwd)
        .args(["check", "--fail-on", "warning", "--format", "text", "--"])
        .args(files)
        .output()
    else {
        return;
    };
    if check.status.code() == Some(1) {
        println!(
            "{}",
            json!({"hookSpecificOutput": {
                "hookEventName": "PostToolUse",
                "additionalContext": String::from_utf8_lossy(&check.stdout).trim_end()
            }})
        );
    }
}
