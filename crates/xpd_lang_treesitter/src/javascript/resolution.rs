//! TypeScript project configuration and JavaScript package resolution.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use serde_json::Value;
use xpd_graph::ExtractContext;

use crate::{ancestors, normalized};

pub(super) const EXTENSIONS: &[&str] = &["ts", "tsx", "js", "jsx", "mts", "mjs", "cts", "cjs"];

#[derive(Default)]
pub(super) struct TsConfig {
    base_url: Option<PathBuf>,
    paths: BTreeMap<String, Mapping>,
}

struct Mapping {
    config_dir: PathBuf,
    targets: Vec<String>,
}

impl TsConfig {
    pub(super) fn find(ctx: &ExtractContext<'_>) -> Self {
        ancestors(ctx)
            .find_map(|dir| {
                ["tsconfig.json", "jsconfig.json"]
                    .into_iter()
                    .find_map(|name| {
                        let mut config = Self::default();
                        config
                            .load(ctx, &dir.join(name), &mut HashSet::new())
                            .then_some(config)
                    })
            })
            .unwrap_or_default()
    }

    /// Visit highest precedence first. Shared ancestors need only one visit, even in a diamond.
    fn load(
        &mut self,
        ctx: &ExtractContext<'_>,
        file: &Path,
        visited: &mut HashSet<PathBuf>,
    ) -> bool {
        if visited.contains(file) {
            return true;
        }
        let Some(text) = (ctx.read_file)(file) else {
            return false;
        };
        let Ok(value) = serde_json::from_str::<Value>(&strip_jsonc(&text)) else {
            return false;
        };
        let Some(dir) = file.parent() else {
            return false;
        };
        visited.insert(file.to_owned());
        let options = &value["compilerOptions"];
        let base = options["baseUrl"]
            .as_str()
            .map(|base| normalized(&dir.join(base)));
        if let Some(paths) = options["paths"].as_object() {
            for (pattern, targets) in paths {
                let Some(targets) = targets.as_array() else {
                    continue;
                };
                self.paths
                    .entry(pattern.clone())
                    .or_insert_with(|| Mapping {
                        config_dir: dir.to_owned(),
                        targets: targets
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_owned)
                            .collect(),
                    });
            }
        }
        if self.base_url.is_none() {
            self.base_url = base;
        }
        let parents = &value["extends"];
        let parents = parents
            .as_array()
            .map_or_else(|| std::slice::from_ref(parents), Vec::as_slice);
        for parent in parents.iter().rev().filter_map(Value::as_str) {
            let path = normalized(&dir.join(parent));
            if !self.load(ctx, &path, visited)
                && !self.load(ctx, &path.with_added_extension("json"), visited)
            {
                self.load(ctx, &path.join("tsconfig.json"), visited);
            }
        }
        true
    }

    pub(super) fn resolve(&self, ctx: &ExtractContext<'_>, source: &str) -> Option<PathBuf> {
        if source.starts_with("./") || source.starts_with("../") || matches!(source, "." | "..") {
            return resolve_module(ctx, &ctx.absolute.parent()?.join(source));
        }
        let mapping = self
            .paths
            .iter()
            .filter_map(|(pattern, mapping)| {
                if let Some((prefix, suffix)) = pattern.split_once('*') {
                    Some((
                        prefix.len(),
                        mapping,
                        source.strip_prefix(prefix)?.strip_suffix(suffix)?,
                    ))
                } else {
                    (pattern == source).then_some((usize::MAX, mapping, ""))
                }
            })
            .max_by_key(|&(priority, _, _)| priority);
        if let Some((_, mapping, wildcard)) = mapping {
            let base = self.base_url.as_deref().unwrap_or(&mapping.config_dir);
            for target in &mapping.targets {
                if let Some(file) = resolve_module(ctx, &base.join(target.replace('*', wildcard))) {
                    return Some(file);
                }
            }
        }
        resolve_module(ctx, &self.base_url.as_ref()?.join(source))
    }
}

fn resolve_module(ctx: &ExtractContext<'_>, base: &Path) -> Option<PathBuf> {
    let base = normalized(base);
    let ext = base.extension().and_then(|part| part.to_str());
    if ext.is_some_and(|ext| EXTENSIONS.contains(&ext)) && (ctx.path_exists)(&base) {
        return Some(base);
    }
    let replacements: &[&str] = match ext {
        Some("js") => &["ts", "tsx"],
        Some("jsx") => &["tsx"],
        Some("mjs") => &["mts"],
        Some("cjs") => &["cts"],
        _ => &[],
    };
    replacements
        .iter()
        .map(|ext| base.with_extension(ext))
        .chain(EXTENSIONS.iter().map(|ext| base.with_added_extension(ext)))
        .chain(
            EXTENSIONS
                .iter()
                .map(|ext| base.join("index").with_extension(ext)),
        )
        .find(|path| (ctx.path_exists)(path))
}

/// Remove JSONC syntax only outside string literals, including escaped quotes.
fn strip_jsonc(text: &str) -> String {
    let mut chars = text.trim_start_matches('\u{feff}').chars().peekable();
    let mut output = String::with_capacity(text.len());
    while let Some(c) = chars.next() {
        match c {
            '"' => {
                output.push(c);
                while let Some(part) = chars.next() {
                    output.push(part);
                    if part == '"' {
                        break;
                    }
                    if part == '\\'
                        && let Some(escaped) = chars.next()
                    {
                        output.push(escaped);
                    }
                }
            }
            '/' if chars.next_if_eq(&'/').is_some() => {
                chars.by_ref().find(|&c| c == '\n' || c == '\r');
                output.push(' ');
            }
            '/' if chars.next_if_eq(&'*').is_some() => {
                while let Some(part) = chars.next() {
                    if part == '*' && chars.next_if_eq(&'/').is_some() {
                        break;
                    }
                }
                output.push(' ');
            }
            '}' | ']' => {
                if let Some(before) = output.trim_end().strip_suffix(',') {
                    output.truncate(before.len());
                }
                output.push(c);
            }
            _ => output.push(c),
        }
    }
    output
}

pub(super) fn package_entry(ctx: &ExtractContext<'_>) -> bool {
    for dir in ancestors(ctx) {
        let Some(text) = (ctx.read_file)(&dir.join("package.json")) else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        let mut paths = Vec::new();
        for field in [
            "main", "module", "types", "typings", "browser", "source", "bin", "exports",
        ] {
            collect_paths(&value[field], &mut paths);
        }
        if paths.is_empty() {
            continue;
        }
        let stem = ctx.absolute.with_extension("");
        let matches = |path: &Path| {
            let path = normalized(path);
            path == ctx.absolute || path == stem || path.with_extension("") == stem
        };
        return paths.into_iter().any(|raw| {
            let relative = raw.trim().trim_start_matches("./");
            if relative.is_empty() || relative.contains('*') {
                return false;
            }
            matches(&dir.join(relative))
                || ["dist/", "build/", "lib/", "out/"].iter().any(|prefix| {
                    relative.strip_prefix(prefix).is_some_and(|rest| {
                        matches(&dir.join("src").join(rest)) || matches(&dir.join(rest))
                    })
                })
        });
    }
    false
}

fn collect_paths<'a>(value: &'a Value, paths: &mut Vec<&'a str>) {
    match value {
        Value::String(path) => paths.push(path),
        Value::Array(values) => values.iter().for_each(|v| collect_paths(v, paths)),
        Value::Object(map) => map.values().for_each(|v| collect_paths(v, paths)),
        _ => {}
    }
}
