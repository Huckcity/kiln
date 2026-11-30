//! `kiln pack`: merge packages into one compact package for embedding (browser, edge),
//! keeping only what validation needs.

use kiln::json::{Json, JsonKind};
use std::io::Write;
use std::path::Path;

const DROP_TOP: &[&str] = &[
    "text",
    "mapping",
    "description",
    "purpose",
    "copyright",
    "contact",
    "jurisdiction",
    "useContext",
    "keyword",
    "publisher",
    "date",
    "identifier",
    "meta",
];
const DROP_ELEM: &[&str] = &[
    "definition",
    "comment",
    "requirements",
    "alias",
    "mapping",
    "example",
    "meaningWhenMissing",
    "orderMeaning",
    "isModifierReason",
    "label",
    "code",
];

fn strip_obj(j: &mut Json, keys: &[&str]) {
    if let JsonKind::Object(props) = &mut j.kind {
        props.retain(|(k, _, _)| !keys.contains(&k.as_str()));
    }
}

fn trim(mut j: Json) -> Json {
    let rt = j.str_at("resourceType").unwrap_or("").to_string();
    strip_obj(&mut j, DROP_TOP);
    if let JsonKind::Object(props) = &mut j.kind {
        for (k, _, v) in props.iter_mut() {
            match (rt.as_str(), k.as_str()) {
                ("StructureDefinition", "snapshot") | ("StructureDefinition", "differential") => {
                    if let Some(JsonKind::Array(els)) = v
                        .as_object()
                        .and_then(|o| o.iter().find(|(k, _, _)| k == "element"))
                        .map(|(_, _, e)| e.kind.clone())
                    {
                        let els: Vec<Json> = els
                            .into_iter()
                            .map(|mut e| {
                                strip_obj(&mut e, DROP_ELEM);
                                if let JsonKind::Object(ep) = &mut e.kind {
                                    for (ek, _, ev) in ep.iter_mut() {
                                        if ek == "constraint" {
                                            if let JsonKind::Array(cs) = &mut ev.kind {
                                                for c in cs.iter_mut() {
                                                    strip_obj(c, &["xpath", "requirements"]);
                                                }
                                            }
                                        }
                                        if ek == "binding" {
                                            strip_obj(ev, &["description"]);
                                        }
                                    }
                                }
                                e
                            })
                            .collect();
                        *v = kiln::json::obj(vec![("element", Json::new(JsonKind::Array(els)))]);
                    }
                }
                ("CodeSystem", "concept") => strip_concepts(v),
                _ => {}
            }
        }
        // differential is redundant when a snapshot exists
        if rt == "StructureDefinition" && props.iter().any(|(k, _, _)| k == "snapshot") {
            props.retain(|(k, _, _)| k != "differential");
        }
    }
    j
}

fn strip_concepts(v: &mut Json) {
    if let JsonKind::Array(cs) = &mut v.kind {
        for c in cs.iter_mut() {
            strip_obj(c, &["definition"]);
            if let JsonKind::Object(p) = &mut c.kind {
                for (k, _, cv) in p.iter_mut() {
                    if k == "concept" {
                        strip_concepts(cv);
                    }
                }
            }
        }
    }
}

/// Write a merged, trimmed package. `sources` are extracted package folders.
pub fn pack(
    sources: &[std::path::PathBuf],
    name: &str,
    version: &str,
    out: &Path,
) -> Result<(usize, usize), String> {
    let file = std::fs::File::create(out).map_err(|e| e.to_string())?;
    let gz = flate2::write::GzEncoder::new(file, flate2::Compression::best());
    let mut tarb = tar::Builder::new(gz);
    let mut index: Vec<Json> = Vec::new();
    let mut count = 0;
    let add = |tarb: &mut tar::Builder<flate2::write::GzEncoder<std::fs::File>>,
               path: &str,
               data: &[u8]|
     -> Result<(), String> {
        let mut h = tar::Header::new_gnu();
        h.set_size(data.len() as u64);
        h.set_mode(0o644);
        h.set_cksum();
        tarb.append_data(&mut h, path, data)
            .map_err(|e| e.to_string())
    };
    let mut seen = std::collections::HashSet::new();
    for src in sources {
        let pdir = if src.join("package").is_dir() {
            src.join("package")
        } else {
            src.clone()
        };
        let mut names: Vec<_> = std::fs::read_dir(&pdir)
            .map_err(|e| e.to_string())?
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        names.sort();
        for n in names {
            if !n.ends_with(".json") || n.starts_with('.') || n == "package.json" {
                continue;
            }
            let text = std::fs::read_to_string(pdir.join(&n)).map_err(|e| e.to_string())?;
            let Ok(j) = kiln::json::parse(&text) else {
                continue;
            };
            let rt = j.str_at("resourceType").unwrap_or("").to_string();
            if !matches!(
                rt.as_str(),
                "StructureDefinition"
                    | "ValueSet"
                    | "CodeSystem"
                    | "SearchParameter"
                    | "OperationDefinition"
                    | "NamingSystem"
            ) {
                continue;
            }
            let key = format!(
                "{}|{}",
                j.str_at("url").unwrap_or(&n),
                j.str_at("version").unwrap_or("")
            );
            if !seen.insert(key) {
                continue;
            }
            let t = trim(j);
            let fname = format!("{rt}-{count}.json");
            let mut entry = vec![
                ("filename", kiln::json::s(&fname)),
                ("resourceType", kiln::json::s(&rt)),
            ];
            if let Some(id) = t.str_at("id") {
                entry.push(("id", kiln::json::s(id)));
            }
            if let Some(u) = t.str_at("url") {
                entry.push(("url", kiln::json::s(u)));
            }
            if let Some(v) = t.str_at("version") {
                entry.push(("version", kiln::json::s(v)));
            }
            index.push(kiln::json::obj(entry));
            add(
                &mut tarb,
                &format!("package/{fname}"),
                t.to_string_compact().as_bytes(),
            )?;
            count += 1;
        }
    }
    let idx = kiln::json::obj(vec![
        ("index-version", Json::new(JsonKind::Number("1".into()))),
        ("files", Json::new(JsonKind::Array(index))),
    ]);
    add(
        &mut tarb,
        "package/.index.json",
        idx.to_string_compact().as_bytes(),
    )?;
    let pj = kiln::json::obj(vec![
        ("name", kiln::json::s(name)),
        ("version", kiln::json::s(version)),
        (
            "fhirVersions",
            kiln::json::arr(vec![kiln::json::s("4.0.1")]),
        ),
    ]);
    add(
        &mut tarb,
        "package/package.json",
        pj.to_string_pretty().as_bytes(),
    )?;
    let gz = tarb.into_inner().map_err(|e| e.to_string())?;
    let mut f = gz.finish().map_err(|e| e.to_string())?;
    f.flush().map_err(|e| e.to_string())?;
    let size = std::fs::metadata(out)
        .map(|m| m.len() as usize)
        .unwrap_or(0);
    Ok((count, size))
}
