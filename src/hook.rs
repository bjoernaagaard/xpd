use crate::catalog::Filters;
use crate::fix_safety::Applicability;
use crate::severity::Severity;
use crate::workspace::Workspace;
use std::io;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::json;

#[derive(Deserialize)]
#[serde(untagged)]
enum EditEvent {
    ToolInput {
        hook_event_name: String,
        cwd: PathBuf,
        tool_name: String,
        tool_input: ToolInput,
    },
    ToolCall {
        #[serde(rename = "hookEventName")]
        hook_event_name: String,
        cwd: PathBuf,
        #[serde(rename = "toolCall")]
        tool_call: ToolCall,
        #[serde(default)]
        result: String,
    },
}

#[derive(Deserialize)]
struct ToolInput {
    file_path: Option<PathBuf>,
    command: Option<String>,
}

#[derive(Deserialize)]
struct ToolCall {
    name: String,
    args: ToolCallArgs,
}

#[derive(Deserialize)]
struct ToolCallArgs {
    #[serde(rename = "Path")]
    path: Option<PathBuf>,
}

impl EditEvent {
    fn hook_event_name(&self) -> &str {
        match self {
            Self::ToolInput {
                hook_event_name, ..
            }
            | Self::ToolCall {
                hook_event_name, ..
            } => hook_event_name,
        }
    }

    fn cwd(&self) -> &Path {
        match self {
            Self::ToolInput { cwd, .. } | Self::ToolCall { cwd, .. } => cwd,
        }
    }

    fn files(&self) -> Vec<PathBuf> {
        match self {
            Self::ToolInput {
                tool_name,
                tool_input,
                ..
            } => match tool_name.as_str() {
                "Edit" | "Write" | "write" | "search_replace" => {
                    tool_input.file_path.iter().cloned().collect()
                }
                "apply_patch" => tool_input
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
            },
            Self::ToolCall { tool_call, .. } => match tool_call.name.as_str() {
                "write_file" | "edit_file" => tool_call.args.path.iter().cloned().collect(),
                _ => Vec::new(),
            },
        }
    }

    fn answer(&self, findings: &str) -> serde_json::Value {
        match self {
            Self::ToolInput { .. } => json!({"hookSpecificOutput": {
                "hookEventName": "PostToolUse",
                "additionalContext": findings
            }}),
            Self::ToolCall { result, .. } => {
                json!({"overwriteResult": format!("{result}\n\n{findings}").trim_start()})
            }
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
    if event.hook_event_name() != "PostToolUse" || !event.cwd().is_absolute() {
        return;
    }
    let Ok(cwd) = event.cwd().canonicalize() else {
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
    let Ok((workspace, scanned)) = Workspace::scan_check_with_fix(
        cwd,
        None,
        &Filters::default(),
        &files,
        Some(Applicability::Safe),
    ) else {
        return;
    };
    let fixed = scanned.fixed;
    let Ok(report) = workspace.check_report(scanned, fixed) else {
        return;
    };
    let mut lines: Vec<_> = report
        .issues
        .iter()
        .filter(|issue| issue.severity >= Severity::Warning)
        .map(|issue| issue.line(Applicability::Safe))
        .collect();
    if !lines.is_empty() {
        if fixed > 0 {
            lines.insert(0, format!("xpd: auto-fixed {fixed} safe issue(s)"));
        }
        println!("{}", event.answer(&lines.join("\n")));
    }
}
