//! References (format, resolution, target types) and Bundle rules
//! (fullUrl, entry identity, document/message reachability).

use super::VCtx;
use crate::model::{Kind, NodeId};
use crate::structure::ElemDef;
use std::collections::{HashMap, HashSet};

fn is_absolute(u: &str) -> bool {
    u.starts_with("http://")
        || u.starts_with("https://")
        || u.starts_with("urn:")
        || (u.contains(':') && !u.starts_with('#'))
}

/// Split a literal reference into (type, id) if it has the RESTful shape.
pub(crate) fn ref_type_id(r: &str) -> Option<(String, String)> {
    let r = r.split("/_history/").next().unwrap_or(r);
    let parts: Vec<&str> = r.rsplitn(3, '/').collect();
    if parts.len() >= 2 {
        let id = parts[0];
        let ty = parts[1];
        if !ty.is_empty()
            && ty.chars().next().unwrap().is_ascii_uppercase()
            && ty.chars().all(|c| c.is_ascii_alphanumeric())
            && !id.is_empty()
        {
            return Some((ty.to_string(), id.to_string()));
        }
    }
    None
}

/// Find the Bundle entry (node) containing `node`, if any: (bundle, entry).
pub(crate) fn enclosing_entry(v: &VCtx, node: NodeId) -> Option<(NodeId, NodeId)> {
    let t = &v.tree;
    let mut cur = Some(node);
    while let Some(c) = cur {
        let n = t.node(c);
        if n.name == "entry"
            && n.parent
                .map(|p| t.node(p).type_code == "Bundle")
                .unwrap_or(false)
        {
            return Some((n.parent.unwrap(), c));
        }
        cur = n.parent;
    }
    None
}

/// Resolve a reference inside the containing resource / bundle. Returns the resource node.
pub(crate) fn resolve_in_doc(v: &VCtx, from: NodeId, r: &str) -> Option<NodeId> {
    let t = &v.tree;
    if let Some(id) = r.strip_prefix('#') {
        let mut res = t.resource_of(from);
        loop {
            if id.is_empty() {
                return Some(res);
            }
            for c in t.children_named(res, "contained") {
                if t.child_value(c, "id") == Some(id) {
                    return Some(c);
                }
            }
            match t.node(res).parent {
                Some(p) if t.node(res).name == "contained" => res = t.resource_of(p),
                _ => return None,
            }
        }
    }
    let (bundle, entry) = enclosing_entry(v, from)?;
    let full = t.child_value(entry, "fullUrl").map(String::from);
    let target_url = if is_absolute(r) {
        r.to_string()
    } else if let Some(fu) = &full {
        // RESTful base of the containing entry
        match ref_type_id(fu) {
            Some((ty, id)) if fu.ends_with(&format!("{ty}/{id}")) => {
                format!("{}{}", &fu[..fu.len() - ty.len() - id.len() - 1], r)
            }
            _ => r.to_string(),
        }
    } else {
        r.to_string()
    };
    let r_no_hist = target_url
        .split("/_history/")
        .next()
        .unwrap_or(&target_url)
        .to_string();
    for e in t.children_named(bundle, "entry") {
        if let Some(fu) = t.child_value(e, "fullUrl") {
            if fu == target_url || fu == r_no_hist {
                return t.child(e, "resource");
            }
        }
    }
    // fall back to type/id match for relative references
    if !is_absolute(r) {
        if let Some((ty, id)) = ref_type_id(r) {
            for e in t.children_named(bundle, "entry") {
                if let Some(res) = t.child(e, "resource") {
                    if t.node(res).type_code == ty && t.child_value(res, "id") == Some(id.as_str())
                    {
                        let fu = t.child_value(e, "fullUrl").unwrap_or("");
                        if fu.is_empty() || fu.ends_with(&format!("/{ty}/{id}")) {
                            return Some(res);
                        }
                    }
                }
            }
        }
    }
    None
}

pub(crate) fn check_reference(v: &mut VCtx, node: NodeId, ed: &ElemDef) {
    let Some(rn) = v.tree.child(node, "reference") else {
        return;
    };
    let Some(r) = v.tree.node(rn).value.clone() else {
        return;
    };
    if r.starts_with('#') {
        if resolve_in_doc(v, node, &r).is_none() {
            v.error(
                node,
                "structure",
                "ref-contained-missing",
                format!("No contained resource found for the reference '{r}'"),
            );
        }
    } else if !is_absolute(&r) {
        let ok = regex_relative().is_match(&r);
        if !ok {
            v.error(
                node,
                "structure",
                "ref-format",
                format!("Relative URLs must be of the format [ResourceName]/[id]. Encountered {r}"),
            );
            return;
        }
    }
    let resolved = resolve_in_doc(v, node, &r);
    if let Some((_, entry)) = enclosing_entry(v, node) {
        if !r.starts_with('#') && !is_absolute(&r) && v.tree.child_value(entry, "fullUrl").is_none()
        {
            v.error(
                node,
                "structure",
                "ref-bundle-nofullurl",
                "Relative Reference appears inside Bundle whose entry is missing a fullUrl".into(),
            );
        }
    }
    // aggregation rules: the target must be contained / bundled
    let aggs: Vec<String> = ed
        .types
        .iter()
        .filter(|t| t.code == "Reference")
        .flat_map(|t| t.aggregation.clone())
        .collect();
    if !aggs.is_empty() && !aggs.iter().any(|a| a == "referenced") {
        let contained = r.starts_with('#') && resolved.is_some();
        let bundled =
            !r.starts_with('#') && resolved.is_some() && enclosing_entry(v, node).is_some();
        let ok = (aggs.iter().any(|a| a == "contained") && contained)
            || (aggs.iter().any(|a| a == "bundled") && bundled);
        if !ok {
            if aggs.iter().any(|a| a == "bundled") && enclosing_entry(v, node).is_some() {
                v.error(
                    node,
                    "not-found",
                    "ref-aggregation",
                    format!(
                        "Bundled or contained reference not found within the bundle/resource {r}"
                    ),
                );
            } else if !aggs.iter().any(|a| a == "bundled") && !r.starts_with('#') {
                v.error(
                    node,
                    "structure",
                    "ref-aggregation",
                    format!(
                        "Reference '{r}' must be to a contained resource (aggregation = {})",
                        aggs.join(", ")
                    ),
                );
            }
        }
    }
    // target type
    let target_type = match resolved {
        Some(rn) => Some(v.tree.node(rn).type_code.clone()),
        None => v
            .tree
            .child_value(node, "type")
            .map(String::from)
            .or_else(|| ref_type_id(&r).map(|(t, _)| t)),
    };
    let Some(tt) = target_type else { return };
    let mut allowed: Vec<String> = Vec::new();
    for t in &ed.types {
        if t.code == "Reference" || t.code == "CodeableReference" {
            for p in &t.target_profiles {
                let base = match v.ctx.structure(p) {
                    Some(psd) => psd.type_.clone(),
                    None => p.rsplit('/').next().unwrap_or("").to_string(),
                };
                allowed.push(base);
            }
        }
    }
    if allowed.is_empty() || allowed.iter().any(|a| a == "Resource" || a == "Any") {
        return;
    }
    if !v.ctx.is_resource_type(&tt) {
        return;
    }
    if !allowed
        .iter()
        .any(|a| *a == tt || super::is_subtype(v.ctx, &tt, a))
    {
        allowed.sort();
        allowed.dedup();
        v.error(
            node,
            "structure",
            "ref-target-type",
            format!(
                "Invalid Resource target type. Found {tt}, but expected one of ({})",
                allowed.join(", ")
            ),
        );
        return;
    }
    // target profiles (only checked when resolvable, in the document or among loaded resources)
    if resolved.is_none() && !r.starts_with('#') {
        if let Some((rty, rid)) = ref_type_id(&r) {
            let profs: Vec<String> = ed
                .types
                .iter()
                .flat_map(|t| t.target_profiles.clone())
                .filter(|p| !p.starts_with("http://hl7.org/fhir/StructureDefinition/"))
                .collect();
            if !profs.is_empty() {
                if let Some(j) = v.ctx.fetch_by_id(&rty, &rid).and_then(|e| e.json()) {
                    let (tree, _) = crate::parse::parse_json_value(v.ctx, &j);
                    if let Some(tree) = tree {
                        let tree = std::sync::Arc::new(tree);
                        let mut any_known = false;
                        let mut any_ok = false;
                        for p in &profs {
                            if let Some(psd) = v.ctx.structure(p) {
                                if psd.type_ != rty {
                                    continue;
                                }
                                any_known = true;
                                if v.depth_ok() {
                                    let mut sub = super::VCtx::new(v.v, tree.clone());
                                    sub.silent_depth = 1;
                                    sub.set_depth(v.current_depth() + 6);
                                    sub.validate_element(0, &psd, 0);
                                    if !sub.issues.iter().any(|i| i.severity.is_error()) {
                                        any_ok = true;
                                        break;
                                    }
                                } else {
                                    any_ok = true;
                                }
                            }
                        }
                        if any_known && !any_ok {
                            v.error(
                                node,
                                "structure",
                                "ref-target-profile",
                                format!(
                                    "Unable to find a profile match for {r} among choices: {}",
                                    profs.join(", ")
                                ),
                            );
                        }
                    }
                }
            }
        }
    }
    if let Some(res) = resolved {
        let profs: Vec<String> = ed
            .types
            .iter()
            .flat_map(|t| t.target_profiles.clone())
            .filter(|p| !p.starts_with("http://hl7.org/fhir/StructureDefinition/"))
            .collect();
        if !profs.is_empty() {
            let mut any_ok = false;
            let mut any_known = false;
            for p in &profs {
                if let Some(psd) = v.ctx.structure(p) {
                    if psd.type_ != tt {
                        continue;
                    }
                    any_known = true;
                    if v.probe(res, &psd, 0) {
                        any_ok = true;
                        break;
                    }
                }
            }
            if any_known && !any_ok {
                v.error(
                    node,
                    "structure",
                    "ref-target-profile",
                    format!(
                        "Unable to find a profile match for {r} among choices: {}",
                        profs.join(", ")
                    ),
                );
            }
        }
    }
}

fn regex_relative() -> &'static regex::Regex {
    static R: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    R.get_or_init(|| {
        regex::Regex::new(r"^[A-Za-z]+/[A-Za-z0-9\-\.]{1,64}(/_history/[A-Za-z0-9\-\.]{1,64})?$")
            .unwrap()
    })
}

pub(crate) fn check_bundle(v: &mut VCtx, b: NodeId) {
    let t = v.tree.clone();
    let btype = t.child_value(b, "type").unwrap_or("").to_string();
    let entries: Vec<NodeId> = t.children_named(b, "entry").collect();
    let mut seen_full: HashMap<String, usize> = HashMap::new();
    for &e in &entries {
        let res = t.child(e, "resource");
        let full = t.child_value(e, "fullUrl").map(String::from);
        match &full {
            Some(fu) => {
                if !is_absolute(fu) {
                    v.error(
                        e,
                        "invalid",
                        "bundle-fullurl-absolute",
                        format!("The fullUrl must be an absolute URL (not '{fu}')"),
                    );
                } else if let (Some(res), Some((ty, id))) = (res, ref_type_id(fu)) {
                    if fu.starts_with("http") {
                        let rt = t.node(res).type_code.clone();
                        let rid = t.child_value(res, "id").map(String::from);
                        if let Some(rid) = rid {
                            if ty == rt && id != rid {
                                v.error(e, "invalid", "bundle-fullurl-id", format!("The fullUrl '{fu}' looks like a RESTful server URL, so it must end with the correct type and id (/{rt}/{rid})"));
                            }
                        }
                    }
                }
                let key = format!(
                    "{}|{}",
                    fu,
                    res.and_then(|r| t.child(r, "meta"))
                        .and_then(|m| t.child_value(m, "versionId"))
                        .unwrap_or("")
                );
                *seen_full.entry(key).or_insert(0) += 1;
            }
            None => {
                if res.is_some()
                    && !matches!(
                        btype.as_str(),
                        "transaction"
                            | "batch"
                            | "transaction-response"
                            | "batch-response"
                            | "history"
                            | "searchset"
                            | "subscription-notification"
                    )
                {
                    v.error(e, "invalid", "bundle-fullurl-missing", "Except for transactions and batches, each entry in a Bundle must have a fullUrl which is the identity of the resource in the entry".into());
                }
            }
        }
    }
    match btype.as_str() {
        "document" => check_reachable(v, b, &entries, "Composition"),
        "message" => check_reachable(v, b, &entries, "MessageHeader"),
        _ => {}
    }
}

fn collect_refs(v: &VCtx, node: NodeId, out: &mut Vec<String>) {
    let t = &v.tree;
    for &c in &t.node(node).children {
        let cn = t.node(c);
        if cn.kind == Kind::Resource && cn.name != "contained" {
            continue;
        }
        if cn.type_code == "Reference" {
            if let Some(r) = t.child_value(c, "reference") {
                out.push(r.to_string());
            }
        }
        if matches!(cn.type_code.as_str(), "canonical" | "uri" | "url") {
            if let Some(val) = &cn.value {
                out.push(val.clone());
            }
        }
        collect_refs(v, c, out);
    }
}

fn check_reachable(v: &mut VCtx, b: NodeId, entries: &[NodeId], root_type: &str) {
    let t = v.tree.clone();
    if entries.is_empty() {
        return;
    }
    let Some(first_res) = t.child(entries[0], "resource") else {
        return;
    };
    if t.node(first_res).type_code != root_type {
        return;
    }
    // graph: entry index -> referenced entry indexes
    let res_nodes: Vec<Option<NodeId>> = entries.iter().map(|&e| t.child(e, "resource")).collect();
    let mut edges: Vec<HashSet<usize>> = vec![HashSet::new(); entries.len()];
    for (i, r) in res_nodes.iter().enumerate() {
        let Some(r) = r else { continue };
        let mut refs = Vec::new();
        collect_refs(v, *r, &mut refs);
        for rf in refs {
            if let Some(target) = resolve_in_doc(v, *r, &rf) {
                if let Some(j) = res_nodes.iter().position(|x| *x == Some(target)) {
                    edges[i].insert(j);
                }
            }
        }
    }
    let mut reach = vec![false; entries.len()];
    reach[0] = true;
    let mut changed = true;
    while changed {
        changed = false;
        for i in 0..entries.len() {
            for &j in &edges[i] {
                // forward and backward links
                if reach[i] && !reach[j] {
                    reach[j] = true;
                    changed = true;
                }
                if reach[j] && !reach[i] && root_type == "Composition" {
                    reach[i] = true;
                    changed = true;
                }
            }
        }
    }
    let _ = b;
    for (i, &e) in entries.iter().enumerate() {
        if !reach[i] && res_nodes[i].is_some() {
            let fu = t.child_value(e, "fullUrl").unwrap_or("").to_string();
            let what = if root_type == "Composition" {
                "the Composition"
            } else {
                "the MessageHeader"
            };
            if root_type == "Composition" {
                v.error(e, "informational", "bundle-unreachable", format!("Entry '{fu}' isn't reachable by traversing links (forward or backward) from {what}"));
            } else {
                v.warning(
                    e,
                    "informational",
                    "bundle-unreachable",
                    format!("Entry '{fu}' isn't reachable by traversing forwards from {what}"),
                );
            }
        }
    }
}
