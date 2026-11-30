//! Resource- and datatype-specific rules beyond what StructureDefinitions express.

use super::VCtx;
use crate::model::NodeId;
use crate::outcome::Severity;
use crate::terminology;

pub(crate) fn check_resource(v: &mut VCtx, node: NodeId) {
    let rt = v.tree.node(node).type_code.clone();
    // resource id
    if let Some(idn) = v.tree.child(node, "id") {
        if let Some(id) = v.tree.node(idn).value.clone() {
            if id.len() > 64 {
                v.error(
                    idn,
                    "invalid",
                    "id-too-long",
                    format!("Invalid Resource id: Too long ({} chars)", id.len()),
                );
            } else if !id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
                || id.is_empty()
            {
                v.error(
                    idn,
                    "invalid",
                    "id-invalid",
                    format!("Invalid Resource id: Invalid Characters ('{id}')"),
                );
            }
        }
    }
    check_contained_referenced(v, node);
    match rt.as_str() {
        "Bundle" => super::bundle::check_bundle(v, node),
        "CodeSystem" => check_codesystem(v, node),
        "ValueSet" => check_valueset(v, node),
        "Questionnaire" => super::questionnaire::check_questionnaire(v, node),
        "CapabilityStatement" => check_capability(v, node),
        "QuestionnaireResponse" => super::questionnaire::check_response(v, node),
        _ => {}
    }
}

/// Contained resources must be referenced from the container, or refer to it (dom-3).
fn check_contained_referenced(v: &mut VCtx, node: NodeId) {
    let t = v.tree.clone();
    let contained: Vec<NodeId> = t.children_named(node, "contained").collect();
    if contained.is_empty() {
        return;
    }
    fn refs(t: &crate::model::Tree, n: NodeId, out: &mut Vec<String>) {
        for &c in &t.node(n).children {
            let cn = t.node(c);
            if cn.kind == crate::model::Kind::Resource && cn.name != "contained" {
                continue;
            }
            if cn.type_code == "Reference" {
                if let Some(r) = t.child_value(c, "reference") {
                    out.push(r.to_string());
                }
            } else if matches!(cn.type_code.as_str(), "canonical" | "uri" | "url") {
                if let Some(val) = &cn.value {
                    out.push(val.clone());
                }
            } else if cn.type_code == "xhtml" {
                if let Some(x) = &cn.value {
                    for part in x.split("href=\"").skip(1) {
                        if let Some(end) = part.find('"') {
                            out.push(part[..end].to_string());
                        }
                    }
                }
            }
            refs(t, c, out);
        }
    }
    let mut all = Vec::new();
    refs(&t, node, &mut all);
    for c in contained {
        let Some(id) = t.child_value(c, "id").map(String::from) else {
            continue;
        };
        let target = format!("#{id}");
        let mut own = Vec::new();
        refs(&t, c, &mut own);
        let referenced_elsewhere = {
            let mut others = Vec::new();
            for &k in &t.node(node).children {
                if k != c {
                    let mut tmp = Vec::new();
                    refs(&t, k, &mut tmp);
                    let kn = t.node(k);
                    if kn.type_code == "Reference" {
                        if let Some(r) = t.child_value(k, "reference") {
                            tmp.push(r.to_string());
                        }
                    } else if matches!(kn.type_code.as_str(), "canonical" | "uri" | "url") {
                        if let Some(val) = &kn.value {
                            tmp.push(val.clone());
                        }
                    }
                    others.extend(tmp);
                }
            }
            others.contains(&target)
        };
        let refers_to_container = own.iter().any(|r| r == "#");
        let _ = &all;
        if !referenced_elsewhere && !refers_to_container {
            v.error(
                c,
                "business-rule",
                "contained-unreferenced",
                format!("The contained resource '{id}' is not referenced to from elsewhere in the containing resource nor does it refer to the containing resource"),
            );
        }
    }
}

fn check_capability(v: &mut VCtx, node: NodeId) {
    let t = v.tree.clone();
    for rest in t.children_named(node, "rest").collect::<Vec<_>>() {
        for res in t.children_named(rest, "resource").collect::<Vec<_>>() {
            for sp in t.children_named(res, "searchParam").collect::<Vec<_>>() {
                let (Some(def), Some(ty)) =
                    (t.child_value(sp, "definition"), t.child_value(sp, "type"))
                else {
                    continue;
                };
                let Some(j) = v
                    .ctx
                    .fetch(def)
                    .filter(|e| e.rtype == "SearchParameter")
                    .and_then(|e| e.json())
                else {
                    continue;
                };
                if let Some(dty) = j.str_at("type") {
                    if dty != ty {
                        let label = match j.str_at("version") {
                            Some(ver) => format!("{def}|{ver}"),
                            None => def.to_string(),
                        };
                        v.error(sp, "invalid", "capability-sp-type", format!("Type mismatch - SearchParameter '{label}' type is {dty}, but type here is {ty}"));
                    }
                }
            }
        }
    }
}

fn check_codesystem(v: &mut VCtx, node: NodeId) {
    let t = v.tree.clone();
    // duplicate codes
    let mut seen = std::collections::HashSet::new();
    let mut stack: Vec<NodeId> = t.children_named(node, "concept").collect();
    while let Some(c) = stack.pop() {
        if let Some(code) = t.child_value(c, "code") {
            if !seen.insert(code.to_string()) {
                v.error(
                    c,
                    "invalid",
                    "cs-duplicate-code",
                    format!("The code '{code}' is defined more than once in the CodeSystem"),
                );
            }
        }
        stack.extend(t.children_named(c, "concept"));
    }
}

fn check_valueset(v: &mut VCtx, node: NodeId) {
    let t = v.tree.clone();
    let Some(compose) = t.child(node, "compose") else {
        return;
    };
    for inc in t
        .children_named(compose, "include")
        .chain(t.children_named(compose, "exclude"))
        .collect::<Vec<_>>()
    {
        let Some(sys) = t.child_value(inc, "system").map(String::from) else {
            continue;
        };
        let cs = terminology::code_system(v.ctx, &sys);
        match &cs {
            Some(cs) if cs.complete() => {
                for c in t.children_named(inc, "concept").collect::<Vec<_>>() {
                    if let Some(code) = t.child_value(c, "code") {
                        if cs.lookup(code).is_none() {
                            v.error(
                                c,
                                "code-invalid",
                                "vs-unknown-code",
                                format!("The code '{code}' is not valid in the system {sys}"),
                            );
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

pub(crate) fn check_datatype(v: &mut VCtx, node: NodeId) {
    let tc = v.tree.node(node).type_code.clone();
    match tc.as_str() {
        "Coding" => check_coding(v, node),
        "CodeableConcept" => {
            for c in v.tree.children_named(node, "coding").collect::<Vec<_>>() {
                if v.once(c, "dtcheck".into()) {
                    check_coding(v, c);
                }
            }
        }
        "Quantity" => check_quantity(v, node),
        "Identifier" => {
            if let Some(s) = v.tree.child(node, "system") {
                let val = v.tree.node(s).value.clone().unwrap_or_default();
                if !val.is_empty() && !val.contains(':') {
                    v.error(
                        s,
                        "invalid",
                        "identifier-system-absolute",
                        "Identifier.system must be an absolute reference, not a local reference"
                            .into(),
                    );
                }
            }
        }
        "Attachment" => {
            let t = &v.tree;
            let has_data = t.child(node, "data").is_some();
            let has_url = t.child(node, "url").is_some();
            let has_ct = t.child(node, "contentType").is_some();
            let has_lang = t.child(node, "language").is_some();
            if let (Some(d), Some(sz)) = (t.child_value(node, "data"), t.child_value(node, "size"))
            {
                use base64::Engine as _;
                let compact: String = d.chars().filter(|c| !c.is_whitespace()).collect();
                if let (Ok(bytes), Ok(stated)) = (
                    base64::engine::general_purpose::STANDARD.decode(compact.as_bytes()),
                    sz.parse::<u64>(),
                ) {
                    if bytes.len() as u64 != stated {
                        v.error(node, "structure", "attachment-size", format!("Stated Attachment Size {} does not match actual attachment size {}", group3(stated), group3(bytes.len() as u64)));
                    }
                }
            }
            if !has_data && !has_url && !has_ct && !has_lang {
                v.warning(node, "invalid", "attachment-empty", "Attachments have data and/or url, or else SHOULD have either contentType and/or language".into());
            }
        }
        _ => {}
    }
}

fn group3(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn check_coding(v: &mut VCtx, node: NodeId) {
    let t = v.tree.clone();
    let system = t.child(node, "system");
    let code = t.child_value(node, "code").map(String::from);
    let display = t.child_value(node, "display").map(String::from);
    let Some(sn) = system else {
        if code.is_some() {
            let tc = &t.node(node).type_code;
            let prefix = if tc == "Coding" {
                "Coding has no system. "
            } else {
                ""
            };
            v.warning(node, "invalid", "coding-no-system", format!("{prefix}A code with no system has no defined meaning, and it cannot be validated. A system should be provided"));
        }
        return;
    };
    let Some(sys) = t.node(sn).value.clone() else {
        return;
    };
    if !sys.contains(':') {
        v.error(
            sn,
            "invalid",
            "coding-system-absolute",
            "Coding.system must be an absolute reference, not a local reference".into(),
        );
        return;
    }
    if let Some(e) = v.ctx.fetch(&sys) {
        if e.rtype == "ValueSet" {
            v.error(
                sn,
                "invalid",
                "coding-system-is-valueset",
                format!("The Coding references a value set, not a code system ('{sys}')"),
            );
            return;
        }
    }
    let Some(code) = code else { return };
    if sys == terminology::UCUM {
        if let Err(m) = crate::ucum::validate(&code) {
            v.error(
                node,
                "code-invalid",
                "ucum-invalid",
                format!("Error processing unit '{code}': {m}"),
            );
        }
        return;
    }
    let version = t.child_value(node, "version").map(String::from);
    let cs = terminology::code_system_version(v.ctx, &sys, version.as_deref())
        .or_else(|| terminology::code_system(v.ctx, &sys));
    match cs {
        None => {
            if let Some(tx) = v.v.tx.clone() {
                let req = terminology::TxRequest {
                    system: Some(sys.clone()),
                    version: version.clone(),
                    code: code.clone(),
                    display: display.clone(),
                    value_set: None,
                };
                if let Some(resp) = tx.validate_code(&req) {
                    report_tx_issues(v, node, &resp);
                    return;
                }
            }
            if terminology::is_external_system(&sys) {
                return;
            }
            v.warning(sn, "not-found", "codesystem-unknown", format!("A definition for CodeSystem '{sys}' could not be found, so the code cannot be validated"));
        }
        Some(cs) => {
            if cs.content == "not-present" {
                v.info(node, "not-found", "codesystem-not-present", format!("The definition for the Code System with URI '{sys}' doesn't provide any codes so the code cannot be validated"));
                return;
            }
            match cs.lookup(&code) {
                None => {
                    if cs.complete() {
                        let ver = cs
                            .version
                            .clone()
                            .map(|v| format!(" version '{v}'"))
                            .unwrap_or_default();
                        let cn = t.child(node, "code").unwrap_or(node);
                        v.error(
                            cn,
                            "code-invalid",
                            "code-unknown",
                            format!("Unknown code '{code}' in the CodeSystem '{sys}'{ver}"),
                        );
                    }
                }
                Some(con) => {
                    if let Some(d) = display {
                        let norm = |s: &str| {
                            s.split_whitespace()
                                .collect::<Vec<_>>()
                                .join(" ")
                                .to_lowercase()
                        };
                        let mut valid: Vec<String> = con.display.iter().cloned().collect();
                        valid.extend(con.designations.iter().cloned());
                        if !valid.is_empty() && !valid.iter().any(|x| norm(x) == norm(&d)) {
                            let dn = t.child(node, "display").unwrap_or(node);
                            let sev = v.v.opts.wrong_display;
                            let msg = if valid.len() == 1 {
                                format!("Wrong Display Name '{d}' for {sys}#{code}. Valid display is '{}' (for the language(s) 'en-US')", valid[0])
                            } else {
                                format!(
                                    "Wrong Display Name '{d}' for {sys}#{code}. Valid display is one of {} choices: {} (for the language(s) 'en-US')",
                                    valid.len(),
                                    valid.iter().map(|x| format!("'{x}'")).collect::<Vec<_>>().join(" or ")
                                )
                            };
                            v.issue(dn, sev, "invalid", "display-wrong", msg);
                        }
                    }
                    if con.inactive {
                        v.warning(node, "business-rule", "code-inactive", format!("The concept '{code}' has a status of inactive and its use should be reviewed"));
                    } else if con.deprecated {
                        v.warning(
                            node,
                            "business-rule",
                            "code-deprecated",
                            format!(
                                "The concept '{code}' is deprecated and its use should be reviewed"
                            ),
                        );
                    }
                }
            }
        }
    }
}

/// Map terminology-service issues onto the coding's elements.
pub(crate) fn report_tx_issues(v: &mut VCtx, node: NodeId, resp: &terminology::TxResponse) {
    let t = v.tree.clone();
    for i in &resp.issues {
        let target = match i.location.as_str() {
            "code" | "display" | "system" | "version" => t.child(node, &i.location).unwrap_or(node),
            _ => node,
        };
        let mut sev = if i.location == "display" && i.severity.is_error() {
            v.v.opts.wrong_display
        } else {
            i.severity
        };
        if i.text.starts_with("A definition for CodeSystem")
            || i.text
                .contains("could not be found, so the code cannot be validated")
        {
            sev = Severity::Warning;
        }
        let rule = if i.location == "display" {
            "tx-display"
        } else {
            "tx-code"
        };
        v.issue(
            target,
            sev,
            if sev.is_error() {
                "code-invalid"
            } else {
                "informational"
            },
            rule,
            i.text.clone(),
        );
    }
}

fn check_quantity(v: &mut VCtx, node: NodeId) {
    let t = v.tree.clone();
    let sys = t.child_value(node, "system").map(String::from);
    let code = t.child_value(node, "code").map(String::from);
    if sys.as_deref() == Some(terminology::UCUM) {
        if let Some(c) = &code {
            match crate::ucum::validate(c) {
                Err(m) => {
                    let cn = t.child(node, "code").unwrap_or(node);
                    v.error(
                        cn,
                        "code-invalid",
                        "ucum-invalid",
                        format!("Error processing unit '{c}': {m}"),
                    );
                }
                Ok(()) => {
                    if c.contains('{') && v.v.opts.best_practice.is_some() {
                        v.warning(
                            node,
                            "business-rule",
                            "ucum-annotation",
                            "UCUM Codes that contain human readable annotations like {hg} can be misleading (e.g. they are ignored when comparing units). Best Practice is not to depend on annotations in the UCUM code, so this usage should be checked".into(),
                        );
                    }
                }
            }
        }
    } else if code.is_some() && sys.is_none() {
        // qty-3: If a code for the unit is present, the system SHALL also be present (invariant reports)
    }
}
