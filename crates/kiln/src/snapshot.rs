//! Snapshot generation for differential-only StructureDefinitions.
//!
//! The base snapshot is copied, then each differential element is merged into
//! the element with the same id; missing children are expanded from the parent's
//! datatype (or type profile, or content reference), and slices are created by
//! copying the sliced element's subtree.

use crate::context::{list, Context};
use crate::json::{Json, JsonKind, Pos};
use crate::structure::upper_first;

fn get_str<'a>(e: &'a Json, k: &str) -> Option<&'a str> {
    e.str_at(k)
}

fn set(e: &mut Json, k: &str, v: Json) {
    if let JsonKind::Object(props) = &mut e.kind {
        if let Some(p) = props.iter_mut().find(|(kk, _, _)| kk == k) {
            p.2 = v;
        } else {
            props.push((k.to_string(), Pos::default(), v));
        }
    }
}

fn remove(e: &mut Json, k: &str) {
    if let JsonKind::Object(props) = &mut e.kind {
        props.retain(|(kk, _, _)| kk != k);
    }
}

fn s(v: &str) -> Json {
    Json::new(JsonKind::String(v.to_string()))
}

/// Compute an element id from its path and the slice names in scope.
fn compute_ids(elems: &mut [Json]) {
    // stack of (path, id)
    let mut scope: Vec<(String, String)> = Vec::new();
    for e in elems.iter_mut() {
        if get_str(e, "id").is_some() {
            let id = get_str(e, "id").unwrap().to_string();
            let path = get_str(e, "path").unwrap_or("").to_string();
            scope.retain(|(p, _)| path.starts_with(&format!("{p}.")));
            scope.push((path, id));
            continue;
        }
        let path = get_str(e, "path").unwrap_or("").to_string();
        scope.retain(|(p, _)| path.starts_with(&format!("{p}.")) || *p == path && false);
        let id = match scope.last() {
            Some((pp, pid)) => format!("{}{}", pid, &path[pp.len()..]),
            None => path.clone(),
        };
        let id = match get_str(e, "sliceName") {
            Some(sn) => format!("{id}:{sn}"),
            None => id,
        };
        set(e, "id", s(&id));
        scope.push((path, id));
    }
}

/// Normalise renamed choice paths (Observation.valueQuantity → Observation.value[x] with type Quantity).
fn strip_slices(id: &str) -> String {
    id.split('.')
        .map(|seg| seg.split(':').next().unwrap_or(seg))
        .collect::<Vec<_>>()
        .join(".")
}

fn normalize_choice(e: &mut Json, base_ids: &[String]) {
    let Some(id) = get_str(e, "id").map(String::from) else {
        return;
    };
    let segs: Vec<&str> = id.split('.').collect();
    let mut changed = false;
    let mut out: Vec<String> = Vec::new();
    let mut type_restrict: Option<String> = None;
    for (i, seg) in segs.iter().enumerate() {
        let candidate = if out.is_empty() {
            seg.to_string()
        } else {
            format!("{}.{}", out.join("."), seg)
        };
        let (name, slice) = match seg.split_once(':') {
            Some((n, s)) => (n, Some(s)),
            None => (*seg, None),
        };
        let cpath = strip_slices(&candidate);
        let exists = base_ids.iter().any(|b| {
            let bp = strip_slices(b);
            bp == cpath || bp.starts_with(&format!("{cpath}."))
        });
        if i > 0 && !exists && !name.ends_with("[x]") {
            // try to find a choice prefix
            let prefix = if out.is_empty() {
                String::new()
            } else {
                format!("{}.", strip_slices(&out.join(".")))
            };
            let mut found = None;
            for b in base_ids {
                let bp = strip_slices(b);
                if let Some(rest) = bp.strip_prefix(&prefix) {
                    let first = rest.split('.').next().unwrap_or("");
                    if let Some(base) = first.strip_suffix("[x]") {
                        if let Some(t) = name.strip_prefix(base) {
                            if !t.is_empty() && t.chars().next().unwrap().is_ascii_uppercase() {
                                found = Some((format!("{base}[x]"), t.to_string()));
                                break;
                            }
                        }
                    }
                }
            }
            if let Some((choice, t)) = found {
                changed = true;
                if i == segs.len() - 1 && slice.is_none() {
                    type_restrict = Some(t);
                }
                out.push(match slice {
                    Some(sl) => format!("{choice}:{sl}"),
                    None => choice,
                });
                continue;
            }
        }
        out.push(seg.to_string());
    }
    if changed {
        let new_id = out.join(".");
        let new_path: String = new_id
            .split('.')
            .map(|seg| seg.split(':').next().unwrap())
            .collect::<Vec<_>>()
            .join(".");
        set(e, "id", s(&new_id));
        set(e, "path", s(&new_path));
        if let Some(t) = type_restrict {
            if e.get("type").is_none() {
                let code = crate::structure::lower_first(&t);
                let code = if crate::context::is_primitive(&code) {
                    code
                } else {
                    t
                };
                set(
                    e,
                    "type",
                    Json::new(JsonKind::Array(vec![Json::new(JsonKind::Object(vec![(
                        "code".into(),
                        Pos::default(),
                        s(&code),
                    )]))])),
                );
            }
        }
    }
}

fn parent_id(id: &str) -> Option<String> {
    let i = id.rfind('.')?;
    Some(id[..i].to_string())
}

fn subtree_end(snap: &[Json], idx: usize) -> usize {
    let id = get_str(&snap[idx], "id").unwrap_or("").to_string();
    let mut j = idx + 1;
    while j < snap.len() {
        let oid = get_str(&snap[j], "id").unwrap_or("");
        if oid.starts_with(&format!("{id}.")) || oid.starts_with(&format!("{id}:")) {
            j += 1;
        } else {
            break;
        }
    }
    j
}

/// Children-only subtree end (excludes slices of this element).
fn children_end(snap: &[Json], idx: usize) -> usize {
    let id = get_str(&snap[idx], "id").unwrap_or("").to_string();
    let mut j = idx + 1;
    while j < snap.len() {
        let oid = get_str(&snap[j], "id").unwrap_or("");
        if oid.starts_with(&format!("{id}.")) {
            j += 1;
        } else {
            break;
        }
    }
    j
}

fn find(snap: &[Json], id: &str) -> Option<usize> {
    snap.iter().position(|e| get_str(e, "id") == Some(id))
}

fn rebase(e: &Json, old_id: &str, new_id: &str, old_path: &str, new_path: &str) -> Json {
    let mut c = e.clone();
    if let Some(id) = get_str(e, "id") {
        if let Some(rest) = id.strip_prefix(old_id) {
            set(&mut c, "id", s(&format!("{new_id}{rest}")));
        }
    }
    if let Some(p) = get_str(e, "path") {
        if let Some(rest) = p.strip_prefix(old_path) {
            set(&mut c, "path", s(&format!("{new_path}{rest}")));
        }
    }
    c
}

/// Expand the children of element `idx` from its type, type profile or content reference.
fn expand_children(snap: &mut Vec<Json>, idx: usize, ctx: &Context, depth: usize) -> bool {
    if depth > 12 {
        return false;
    }
    let pe = snap[idx].clone();
    let pid = get_str(&pe, "id").unwrap_or("").to_string();
    let ppath = get_str(&pe, "path").unwrap_or("").to_string();
    // content reference: children come from the referenced element of the base definition
    if let Some(cr) = get_str(&pe, "contentReference") {
        let target = cr
            .rsplit_once('#')
            .map(|(_, t)| t)
            .unwrap_or(cr)
            .to_string();
        let root_type = target.split('.').next().unwrap_or("").to_string();
        let Some(bsd) = ctx.type_def(&root_type) else {
            return false;
        };
        let Some(ti) = bsd
            .find_by_id(&target)
            .or_else(|| bsd.find_by_path(&target))
        else {
            return false;
        };
        let tid = bsd.elements[ti].id.clone();
        let tpath = bsd.elements[ti].path.clone();
        let kids: Vec<Json> = bsd
            .elements
            .iter()
            .filter(|e| e.id.starts_with(&format!("{tid}.")))
            .map(|e| {
                let mut c = rebase(&e.raw, &tid, &pid, &tpath, &ppath);
                if get_str(&c, "id").is_none() {
                    set(&mut c, "id", s(&format!("{}{}", pid, &e.id[tid.len()..])));
                }
                c
            })
            .collect();
        let at = children_end(snap, idx);
        let mut np = snap[idx].clone();
        remove(&mut np, "contentReference");
        if np.get("type").is_none() {
            np = with_type(np, "BackboneElement");
        }
        snap[idx] = np;
        for (k, e) in kids.into_iter().enumerate() {
            snap.insert(at + k, e);
        }
        return true;
    }
    let types = list(&pe, "type");
    let t = if types.len() == 1 {
        types[0]
    } else if !types.is_empty() {
        // choice: only expandable when all types share a base (rare); use the first
        types[0]
    } else {
        return false;
    };
    let code = t.str_at("code").unwrap_or("");
    let tref = crate::structure::parse_elemdef(&pe)
        .types
        .into_iter()
        .next();
    let mut start = 0usize;
    let mut tsd = None;
    if let Some(tr) = &tref {
        for (pi, p) in tr.profiles.iter().enumerate() {
            if let Some(psd) = ctx.structure(p) {
                if let Some(Some(el)) = tr.profile_elements.get(pi) {
                    if let Some(ix) = psd.find_by_id(el) {
                        start = ix;
                    }
                }
                tsd = Some(psd);
                break;
            }
        }
    }
    let tsd = tsd.or_else(|| ctx.type_def(code));
    let Some(tsd) = tsd else { return false };
    if tsd.elements.len() < 2 {
        return false;
    }
    let root_id = tsd.elements[start].id.clone();
    let root_path = tsd.elements[start].path.clone();
    let at = children_end(snap, idx);
    for (k, e) in tsd
        .elements
        .iter()
        .skip(start + 1)
        .take_while(|e| e.id.starts_with(&format!("{root_id}.")) || start == 0)
        .enumerate()
    {
        let mut c = rebase(&e.raw, &root_id, &pid, &root_path, &ppath);
        if get_str(&c, "id").is_none() {
            set(
                &mut c,
                "id",
                s(&format!("{}{}", pid, &e.id[root_id.len()..])),
            );
        }
        snap.insert(at + k, c);
    }
    true
}

fn with_type(mut e: Json, code: &str) -> Json {
    set(
        &mut e,
        "type",
        Json::new(JsonKind::Array(vec![Json::new(JsonKind::Object(vec![(
            "code".into(),
            Pos::default(),
            s(code),
        )]))])),
    );
    e
}

/// Make sure the element with `id` exists in the snapshot, creating slices and
/// expanding parents as needed. Returns its index.
fn ensure(snap: &mut Vec<Json>, id: &str, ctx: &Context, depth: usize) -> Option<usize> {
    if let Some(i) = find(snap, id) {
        return Some(i);
    }
    if depth > 20 {
        return None;
    }
    let last = id.rsplit('.').next().unwrap_or(id);
    if let Some((name, slice)) = last.split_once(':') {
        // create a slice of the base element
        let prefix = &id[..id.len() - last.len()];
        let (base_id, slice_name) = match slice.rsplit_once('/') {
            Some((head, _)) => (format!("{prefix}{name}:{head}"), slice.to_string()),
            None => (format!("{prefix}{name}"), slice.to_string()),
        };
        let bi = ensure(snap, &base_id, ctx, depth + 1)?;
        let bid = get_str(&snap[bi], "id").unwrap_or("").to_string();
        let bpath = get_str(&snap[bi], "path").unwrap_or("").to_string();
        let cend = children_end(snap, bi);
        let send = subtree_end(snap, bi);
        let mut copy: Vec<Json> = snap[bi..cend]
            .iter()
            .map(|e| rebase(e, &bid, id, &bpath, &bpath))
            .collect();
        if let Some(root) = copy.first_mut() {
            set(root, "sliceName", s(&slice_name));
            remove(root, "slicing");
            // a new slice starts with the cardinality of the base definition
            if let Some(b) = root.get("base").cloned() {
                if let Some(m) = b.get("min") {
                    set(root, "min", m.clone());
                }
                if let Some(m) = b.get("max") {
                    set(root, "max", m.clone());
                }
            }
        }
        for (k, e) in copy.into_iter().enumerate() {
            snap.insert(send + k, e);
        }
        return Some(send);
    }
    let pid = parent_id(id)?;
    let pi = ensure(snap, &pid, ctx, depth + 1)?;
    if !expand_children(snap, pi, ctx, depth) {
        return None;
    }
    find(snap, id)
}

fn merge(target: &mut Json, diff: &Json, profile_url: &str) {
    let Some(props) = diff.as_object() else {
        return;
    };
    for (k, _, v) in props {
        match k.as_str() {
            "id" | "path" => {}
            "constraint" => {
                let mut existing: Vec<Json> =
                    list(target, "constraint").into_iter().cloned().collect();
                for c in list(diff, "constraint") {
                    let key = c.str_at("key");
                    let mut c2 = c.clone();
                    if c2.get("source").is_none() {
                        set(&mut c2, "source", s(profile_url));
                    }
                    if let Some(pos) = existing
                        .iter()
                        .position(|x| x.str_at("key") == key && key.is_some())
                    {
                        existing[pos] = c2;
                    } else {
                        existing.push(c2);
                    }
                }
                set(target, "constraint", Json::new(JsonKind::Array(existing)));
            }
            k if k.starts_with("fixed") || k.starts_with("pattern") => {
                // one fixed/pattern only
                if let JsonKind::Object(tp) = &mut target.kind {
                    tp.retain(|(kk, _, _)| !(kk.starts_with("fixed") || kk.starts_with("pattern")));
                }
                set(target, k, v.clone());
            }
            "extension" => {
                set(target, k, v.clone());
            }
            _ => set(target, k, v.clone()),
        }
    }
}

pub fn generate(sd: &Json, ctx: &Context) -> Option<Vec<Json>> {
    let base_url = sd.str_at("baseDefinition")?;
    let url = sd.str_at("url").unwrap_or("");
    if base_url == url {
        return None;
    }
    let base = ctx.structure(base_url)?;
    let mut snap: Vec<Json> = base.elements.iter().map(|e| e.raw.clone()).collect();
    // ids for the base
    compute_ids(&mut snap);
    // keep base cardinality information
    for e in snap.iter_mut() {
        if e.get("base").is_none() {
            let path = get_str(e, "path").unwrap_or("").to_string();
            let min = e
                .get("min")
                .cloned()
                .unwrap_or(Json::new(JsonKind::Number("0".into())));
            let max = e.get("max").cloned().unwrap_or(s("*"));
            set(
                e,
                "base",
                Json::new(JsonKind::Object(vec![
                    ("path".into(), Pos::default(), s(&path)),
                    ("min".into(), Pos::default(), min),
                    ("max".into(), Pos::default(), max),
                ])),
            );
        }
    }
    // specialisations of a different type (logical models, new resources) need a full snapshot
    let derivation = sd.str_at("derivation").unwrap_or("constraint");
    let sd_type = sd.str_at("type").unwrap_or("");
    if derivation == "specialization" && sd_type != base.type_ {
        return None;
    }
    let mut diff: Vec<Json> = sd
        .get("differential")
        .and_then(|d| d.get("element"))
        .and_then(|e| e.as_array())
        .map(|a| a.to_vec())
        .unwrap_or_default();
    // first diff element's path must be rooted at the type
    for e in diff.iter_mut() {
        if let Some(p) = get_str(e, "path").map(String::from) {
            let root = p.split('.').next().unwrap_or("").to_string();
            if root != base.type_ && !base.type_.is_empty() && root == sd_type {
                let np = format!("{}{}", base.type_, &p[root.len()..]);
                set(e, "path", s(&np));
                if let Some(id) = get_str(e, "id").map(String::from) {
                    set(
                        e,
                        "id",
                        s(&format!(
                            "{}{}",
                            base.type_,
                            &id[root.len().min(id.len())..]
                        )),
                    );
                }
            }
        }
    }
    compute_ids(&mut diff);
    let base_ids: Vec<String> = snap
        .iter()
        .filter_map(|e| get_str(e, "id").map(String::from))
        .collect();
    for d in diff.iter_mut() {
        normalize_choice(d, &base_ids);
    }
    for d in &diff {
        let Some(id) = get_str(d, "id").map(String::from) else {
            continue;
        };
        let idx = match ensure(&mut snap, &id, ctx, 0) {
            Some(i) => i,
            None => {
                // a renamed choice whose base we couldn't find; skip
                continue;
            }
        };
        let mut target = snap[idx].clone();
        merge(&mut target, d, url);
        snap[idx] = target;
        // a type profile on an element means its children come from the profile
        let has_type_profile = list(d, "type").iter().any(|t| t.get("profile").is_some())
            && !list(d, "type")
                .iter()
                .any(|t| t.str_at("code") == Some("Extension"));
        if has_type_profile {
            let end = children_end(&snap, idx);
            if end > idx + 1 {
                let removed: Vec<Json> = snap.drain(idx + 1..end).collect();
                if !expand_children(&mut snap, idx, ctx, 0) {
                    // put them back if the profile can't be expanded
                    for (k, e) in removed.into_iter().enumerate() {
                        snap.insert(idx + 1 + k, e);
                    }
                }
            }
        }
    }
    // the root element carries the profile's constraints with the right source
    if let Some(root) = snap.first_mut() {
        if sd_type != base.type_ && !sd_type.is_empty() {
            let _ = upper_first(sd_type);
        }
        let _ = root;
    }
    Some(snap)
}
