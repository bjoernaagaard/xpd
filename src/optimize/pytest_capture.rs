//! Reads a recorded pytest run from a versioned capture manifest without running pytest.
//!
//! A version 1 manifest is JSON:
//!
//! ```json
//! {"version": 1, "revision": "<commit>", "mode": "serial",
//!  "junit": {"path": "reports/run.xml", "sha256": "<hex digest of the XML bytes>"}}
//! ```
//!
//! `junit.path` is relative to the directory of the manifest, so the capture reads the same
//! from any working directory. The XML is only parsed: no pytest process starts and no module
//! of the project is imported.

use std::path::{Component, Path};

use anyhow::{Context as _, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

/// The only manifest version this build reads.
const PYTEST_CAPTURE_VERSION: u32 = 1;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: u32,
    revision: String,
    mode: String,
    junit: JunitReference,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct JunitReference {
    path: String,
    sha256: String,
}

/// One test case of the captured `JUnit` report, named exactly as pytest wrote it.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct PytestCase {
    pub(crate) classname: String,
    pub(crate) name: String,
}

/// The recorded pytest run that `xpd optimize --pytest-capture` reports.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct PytestCapture {
    pub(crate) version: u32,
    pub(crate) revision: String,
    pub(crate) mode: String,
    pub(crate) cases: Vec<PytestCase>,
}

/// Reads the manifest at `manifest_path`, checks the digest of its `JUnit` XML and lists its cases.
pub(crate) fn read_pytest_capture(manifest_path: &Path) -> Result<PytestCapture> {
    let text = std::fs::read_to_string(manifest_path).with_context(|| {
        format!(
            "pytest capture: cannot read manifest {}",
            manifest_path.display()
        )
    })?;
    let manifest: Manifest = serde_json::from_str(&text).with_context(|| {
        format!(
            "pytest capture: manifest {} is not valid",
            manifest_path.display()
        )
    })?;
    ensure!(
        manifest.version == PYTEST_CAPTURE_VERSION,
        "pytest capture: manifest version {} is not supported (expected {PYTEST_CAPTURE_VERSION})",
        manifest.version
    );
    ensure!(
        !manifest.revision.trim().is_empty(),
        "pytest capture: manifest revision is empty"
    );
    let relative = Path::new(&manifest.junit.path);
    if !relative
        .components()
        .all(|part| matches!(part, Component::Normal(_) | Component::CurDir))
    {
        bail!(
            "pytest capture: junit.path {:?} must be relative to the manifest directory",
            manifest.junit.path
        );
    }
    let base = manifest_path.parent().unwrap_or_else(|| Path::new("."));
    let junit_path = base.join(relative);
    let bytes = std::fs::read(&junit_path).with_context(|| {
        format!(
            "pytest capture: cannot read JUnit XML {}",
            junit_path.display()
        )
    })?;
    let actual = format!("{:x}", Sha256::digest(&bytes));
    ensure!(
        actual == manifest.junit.sha256.to_ascii_lowercase(),
        "pytest capture: junit.sha256 mismatch for {}: manifest says {}, file has {actual}",
        junit_path.display(),
        manifest.junit.sha256
    );
    let xml = std::str::from_utf8(&bytes).with_context(|| {
        format!(
            "pytest capture: JUnit XML {} is not UTF-8",
            junit_path.display()
        )
    })?;
    Ok(PytestCapture {
        version: manifest.version,
        revision: manifest.revision,
        mode: manifest.mode,
        cases: junit_cases(xml)
            .with_context(|| format!("pytest capture: cannot parse {}", junit_path.display()))?,
    })
}

/// Every `<testcase>` of a `JUnit` report, in document order.
///
/// A strict scan, not a full XML parser: it skips comments, CDATA, processing instructions and
/// declarations, reads the quoted attributes of each `testcase` start tag and decodes the five
/// predefined entities and numeric character references.
fn junit_cases(xml: &str) -> Result<Vec<PytestCase>> {
    let mut cases = Vec::new();
    let mut rest = xml;
    while let Some(open) = rest.find('<') {
        rest = &rest[open..];
        let skip_to = [
            ("<!--", "-->"),
            ("<![CDATA[", "]]>"),
            ("<?", "?>"),
            ("<!", ">"),
        ]
        .into_iter()
        .find(|(start, _)| rest.starts_with(start));
        if let Some((start, end)) = skip_to {
            let close = rest[start.len()..]
                .find(end)
                .with_context(|| format!("pytest capture: unterminated {start} in JUnit XML"))?;
            rest = &rest[start.len() + close + end.len()..];
            continue;
        }
        let tag_end = rest
            .find('>')
            .context("pytest capture: unterminated tag in JUnit XML")?;
        let tag = &rest[1..tag_end];
        rest = &rest[tag_end + 1..];
        let name_end = tag
            .find(|c: char| c.is_ascii_whitespace() || c == '/')
            .unwrap_or(tag.len());
        if &tag[..name_end] != "testcase" {
            continue;
        }
        let attributes = junit_attributes(tag[name_end..].trim_end_matches('/'))?;
        let attribute = |key: &str| {
            (attributes.iter())
                .find(|(name, _)| *name == key)
                .map(|(_, value)| value.clone())
        };
        cases.push(PytestCase {
            classname: attribute("classname").unwrap_or_default(),
            name: attribute("name").context("pytest capture: <testcase> has no name attribute")?,
        });
    }
    Ok(cases)
}

/// The `name="value"` pairs of a start tag after its name, with values decoded.
fn junit_attributes(mut text: &str) -> Result<Vec<(&str, String)>> {
    let mut attributes = Vec::new();
    loop {
        text = text.trim_start();
        if text.is_empty() {
            return Ok(attributes);
        }
        let equals = text
            .find('=')
            .context("pytest capture: attribute without value in JUnit XML")?;
        let name = text[..equals].trim_end();
        let after = text[equals + 1..].trim_start();
        let quote = after
            .chars()
            .next()
            .filter(|c| matches!(c, '"' | '\''))
            .context("pytest capture: unquoted attribute value in JUnit XML")?;
        let close = after[1..]
            .find(quote)
            .context("pytest capture: unterminated attribute value in JUnit XML")?;
        attributes.push((name, decode_xml_text(&after[1..=close])?));
        text = &after[close + 2..];
    }
}

/// Decodes the predefined XML entities and numeric character references of `raw`.
fn decode_xml_text(raw: &str) -> Result<String> {
    let mut decoded = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(amp) = rest.find('&') {
        decoded.push_str(&rest[..amp]);
        let semi = rest[amp..]
            .find(';')
            .context("pytest capture: unterminated entity in JUnit XML")?;
        let entity = &rest[amp + 1..amp + semi];
        let character = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => entity
                .strip_prefix("#x")
                .map(|hex| u32::from_str_radix(hex, 16))
                .or_else(|| entity.strip_prefix('#').map(str::parse))
                .and_then(Result::ok)
                .and_then(char::from_u32),
        };
        decoded.push(
            character.with_context(|| {
                format!("pytest capture: unknown entity &{entity}; in JUnit XML")
            })?,
        );
        rest = &rest[amp + semi + 1..];
    }
    decoded.push_str(rest);
    Ok(decoded)
}
