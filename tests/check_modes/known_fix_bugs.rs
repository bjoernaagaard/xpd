//! Unsafe fixes that are known to give a wrong result, so that a port of a fixer cannot copy
//! its bugs unnoticed.
//!
//! Each case in `data/known_fix_bugs.json` records the file that the fixer writes today (`buggy`)
//! and the right one (`correct`, where `null` means that the file must stay as it is). To fix a
//! case, make its fixer write the right file and set `fixed` to `true`.

use rayon::prelude::*;
use serde::Deserialize;
use tempfile::TempDir;

use super::{read, write, xpd};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    name: String,
    rule: String,
    cause: String,
    fixed: bool,
    input: String,
    buggy: String,
    correct: Option<String>,
}

impl Case {
    fn problem(&self) -> Option<String> {
        let Self { name, cause, .. } = self;
        let correct = self.correct.as_ref().unwrap_or(&self.input);
        assert_ne!(&self.buggy, correct, "{name} records no bug");
        let dir = TempDir::new().unwrap();
        write(dir.path(), "case.py", &self.input);
        let out = xpd(dir.path())
            .args(["check", "--rule", &self.rule, "--fix", "--unsafe-fixes"])
            .arg("case.py")
            .output()
            .unwrap();
        assert!(matches!(out.status.code(), Some(0 | 1)), "{name}: {out:?}");
        let written = read(dir.path(), "case.py");
        let expected = if self.fixed { correct } else { &self.buggy };
        if written == *expected {
            return None;
        }
        let advice = if self.fixed {
            "This bug was fixed and is back."
        } else if written == *correct {
            "This bug is fixed. Set `fixed` to true."
        } else {
            "The result changed. If it is right, record it in `correct` and set `fixed` to true."
        };
        Some(format!("{name} ({cause}): {advice}\n{written}"))
    }
}

#[test]
fn known_fix_bugs_change_only_when_they_are_fixed() {
    let cases: Vec<Case> = serde_json::from_str(include_str!("data/known_fix_bugs.json")).unwrap();
    let problems: Vec<String> = cases.par_iter().filter_map(Case::problem).collect();
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}
