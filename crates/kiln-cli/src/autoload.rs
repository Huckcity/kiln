//! Load implementation guides on demand: when a resource refers to a canonical URL
//! (profile, extension, value set, code system) that isn't loaded, find the IG that
//! owns it in the FHIR IG registry and load its package.

use crate::packages::PackageCache;
use kiln::json::Json;
use kiln::Context;
use std::collections::HashSet;
use std::sync::Arc;

fn registry() -> Vec<(&'static str, &'static str)> {
    include_str!("../data/ig-registry.tsv")
        .lines()
        .filter(|l| !l.starts_with('#'))
        .filter_map(|l| l.split_once('\t'))
        .collect()
}

/// The package id owning a canonical URL, by longest matching canonical base.
pub fn package_for(url: &str) -> Option<&'static str> {
    let mut best: Option<(&str, &str)> = None;
    for (canon, pkg) in registry() {
        if url.starts_with(canon)
            && url[canon.len()..].starts_with('/')
            && best.map(|b| canon.len() > b.0.len()).unwrap_or(true)
        {
            best = Some((canon, pkg));
        }
    }
    best.map(|b| b.1)
}

fn collect(j: &Json, out: &mut HashSet<String>) {
    use kiln::json::JsonKind;
    match &j.kind {
        JsonKind::Object(props) => {
            for (k, _, v) in props {
                match (k.as_str(), &v.kind) {
                    (
                        "url"
                        | "system"
                        | "valueSet"
                        | "profile"
                        | "targetProfile"
                        | "questionnaire"
                        | "instantiatesCanonical",
                        JsonKind::String(s),
                    ) => {
                        out.insert(s.clone());
                    }
                    ("profile", JsonKind::Array(a)) => {
                        for x in a {
                            if let Some(s) = x.as_str() {
                                out.insert(s.to_string());
                            }
                        }
                    }
                    _ => collect(v, out),
                }
            }
        }
        JsonKind::Array(a) => {
            for x in a {
                collect(x, out);
            }
        }
        _ => {}
    }
}

/// Return a context with the IG packages needed by `text` loaded (or `base` if none are needed).
pub fn augment(
    base: &Arc<Context>,
    text: &str,
    extra: &[String],
    cache: &PackageCache,
) -> Arc<Context> {
    let mut urls: HashSet<String> = extra.iter().cloned().collect();
    if let Some(j) = kiln::context::parse_resource_text(text, "x", Some(base)) {
        collect(&j, &mut urls);
    }
    let mut needed: Vec<&'static str> = Vec::new();
    for u in &urls {
        if !(u.starts_with("http://") || u.starts_with("https://")) || base.fetch(u).is_some() {
            continue;
        }
        if let Some(p) = package_for(u) {
            if !needed.contains(&p) && !base.has_package(p, "") {
                needed.push(p);
            }
        }
    }
    if needed.is_empty() {
        return base.clone();
    }
    let mut ctx = Context::layered(base.clone());
    for p in needed {
        let suffix_ok = !p.ends_with(".r5") || base.fhir_version.starts_with('5');
        if !suffix_ok {
            continue;
        }
        if let Err(e) = cache.load(&mut ctx, p) {
            if cache.verbose {
                eprintln!("note: could not auto-load {p}: {e}");
            }
        }
    }
    Arc::new(ctx)
}
