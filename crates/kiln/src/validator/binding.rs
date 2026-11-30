//! Terminology bindings: code, Coding, CodeableConcept and Quantity values
//! against the ValueSet bound on their element definition.

use super::{sd_label, VCtx};
use crate::model::{Kind, NodeId};
use crate::outcome::Severity;
use crate::structure::StructDef;
use crate::terminology::{self, Membership};
use std::sync::Arc;

pub(crate) fn vs_label(ctx: &crate::context::Context, url: &str) -> String {
    let (u, _) = url.split_once('|').unwrap_or((url, ""));
    match ctx.fetch(url).and_then(|e| e.json()) {
        Some(j) => {
            let name = j
                .str_at("title")
                .or(j.str_at("name"))
                .unwrap_or(u)
                .to_string();
            let ver = j
                .str_at("version")
                .map(|v| format!("|{v}"))
                .unwrap_or_default();
            format!("'{}' ({}{})", name, u, ver)
        }
        None => format!("'{u}'"),
    }
}

fn codings(v: &VCtx, node: NodeId) -> Vec<(NodeId, Option<String>, Option<String>)> {
    let t = &v.tree;
    let n = t.node(node);
    match n.type_code.as_str() {
        "CodeableConcept" => t
            .children_named(node, "coding")
            .map(|c| {
                (
                    c,
                    t.child_value(c, "system").map(String::from),
                    t.child_value(c, "code").map(String::from),
                )
            })
            .collect(),
        "Coding" | "Quantity" | "Age" | "Duration" | "Distance" | "Count" | "SimpleQuantity"
        | "MoneyQuantity" => {
            vec![(
                node,
                t.child_value(node, "system").map(String::from),
                t.child_value(node, "code").map(String::from),
            )]
        }
        "CodeableReference" => match t.child(node, "concept") {
            Some(cc) => t
                .children_named(cc, "coding")
                .map(|c| {
                    (
                        c,
                        t.child_value(c, "system").map(String::from),
                        t.child_value(c, "code").map(String::from),
                    )
                })
                .collect(),
            None => vec![],
        },
        _ if n.kind == Kind::Primitive => vec![(node, None, n.value.clone())],
        _ => vec![],
    }
}

fn plain_code_membership(
    exp: &terminology::Expansion,
    code: &str,
    ctx: &crate::context::Context,
) -> Membership {
    if exp.codes.keys().any(|(_, c)| c == code) {
        return Membership::Yes;
    }
    let mut unknown = exp.incomplete || !exp.unknown_systems.is_empty();
    for sys in &exp.whole_systems {
        if sys == terminology::UCUM {
            if crate::ucum::validate(code).is_ok() {
                return Membership::Yes;
            }
            continue;
        }
        match terminology::code_system(ctx, sys) {
            Some(cs) if cs.complete() => {
                if cs.lookup(code).is_some() {
                    return Membership::Yes;
                }
            }
            _ => unknown = true,
        }
    }
    if unknown {
        Membership::Unknown("the value set could not be fully expanded".into())
    } else {
        Membership::No
    }
}

pub(crate) fn check(v: &mut VCtx, node: NodeId, sd: &Arc<StructDef>, ei: usize) {
    let ed = &sd.elements[ei];
    let Some(b) = ed.binding.clone() else { return };
    let tc = v.tree.node(node).type_code.clone();
    let coded = matches!(
        tc.as_str(),
        "code"
            | "Coding"
            | "CodeableConcept"
            | "Quantity"
            | "string"
            | "uri"
            | "CodeableReference"
            | "Age"
            | "Duration"
            | "Distance"
            | "Count"
            | "SimpleQuantity"
            | "MoneyQuantity"
    );
    if !coded || b.strength == "example" {
        return;
    }
    let Some(vs_url) = b.value_set.clone() else {
        return;
    };
    if !v.once(node, format!("binding|{vs_url}|{}", b.strength)) {
        return;
    }
    // Quantity bindings only apply when a code is present
    let items = codings(v, node);
    if v.ctx
        .fetch(&vs_url)
        .filter(|e| e.rtype == "ValueSet")
        .is_none()
    {
        if b.strength == "required" || b.strength == "extensible" {
            v.warning(
                node,
                "not-found",
                "valueset-not-found",
                format!("ValueSet '{vs_url}' not found"),
            );
        }
        return;
    }
    let exp = terminology::expand(v.ctx, &vs_url);
    let label = vs_label(v.ctx, &vs_url);
    let _ = sd_label(sd);
    let is_concept = matches!(tc.as_str(), "CodeableConcept" | "CodeableReference");
    if items.iter().all(|(_, _, c)| c.is_none()) {
        if is_concept && b.strength == "required" && !items.is_empty() {
            v.error(
                node,
                "code-invalid",
                "binding-no-code",
                format!("No code provided, and a code is required from the value set {label}"),
            );
        }
        return;
    }
    let mut any_yes = false;
    let mut unknown_reason: Option<String> = None;
    let mut codes_desc = Vec::new();
    for (_, sys, code) in &items {
        let Some(code) = code else { continue };
        codes_desc.push(match sys {
            Some(s) => format!("{s}#{code}"),
            None => code.clone(),
        });
        let m = match sys {
            Some(s) => exp.contains(s, code, v.ctx),
            None => {
                if v.tree.node(node).kind == Kind::Primitive {
                    // a plain code: any system in the expansion
                    plain_code_membership(&exp, code, v.ctx)
                } else {
                    Membership::No
                }
            }
        };
        match m {
            Membership::Yes => any_yes = true,
            Membership::Unknown(r) => unknown_reason = Some(r),
            Membership::No => {}
        }
    }
    if any_yes {
        return;
    }
    if unknown_reason.is_some() {
        if let Some(tx) = v.v.tx.clone() {
            let mut any_in = false;
            let mut any_answer = false;
            for (_, sys, code) in &items {
                let Some(code) = code else { continue };
                let req = terminology::TxRequest {
                    system: sys.clone(),
                    version: None,
                    code: code.clone(),
                    display: None,
                    value_set: Some(vs_url.clone()),
                };
                if let Some(resp) = tx.validate_code(&req) {
                    any_answer = true;
                    if resp.result {
                        any_in = true;
                        break;
                    }
                }
            }
            if any_in {
                return;
            }
            if any_answer {
                unknown_reason = None;
            }
        }
    }
    if unknown_reason.is_some() {
        if b.strength == "required" {
            v.info(node, "not-found", "binding-unknown", format!("Could not confirm that the codes provided are from the required value set {} because there is no terminology service", vs_url));
        }
        return;
    }
    let codes = codes_desc.join(", ");
    let prim = v.tree.node(node).kind == Kind::Primitive;
    match b.strength.as_str() {
        "required" => {
            if prim {
                let vsv = v
                    .ctx
                    .fetch(&vs_url)
                    .and_then(|e| e.version.clone())
                    .map(|x| format!("{}|{}", vs_url.split('|').next().unwrap(), x))
                    .unwrap_or(vs_url.clone());
                v.error(node, "code-invalid", "binding-required-system", format!("The System URI could not be determined for the code '{codes}' in the ValueSet '{vsv}'"));
            }
            let msg = if prim {
                format!("The value provided ('{codes}') was not found in the value set {label}, and a code is required from this value set  (error message = Unknown code '{codes}')")
            } else if is_concept {
                format!("None of the codings provided are in the value set {label}, and a coding from this value set is required) (codes = {codes})")
            } else {
                format!("The Coding provided ({codes}) was not found in the value set {label}, and a code is required from this value set.")
            };
            v.error(node, "code-invalid", "binding-required", msg);
        }
        "extensible" => {
            let msg = if is_concept {
                format!("None of the codings provided are in the value set {label}, and a coding SHALL come from this value set unless it has no suitable code (note that the validator cannot judge what is suitable) (codes = {codes})")
            } else {
                format!("The code provided ({codes}) is not in the value set {label}, and a code SHALL come from this value set unless it has no suitable code (note that the validator cannot judge what is suitable)")
            };
            v.warning(node, "code-invalid", "binding-extensible", msg);
        }
        "preferred" => {
            let msg = format!("None of the codings provided are in the value set {label}, and a coding is recommended to come from this value set (codes = {codes})");
            v.issue(
                node,
                Severity::Information,
                "code-invalid",
                "binding-preferred",
                msg,
            );
        }
        _ => {}
    }
    // maxValueSet
    if let Some(mvs) = &b.max_value_set {
        let mexp = terminology::expand(v.ctx, mvs);
        let ok = items.iter().any(|(_, s, c)| match (s, c) {
            (Some(s), Some(c)) => !matches!(mexp.contains(s, c, v.ctx), Membership::No),
            _ => true,
        });
        if !ok {
            v.error(
                node,
                "code-invalid",
                "binding-max",
                format!(
                    "No code provided from the max value set {}",
                    vs_label(v.ctx, mvs)
                ),
            );
        }
    }
}
