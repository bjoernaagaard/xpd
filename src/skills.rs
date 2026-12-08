//! The agent skills under `skills/`, embedded at compile time by build.rs.

use serde_json::{Value, json};

/// One skill folder, `skills/<name>/`.
#[derive(Debug)]
pub(crate) struct SkillSource {
    pub(crate) name: &'static str,
    pub(crate) files: &'static [SkillFile],
}

/// One file of a skill, with its path below the skill folder written with `/`.
#[derive(Debug)]
pub(crate) struct SkillFile {
    pub(crate) path: &'static str,
    pub(crate) text: &'static str,
}

/// Every skill under `skills/`, in name order.
const SKILLS: &[SkillSource] = include!(concat!(env!("OUT_DIR"), "/skills.rs"));

/// Returns every embedded skill with its files.
pub(crate) fn all() -> &'static [SkillSource] {
    SKILLS
}

/// Every skill with the path and text of each of its files, for `xpd skill --json`.
pub(crate) fn to_json() -> Value {
    let skills: Vec<Value> = SKILLS
        .iter()
        .map(|skill| {
            let files: Vec<Value> = skill
                .files
                .iter()
                .map(|file| json!({"path": file.path, "text": file.text}))
                .collect();
            json!({"name": skill.name, "files": files})
        })
        .collect();
    Value::Array(skills)
}
