//! Reachability of internal Go and named JavaScript exports, including callers outside the scan.

use std::collections::HashSet;
use std::path::Path;

use rayon::prelude::*;
use xpd_graph::{
    EntryPoints, ExtractContext, GraphFinding, GraphLanguage, LanguageBackend, ModuleGraphFacts,
    ProjectSymbolIndex, Zone,
};
use xpd_lang_treesitter::{GoBackend, JavaScriptBackend};

use crate::discovery::Listing;
use crate::graph::ExtractedFileFacts;

pub(crate) fn findings(
    files: &[ExtractedFileFacts],
    root: Option<&Path>,
    listing: &Listing,
) -> Vec<GraphFinding> {
    enum NativeModule {
        Go(ModuleGraphFacts),
        Js(ModuleGraphFacts),
    }
    let extracted: Vec<_> = files
        .par_iter()
        .filter_map(|file| {
            let ExtractedFileFacts::Source {
                language,
                shown,
                tracked,
                absolute,
                text,
            } = file
            else {
                return None;
            };
            let ctx = ExtractContext {
                shown,
                tracked: tracked.as_deref(),
                absolute,
                text,
                workspace_root: root,
                path_exists: &|p| listing.exists(p),
                read_file: &|p| std::fs::read_to_string(p).ok(),
            };
            match language {
                GraphLanguage::Go => GoBackend.extract_facts(&ctx).map(NativeModule::Go),
                GraphLanguage::JavaScript | GraphLanguage::TypeScript => {
                    JavaScriptBackend.extract_facts(&ctx).map(NativeModule::Js)
                }
                GraphLanguage::Python | GraphLanguage::Rust => None,
            }
        })
        .collect();
    let mut go = Vec::new();
    let mut js = Vec::new();
    for module in extracted {
        match module {
            NativeModule::Go(module) => go.push(module),
            NativeModule::Js(module) => js.push(module),
        }
    }
    let mut findings = Vec::new();
    if !go.is_empty() {
        let packages: HashSet<_> = go
            .iter()
            .filter(|file| file.zone == Zone::Production)
            .filter_map(|file| file.file.parent())
            .collect();
        if packages.len() >= 2 {
            for file in &mut go {
                if file
                    .module_name
                    .as_ref()
                    .is_some_and(|name| name.split('/').any(|part| part == "internal"))
                {
                    for def in &mut file.definitions {
                        def.is_exported = false;
                    }
                }
            }
        }
        findings.extend(unreferenced(&go, listing, &GoBackend));
    }
    if !js.is_empty() {
        let mut named = HashSet::new();
        let mut opaque = HashSet::new();
        for edge in js.iter().flat_map(|file| &file.imports) {
            if edge.name.is_some() {
                named.insert(edge.target.clone());
            } else {
                opaque.insert(edge.target.clone());
            }
        }
        for file in &mut js {
            if file.zone != Zone::Production {
                file.definitions.clear();
                continue;
            }
            if !file.entry_points.is_entrypoint
                && named.contains(&file.file)
                && !opaque.contains(&file.file)
                && let Some(exports) = &file.exports.static_exports
            {
                for def in &mut file.definitions {
                    if exports.contains(&def.name)
                        && !FRAMEWORK_EXPORTS.contains(&def.name.as_str())
                    {
                        def.is_exported = false;
                    }
                }
            }
        }
        findings.extend(unreferenced(&js, listing, &JavaScriptBackend));
    }
    findings
}

fn unreferenced(
    files: &[ModuleGraphFacts],
    listing: &Listing,
    backend: &dyn LanguageBackend,
) -> Vec<GraphFinding> {
    let surveyed: HashSet<&Path> = files.iter().map(|file| file.file.as_path()).collect();
    let mut outside = EntryPoints::default();
    let texts = listing.repo_texts(|path| backend.supports_path(path) && !surveyed.contains(path));
    let refs: Vec<_> = texts.iter().map(|(_, text)| text.as_str()).collect();
    outside.name_outside_batch(&refs);
    ProjectSymbolIndex::new(files).unreferenced(&outside)
}

const FRAMEWORK_EXPORTS: &[&str] = &[
    "default",
    "main",
    "handler",
    "GET",
    "POST",
    "PUT",
    "PATCH",
    "DELETE",
    "HEAD",
    "OPTIONS",
    "loader",
    "action",
    "clientLoader",
    "clientAction",
    "meta",
    "links",
    "headers",
    "middleware",
    "config",
    "runtime",
    "dynamic",
    "revalidate",
    "fetchCache",
    "preferredRegion",
    "maxDuration",
    "metadata",
    "viewport",
    "generateMetadata",
    "generateStaticParams",
    "generateViewport",
    "generateSitemaps",
    "getServerSideProps",
    "getStaticProps",
    "getStaticPaths",
    "ErrorBoundary",
    "HydrateFallback",
    "handle",
    "shouldRevalidate",
    "register",
    "onRequestError",
    "load",
    "actions",
    "entries",
    "prerender",
    "ssr",
    "csr",
    "trailingSlash",
];
