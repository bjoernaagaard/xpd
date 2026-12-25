//! Compiles every document under `rules/` to one program that the library embeds.

use std::error::Error;
use std::path::{Path, PathBuf};
use std::{env, fs};

use serde_json::Value;
use xpd_rule_compiler::{Compiled, Compiler, RuleSource, Utilities, parse_documents};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

const MANIFEST: &str = "pack";

/// The files under `folder` that end in `.yml`, each with its stem, in the order of the stems.
fn yaml_files(folder: &Path) -> Result<Vec<(String, PathBuf)>> {
    let mut files = Vec::new();
    for entry in fs::read_dir(folder)? {
        let path = entry?.path();
        if path.extension().is_some_and(|extension| extension == "yml")
            && let Some(stem) = path.file_stem()
        {
            files.push((stem.to_string_lossy().into_owned(), path));
        }
    }
    files.sort();
    Ok(files)
}

fn documents(path: &Path) -> Result<Vec<Value>> {
    parse_documents(&fs::read_to_string(path)?)
        .map_err(|error| format!("{}: {error}", path.display()).into())
}

fn utilities(pack: &str, folder: &Path) -> Result<Utilities> {
    let mut found = Vec::new();
    if folder.is_dir() {
        for (_, path) in yaml_files(folder)? {
            found.extend(documents(&path)?);
        }
    }
    Ok(Utilities::new(pack, found))
}

fn main() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../rules");
    println!("cargo::rerun-if-changed={}", root.display());
    let mut packs = Vec::new();
    for entry in fs::read_dir(&root)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            packs.push((
                entry.file_name().to_string_lossy().into_owned(),
                entry.path(),
            ));
        }
    }
    packs.sort();
    let mut compiler = Compiler::default();
    let mut unsupported = Vec::new();
    for (pack, folder) in &packs {
        let utilities = utilities(pack, &folder.join("utils"))?;
        for (rule, path) in yaml_files(folder)? {
            if rule == MANIFEST {
                continue;
            }
            for (position, document) in (0..).zip(&documents(&path)?) {
                let compiled = compiler.add(RuleSource {
                    pack,
                    rule: &rule,
                    position,
                    document,
                    utilities: &utilities,
                });
                if let Compiled::Unsupported(reason) = compiled {
                    unsupported.push(format!("{} document {position}: {reason}", path.display()));
                }
            }
        }
    }
    if !unsupported.is_empty() {
        return Err(format!(
            "{} rule documents do not compile:\n{}",
            unsupported.len(),
            unsupported.join("\n")
        )
        .into());
    }
    let (program, report) = compiler.finish();
    let target = PathBuf::from(env::var("OUT_DIR")?);
    fs::write(target.join("program.bin"), program.to_bytes())?;
    fs::write(target.join("classification.bin"), report.to_bytes())?;
    Ok(())
}
