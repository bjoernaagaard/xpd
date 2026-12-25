//! The report of `xpd check samples` against the report of an earlier xpd.

use std::path::PathBuf;
use std::process::Command;
use std::{env, fs};

use xpd_testkit::corpus::repository;

/// Set `XPD_ORACLE_BINARY` to the xpd to test and `XPD_ORACLE_REPORT` to the JSON report of an
/// earlier one.
#[test]
fn samples_have_the_same_report() {
    let path = |name| env::var_os(name).map(PathBuf::from);
    let (Some(binary), Some(report)) = (path("XPD_ORACLE_BINARY"), path("XPD_ORACLE_REPORT"))
    else {
        return;
    };
    let output = Command::new(binary)
        .args(["check", "samples", "--format", "json"])
        .env("XPD_NO_CACHE", "1")
        .current_dir(repository())
        .output()
        .expect("xpd runs");
    let expected = fs::read(report).expect("the report is a file");
    let differs = output
        .stdout
        .iter()
        .zip(&expected)
        .position(|(a, b)| a != b);
    assert_eq!(differs, None, "the reports differ at this byte");
    assert_eq!(output.stdout.len(), expected.len());
}
