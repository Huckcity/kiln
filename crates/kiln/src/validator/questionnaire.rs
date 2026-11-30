//! QuestionnaireResponse validation against its Questionnaire, and
//! Questionnaire structural rules.

use super::VCtx;
use crate::context::list;
use crate::fhirpath::value::{parse_decimal, DT};
use crate::json::{Json, JsonKind};
use crate::model::{Kind, NodeId};
use crate::terminology::{self, Membership};
use std::cmp::Ordering;

struct QItem<'a> {
    j: &'a Json,
}

impl<'a> QItem<'a> {
    fn link_id(&self) -> &str {
        self.j.str_at("linkId").unwrap_or("")
    }
    fn ty(&self) -> &str {
        self.j.str_at("type").unwrap_or("")
    }
    fn required(&self) -> bool {
        self.j
            .get("required")
            .and_then(|b| b.as_bool())
            .unwrap_or(false)
    }
    fn repeats(&self) -> bool {
        self.j
            .get("repeats")
            .and_then(|b| b.as_bool())
            .unwrap_or(false)
    }
    fn items(&self) -> Vec<QItem<'a>> {
        list(self.j, "item")
            .into_iter()
            .map(|j| QItem { j })
            .collect()
    }
    fn ext(&self, url: &str) -> Option<&'a Json> {
        list(self.j, "extension")
            .into_iter()
            .find(|e| e.str_at("url") == Some(url))
    }
}

fn value_of(j: &Json) -> Option<(String, &Json)> {
    for (k, _, v) in j.as_object()? {
        if let Some(t) = k.strip_prefix("value") {
            if !t.is_empty() {
                return Some((t.to_string(), v));
            }
        }
    }
    None
}

fn find_item<'a>(items: &[QItem<'a>], link: &str) -> Option<usize> {
    items.iter().position(|i| i.link_id() == link)
}

/// Collect all Q items (any depth) by linkId.
fn all_items<'a>(items: Vec<QItem<'a>>, out: &mut Vec<QItem<'a>>) {
    for i in items {
        let kids = i.items();
        out.push(QItem { j: i.j });
        all_items(kids, out);
    }
}

pub(crate) fn check_questionnaire(v: &mut VCtx, node: NodeId) {
    // enableWhen must not refer to an inner question
    fn walk(v: &mut VCtx, item: NodeId) {
        let t = v.tree.clone();
        let mut inner: Vec<String> = Vec::new();
        let mut stack: Vec<NodeId> = t.children_named(item, "item").collect();
        while let Some(s) = stack.pop() {
            if let Some(l) = t.child_value(s, "linkId") {
                inner.push(l.to_string());
            }
            stack.extend(t.children_named(s, "item"));
        }
        for ew in t.children_named(item, "enableWhen") {
            if let Some(q) = t.child_value(ew, "question") {
                if inner.iter().any(|i| i == q) {
                    v.error(item, "business-rule", "q-enablewhen-inner", "Questions with an enableWhen cannot refer to an inner question for its enableWhen condition".into());
                }
            }
        }
        for c in t.children_named(item, "item").collect::<Vec<_>>() {
            walk(v, c);
        }
    }
    for c in v.tree.children_named(node, "item").collect::<Vec<_>>() {
        walk(v, c);
    }
}

pub(crate) fn check_response(v: &mut VCtx, node: NodeId) {
    let t = v.tree.clone();
    let Some(qref) = t.child_value(node, "questionnaire").map(String::from) else {
        v.info(node, "required", "qr-no-questionnaire", "No questionnaire is identified, so no validation can be performed against the base questionnaire".into());
        return;
    };
    let qjson: Option<std::sync::Arc<Json>> = if let Some(id) = qref.strip_prefix('#') {
        t.children_named(node, "contained")
            .find(|&c| t.child_value(c, "id") == Some(id) && t.node(c).type_code == "Questionnaire")
            .map(|c| {
                let sub = subtree_json(v, c);
                std::sync::Arc::new(sub)
            })
    } else {
        v.ctx
            .fetch(&qref)
            .filter(|e| e.rtype == "Questionnaire")
            .and_then(|e| e.json())
    };
    let Some(q) = qjson else {
        if let Some(qn) = t.child(node, "questionnaire") {
            v.warning(qn, "not-found", "qr-questionnaire-not-found", format!("The questionnaire '{qref}' could not be resolved, so no validation can be performed against the base questionnaire"));
        }
        return;
    };
    let status = t.child_value(node, "status").unwrap_or("");
    let in_progress = !matches!(status, "completed" | "amended");
    let qitems: Vec<QItem> = list(&q, "item").into_iter().map(|j| QItem { j }).collect();
    let mut all = Vec::new();
    all_items(
        list(&q, "item").into_iter().map(|j| QItem { j }).collect(),
        &mut all,
    );
    let mut cx = QCtx {
        qr: node,
        in_progress,
        all: &all,
        q: &q,
    };
    validate_items(v, &mut cx, &qitems, node, false);
}

struct QCtx<'a> {
    qr: NodeId,
    in_progress: bool,
    all: &'a [QItem<'a>],
    q: &'a Json,
}

fn subtree_json(v: &VCtx, node: NodeId) -> Json {
    // build a standalone tree view of a contained resource and compose it
    let t = &v.tree;
    let mut sub = crate::model::Tree::new(t.format);
    fn copy(
        t: &crate::model::Tree,
        sub: &mut crate::model::Tree,
        id: NodeId,
        parent: Option<NodeId>,
    ) {
        let mut n = t.node(id).clone();
        n.children = vec![];
        n.parent = parent;
        let nid = sub.add(n);
        for &c in &t.node(id).children {
            copy(t, sub, c, Some(nid));
        }
    }
    copy(t, &mut sub, node, None);
    crate::compose::to_json(&sub)
}

fn validate_items(
    v: &mut VCtx,
    cx: &mut QCtx,
    qitems: &[QItem],
    parent: NodeId,
    _answer_level: bool,
) {
    let t = v.tree.clone();
    let ritems: Vec<NodeId> = t.children_named(parent, "item").collect();
    // unknown linkIds
    for &ri in &ritems {
        let link = t.child_value(ri, "linkId").unwrap_or("");
        if find_item(qitems, link).is_none() {
            v.error(
                parent,
                "structure",
                "qr-linkid-unknown",
                format!("LinkId '{link}' not found in questionnaire"),
            );
        }
    }
    for qi in qitems {
        let link = qi.link_id().to_string();
        let matches: Vec<NodeId> = ritems
            .iter()
            .copied()
            .filter(|&ri| t.child_value(ri, "linkId") == Some(link.as_str()))
            .collect();
        let enabled = is_enabled(v, cx, qi, parent);
        let _ = cx.all;
        if matches.is_empty() {
            if qi.required() && !cx.in_progress && enabled && qi.ty() != "display" {
                if qi.ty() == "group" {
                    v.error(
                        parent,
                        "required",
                        "qr-required-missing",
                        format!("No response found for required item with id = '{link}'"),
                    );
                } else {
                    v.error(
                        parent,
                        "required",
                        "qr-required-missing",
                        format!("No response answer found for required item '{link}'"),
                    );
                }
            }
            continue;
        }
        if matches.len() > 1 && !qi.repeats() && qi.ty() == "group" {
            for &m in &matches[1..] {
                v.error(
                    m,
                    "structure",
                    "qr-repeats",
                    "Only one response item with this linkId allowed".into(),
                );
            }
        }
        for &ri in &matches {
            if !enabled {
                let has_answer = t.child(ri, "answer").is_some() || t.child(ri, "item").is_some();
                if has_answer {
                    v.error(
                        ri,
                        "structure",
                        "qr-not-enabled",
                        format!(
                            "Item has answer, even though it is not enabled (item id = '{link}')"
                        ),
                    );
                }
                continue;
            }
            validate_item(v, cx, qi, ri);
        }
    }
}

fn validate_item(v: &mut VCtx, cx: &mut QCtx, qi: &QItem, ri: NodeId) {
    let t = v.tree.clone();
    let answers: Vec<NodeId> = t.children_named(ri, "answer").collect();
    let ty = qi.ty();
    // text should match
    if let (Some(rt), Some(qt)) = (t.child_value(ri, "text"), qi.j.str_at("text")) {
        if rt != qt {
            v.warning(
                ri,
                "value",
                "qr-text",
                format!(
                    "If text exists, it must match the questionnaire definition for linkId {}",
                    qi.link_id()
                ),
            );
        }
    }
    match ty {
        "group" => {
            if qi.required() && !cx.in_progress && t.child(ri, "item").is_none() {
                v.error(
                    ri,
                    "required",
                    "qr-group-empty",
                    "No sub-items found for required group".into(),
                );
            }
            if !answers.is_empty() {
                v.error(
                    ri,
                    "structure",
                    "qr-group-answer",
                    "Items of type group should not have answers".into(),
                );
            }
            validate_items(v, cx, &qi.items(), ri, false);
            return;
        }
        "display" => {
            if !answers.is_empty() {
                v.error(
                    ri,
                    "structure",
                    "qr-display-answer",
                    "Items of type display should not have answers".into(),
                );
            }
            return;
        }
        "question" if !answers.is_empty() => {
            v.error(
                ri,
                "structure",
                "qr-question-answer",
                "Items of type question should not have answers".into(),
            );
        }
        _ => {}
    }
    if answers.is_empty() && qi.required() && !cx.in_progress {
        v.error(
            ri,
            "required",
            "qr-required-answer",
            format!(
                "No response answer found for required item '{}'",
                qi.link_id()
            ),
        );
    }
    let occurs = |url: &str| -> Option<usize> {
        qi.ext(url)
            .and_then(|x| x.get("valueInteger"))
            .and_then(super::json_prim_text)
            .and_then(|n| n.parse().ok())
    };
    if let Some(maxo) = occurs("http://hl7.org/fhir/StructureDefinition/questionnaire-maxOccurs") {
        if answers.len() > maxo {
            v.error(
                ri,
                "structure",
                "qr-max-occurs",
                format!(
                    "The maximum number of answers is {maxo} but this has {} answers",
                    answers.len()
                ),
            );
        }
    }
    if let Some(mino) = occurs("http://hl7.org/fhir/StructureDefinition/questionnaire-minOccurs") {
        if answers.len() < mino && !cx.in_progress {
            v.error(
                ri,
                "structure",
                "qr-min-occurs",
                format!(
                    "The minimum number of answers is {mino} but this has {} answers",
                    answers.len()
                ),
            );
        }
    }
    if answers.len() > 1 && !qi.repeats() {
        for &a in &answers[1..] {
            v.error(
                a,
                "structure",
                "qr-answer-repeats",
                "Only one response answer item with this linkId allowed".into(),
            );
        }
    }
    for &a in &answers {
        let Some(val) = t.children_named(a, "value").next() else {
            continue;
        };
        let vt = t.node(val).type_code.clone();
        let allowed: &[&str] = match ty {
            "boolean" => &["boolean"],
            "decimal" => &["decimal"],
            "integer" => &["integer"],
            "date" => &["date"],
            "dateTime" => &["dateTime"],
            "time" => &["time"],
            "string" | "text" => &["string"],
            "url" => &["uri"],
            "choice" => {
                if constraint_allows_string(qi) {
                    &["Coding", "string", "integer", "date", "time", "Reference"]
                } else {
                    &["Coding", "integer", "date", "time", "string", "Reference"]
                }
            }
            "open-choice" => &["Coding", "string"],
            "attachment" => &["Attachment"],
            "reference" => &["Reference"],
            "quantity" => &["Quantity"],
            _ => &[],
        };
        if ty == "choice"
            && vt == "string"
            && qi.j.str_at("answerConstraint") == Some("optionsOnly")
        {
            let ac = qi.j.str_at("answerConstraint").unwrap_or("optionsOnly");
            v.error(
                a,
                "structure",
                "qr-answer-constraint",
                format!("The answer to the item {} is a string, but answerConstraint is '{ac}', so the answer has to be one of the options the questionnaire specifies", qi.link_id()),
            );
            continue;
        }
        if !allowed.is_empty() && !allowed.contains(&vt.as_str()) {
            let want = match ty {
                "string" | "text" => "string",
                "url" => "uri",
                "choice" | "open-choice" => "Coding",
                "attachment" => "Attachment",
                "reference" => "Reference",
                "quantity" => "Quantity",
                other => other,
            };
            v.error(
                val,
                "structure",
                "qr-answer-type",
                format!("Answer value must be of the type {want} not {vt}"),
            );
            continue;
        }
        check_options(v, cx, qi, a, val);
        check_limits(v, qi, val);
        check_sdc(v, cx, qi, val);
        if vt == "Attachment" {
            check_attachment(v, qi, a, val);
        }
        // nested items under answers
        let kids = qi.items();
        if !kids.is_empty() {
            validate_items(v, cx, &kids, a, true);
        }
    }
    // exclusive options
    if answers.len() > 1 {
        for &a in &answers {
            let Some(val) = t.children_named(a, "value").next() else {
                continue;
            };
            if t.node(val).type_code != "Coding" {
                continue;
            }
            let (sys, code) = (t.child_value(val, "system"), t.child_value(val, "code"));
            let exclusive = list(qi.j, "answerOption").iter().any(|o| {
                o.get("valueCoding")
                    .map(|c| c.str_at("system") == sys && c.str_at("code") == code)
                    .unwrap_or(false)
                    && list(o, "extension").iter().any(|x| {
                        x.str_at("url")
                        == Some(
                            "http://hl7.org/fhir/StructureDefinition/questionnaire-optionExclusive",
                        )
                        && x.get("valueBoolean").and_then(|b| b.as_bool()) == Some(true)
                    })
            });
            if exclusive {
                v.error(
                    a,
                    "business-rule",
                    "qr-exclusive",
                    format!("Selected answer {}#{} is an exclusive option - can't select anything else at the same time", sys.unwrap_or(""), code.unwrap_or("")),
                );
            }
        }
    }
    // items directly under a question item
    if t.child(ri, "item").is_some() {
        validate_items(v, cx, &qi.items(), ri, false);
    }
}

fn constraint_allows_string(qi: &QItem) -> bool {
    matches!(
        qi.j.str_at("answerConstraint"),
        Some("optionsOrString") | Some("optionsOrType")
    )
}

fn exts<'a>(qi: &QItem<'a>, url: &str) -> Vec<&'a Json> {
    list(qi.j, "extension")
        .into_iter()
        .filter(|x| x.str_at("url") == Some(url))
        .collect()
}

/// SDC rendering/entry constraints: regex, unit options, allowed reference types, value sets for strings.
fn check_sdc(v: &mut VCtx, cx: &QCtx, qi: &QItem, val: NodeId) {
    let t = v.tree.clone();
    let vt = t.node(val).type_code.clone();
    if vt == "string" {
        let s = t.node(val).value.clone().unwrap_or_default();
        if let Some(re) = qi
            .ext("http://hl7.org/fhir/StructureDefinition/regex")
            .and_then(|x| x.str_at("valueString"))
        {
            if let Ok(r) = regex::Regex::new(re) {
                if !r.is_match(&s) {
                    let fmt = qi
                        .ext("http://hl7.org/fhir/StructureDefinition/entryFormat")
                        .and_then(|x| x.str_at("valueString"))
                        .unwrap_or("");
                    v.error(val, "invalid", "qr-regex", format!("The answer '{s}' does not conform to the expected format '{fmt}' (regex '{re}')"));
                }
            }
        }
        if list(qi.j, "answerOption").is_empty() {
            if let Some(vs) = qi.j.str_at("answerValueSet") {
                let exp = if let Some(id) = vs.strip_prefix('#') {
                    match list(cx.q, "contained")
                        .into_iter()
                        .find(|c| c.str_at("id") == Some(id))
                    {
                        Some(j) => std::sync::Arc::new(terminology::expand_json(v.ctx, j)),
                        None => return,
                    }
                } else {
                    terminology::expand(v.ctx, vs)
                };
                if !exp.incomplete
                    && exp.unknown_systems.is_empty()
                    && !exp.codes.is_empty()
                    && !exp
                        .codes
                        .iter()
                        .any(|((_, c), d)| *c == s || d.as_deref() == Some(s.as_str()))
                {
                    v.error(val, "code-invalid", "qr-string-vs", format!("The value '{s}' is not in the list of allowed values (value set '{vs}')"));
                }
            }
        }
    }
    if vt == "Quantity" {
        let units = exts(
            qi,
            "http://hl7.org/fhir/StructureDefinition/questionnaire-unitOption",
        );
        if !units.is_empty() {
            let code = t.child_value(val, "code");
            let sys = t.child_value(val, "system");
            let ok = units.iter().any(|u| {
                u.get("valueCoding")
                    .map(|c| c.str_at("code") == code && c.str_at("system") == sys)
                    .unwrap_or(false)
            });
            if !ok {
                let allowed: Vec<String> = units
                    .iter()
                    .filter_map(|u| u.get("valueCoding"))
                    .map(|c| {
                        format!(
                            "{} (UCUM#{})",
                            c.str_at("display").unwrap_or(""),
                            c.str_at("code").unwrap_or("")
                        )
                    })
                    .collect();
                let desc = format!(
                    "{} {} (UCUM#{})",
                    t.child_value(val, "value").unwrap_or(""),
                    t.child_value(val, "unit").unwrap_or(""),
                    code.unwrap_or("null")
                );
                v.error(
                    val,
                    "code-invalid",
                    "qr-unit",
                    format!(
                        "The value {desc} has a unit that is not valid (allowed = {})",
                        allowed.join(",")
                    ),
                );
            }
        }
        if let Some(uvs) = qi
            .ext("http://hl7.org/fhir/StructureDefinition/questionnaire-unitValueSet")
            .and_then(|x| x.str_at("valueCanonical"))
        {
            let exp = terminology::expand(v.ctx, uvs);
            let code = t.child_value(val, "code");
            let sys = t.child_value(val, "system").unwrap_or(terminology::UCUM);
            let ok = code
                .map(|c| !matches!(exp.contains(sys, c, v.ctx), Membership::No))
                .unwrap_or(false);
            if !ok {
                let desc = format!(
                    "{} {} (UCUM#{})",
                    t.child_value(val, "value").unwrap_or(""),
                    t.child_value(val, "unit").unwrap_or(""),
                    code.unwrap_or("null")
                );
                v.error(
                    val,
                    "code-invalid",
                    "qr-unit-vs",
                    format!(
                        "The value {desc} has a unit that is not in the unit value set '{uvs}'"
                    ),
                );
            }
        }
    }
    if vt == "Reference" {
        let Some(r) = t.child_value(val, "reference").map(String::from) else {
            return;
        };
        if r.contains(char::is_whitespace) {
            v.error(
                val,
                "invalid",
                "qr-ref-invalid",
                format!("The reference '{r}' is not a valid reference"),
            );
        }
        let rt = r
            .split("/_history")
            .next()
            .unwrap_or(&r)
            .rsplit('/')
            .nth(1)
            .unwrap_or("")
            .to_string();
        if !rt.is_empty() && !r.starts_with('#') {
            if !v.ctx.is_resource_type(&rt) {
                v.error(
                    val,
                    "invalid",
                    "qr-ref-type",
                    format!("The resource type {rt} in the reference {r} is not valid"),
                );
            } else {
                let allowed: Vec<&str> = exts(
                    qi,
                    "http://hl7.org/fhir/StructureDefinition/questionnaire-referenceResource",
                )
                .iter()
                .filter_map(|x| x.str_at("valueCode"))
                .collect();
                if !allowed.is_empty() && !allowed.contains(&rt.as_str()) {
                    v.error(val, "invalid", "qr-ref-type", format!("The resource type '{rt}' in the reference {r} is not allowed (allowed = {})", allowed.join(",")));
                }
            }
        }
    }
}

fn check_attachment(v: &mut VCtx, qi: &QItem, answer: NodeId, val: NodeId) {
    let t = v.tree.clone();
    if let Some(ct) = t.child_value(val, "contentType") {
        let allowed: Vec<&str> = list(qi.j, "extension")
            .into_iter()
            .filter(|x| x.str_at("url") == Some("http://hl7.org/fhir/StructureDefinition/mimeType"))
            .filter_map(|x| x.str_at("valueCode"))
            .collect();
        if !allowed.is_empty() && !allowed.contains(&ct) {
            v.error(
                answer,
                "structure",
                "qr-attachment-type",
                format!(
                    "The mime type {ct} is not valid for this answer (allowed = {})",
                    allowed.join(", ")
                ),
            );
        }
    }
    let actual = t.child_value(val, "data").map(|d| {
        use base64::Engine as _;
        let compact: String = d.chars().filter(|c| !c.is_whitespace()).collect();
        base64::engine::general_purpose::STANDARD
            .decode(compact.as_bytes())
            .map(|b| b.len())
            .unwrap_or(0)
    });
    if let Some(max) = list(qi.j, "extension")
        .into_iter()
        .find(|x| x.str_at("url") == Some("http://hl7.org/fhir/StructureDefinition/maxSize"))
        .and_then(|x| x.get("valueDecimal").and_then(super::json_prim_text))
    {
        let size = actual.or_else(|| t.child_value(val, "size").and_then(|s| s.parse().ok()));
        if let (Some(size), Ok(m)) = (size, max.parse::<f64>()) {
            if size as f64 > m {
                v.error(
                    answer,
                    "structure",
                    "qr-attachment-size",
                    format!("The attachment is too large (allowed = {max}, found = {size})"),
                );
            }
        }
    }
}

fn check_options(v: &mut VCtx, cx: &QCtx, qi: &QItem, answer: NodeId, val: NodeId) {
    let t = v.tree.clone();
    let vt = t.node(val).type_code.clone();
    let options = list(qi.j, "answerOption");
    if let Some(vs) = qi.j.str_at("answerValueSet") {
        if vt != "Coding" {
            return;
        }
        let (Some(sys), Some(code)) = (t.child_value(val, "system"), t.child_value(val, "code"))
        else {
            return;
        };
        let exp = if let Some(id) = vs.strip_prefix('#') {
            match list(cx.q, "contained").into_iter().find(|c| {
                c.str_at("id") == Some(id) && c.str_at("resourceType") == Some("ValueSet")
            }) {
                Some(vsj) => std::sync::Arc::new(terminology::expand_json(v.ctx, vsj)),
                None => return,
            }
        } else {
            terminology::expand(v.ctx, vs)
        };
        if matches!(exp.contains(sys, code, v.ctx), Membership::No) {
            v.error(answer, "code-invalid", "qr-option-vs", format!("The code '{code}' in the system '{sys}' is not in the options value set ({vs}) specified by the questionnaire"));
        }
        return;
    }
    if options.is_empty() {
        return;
    }
    let typed: Vec<(String, &Json)> = options.iter().filter_map(|o| value_of(o)).collect();
    let want_type = match vt.as_str() {
        "Coding" => "Coding",
        "string" => "String",
        "integer" => "Integer",
        "date" => "Date",
        "time" => "Time",
        "Reference" => "Reference",
        _ => return,
    };
    let same: Vec<&Json> = typed
        .iter()
        .filter(|(ty, _)| ty == want_type)
        .map(|(_, j)| *j)
        .collect();
    if same.is_empty() {
        if vt == "string" && constraint_allows_string(qi) {
            return;
        }
        v.error(
            answer,
            "structure",
            "qr-option-type",
            format!("Option list has no option values of type {}", vt),
        );
        return;
    }
    let found = match vt.as_str() {
        "Coding" => {
            let sys = t.child_value(val, "system");
            let code = t.child_value(val, "code");
            same.iter()
                .any(|o| o.str_at("system") == sys && o.str_at("code") == code)
        }
        _ => {
            let s = t.node(val).value.clone().unwrap_or_default();
            same.iter()
                .any(|o| super::json_prim_text(o).as_deref() == Some(s.as_str()))
        }
    };
    if !found {
        if vt == "string" && constraint_allows_string(qi) {
            return;
        }
        let msg = match vt.as_str() {
            "Coding" => format!(
                "The code '{}' in the system '{}' is not in the options list",
                t.child_value(val, "code").unwrap_or(""),
                t.child_value(val, "system").unwrap_or("")
            ),
            "string" => format!(
                "The string {} is not in the set of permitted values",
                t.node(val).value.clone().unwrap_or_default()
            ),
            "integer" => format!(
                "The integer {} is not in the set of permitted values",
                t.node(val).value.clone().unwrap_or_default()
            ),
            "date" => format!(
                "The date {} is not in the set of permitted values",
                t.node(val).value.clone().unwrap_or_default()
            ),
            "time" => format!(
                "The time {} is not in the set of permitted values",
                t.node(val).value.clone().unwrap_or_default()
            ),
            _ => "The value is not in the list of allowed values".into(),
        };
        let target = if vt == "Coding" { answer } else { val };
        v.error(target, "structure", "qr-option", msg);
    }
}

fn check_limits(v: &mut VCtx, qi: &QItem, val: NodeId) {
    let t = v.tree.clone();
    let vt = t.node(val).type_code.clone();
    let value = t.node(val).value.clone();
    let cmp = |a: &str, b: &Json, vt: &str| -> Option<Ordering> {
        let bt = super::json_prim_text(b)?;
        match vt {
            "integer" | "decimal" => Some(parse_decimal(a)?.cmp(&parse_decimal(&bt)?)),
            "date" | "dateTime" => DT::parse_datetime(a)?
                .compare(&DT::parse_datetime(&bt)?)
                .or_else(|| Some(a.cmp(bt.as_str()))),
            "time" => DT::parse_time(a)?.compare(&DT::parse_time(&bt)?),
            _ => None,
        }
    };
    if let Some(a) = &value {
        for (url, is_min) in [
            ("http://hl7.org/fhir/StructureDefinition/minValue", true),
            ("http://hl7.org/fhir/StructureDefinition/maxValue", false),
        ] {
            if let Some(x) = qi.ext(url) {
                if let Some((_, b)) = value_of(x) {
                    if let Some(o) = cmp(a, b, &vt) {
                        let bt = super::json_prim_text(b).unwrap_or_default();
                        if is_min && o == Ordering::Less {
                            v.error(
                                val,
                                "invariant",
                                "qr-min",
                                format!("The value {a} is less than the allowed minimum of {bt}"),
                            );
                        }
                        if !is_min && o == Ordering::Greater {
                            v.error(
                                val,
                                "invariant",
                                "qr-max",
                                format!(
                                    "The value {a} is greater than the allowed maximum of {bt}"
                                ),
                            );
                        }
                    }
                }
            }
        }
        if vt == "decimal" {
            if let Some(x) = qi.ext("http://hl7.org/fhir/StructureDefinition/maxDecimalPlaces") {
                if let Some(JsonKind::Number(n)) = x.get("valueInteger").map(|j| &j.kind) {
                    let places = a.split_once('.').map(|(_, f)| f.len()).unwrap_or(0);
                    if places > n.parse().unwrap_or(usize::MAX) {
                        v.error(
                            val,
                            "invariant",
                            "qr-decimals",
                            format!("The value {a} has too many decimal places (limit = {n})"),
                        );
                    }
                }
            }
        }
        if vt == "string" {
            if let Some(JsonKind::Number(n)) = qi.j.get("maxLength").map(|j| &j.kind) {
                if a.chars().count() > n.parse().unwrap_or(usize::MAX) {
                    v.error(
                        val,
                        "too-long",
                        "qr-maxlength",
                        format!("The answer is longer than the maximum length of {n}"),
                    );
                }
            }
        }
    }
    if vt == "Quantity" {
        let qv = t.child_value(val, "value").and_then(parse_decimal);
        let qu = t.child_value(val, "code").map(String::from);
        let qs = t.child_value(val, "system").map(String::from);
        for (url, is_min) in [
            ("http://hl7.org/fhir/StructureDefinition/minValue", true),
            ("http://hl7.org/fhir/StructureDefinition/maxValue", false),
            ("http://hl7.org/fhir/StructureDefinition/minQuantity", true),
            (
                "http://hl7.org/fhir/uv/sdc/StructureDefinition/sdc-questionnaire-minQuantity",
                true,
            ),
            (
                "http://hl7.org/fhir/uv/sdc/StructureDefinition/sdc-questionnaire-maxQuantity",
                false,
            ),
            ("http://hl7.org/fhir/StructureDefinition/maxQuantity", false),
        ] {
            let Some(x) = qi.ext(url) else { continue };
            let Some(b) = x.get("valueQuantity") else {
                continue;
            };
            let bv = b
                .get("value")
                .and_then(super::json_prim_text)
                .and_then(|s| parse_decimal(&s));
            let bu = b.str_at("code").map(String::from);
            let bs = b.str_at("system").map(String::from);
            let (Some(qv), Some(bv)) = (qv, bv) else {
                continue;
            };
            let desc_q = format!(
                "{} {}",
                qv,
                t.child_value(val, "unit").or(qu.as_deref()).unwrap_or("")
            );
            let desc_b = format!(
                "{} {}",
                bv,
                b.str_at("unit").or(bu.as_deref()).unwrap_or("")
            );
            let ucum = Some(terminology::UCUM.to_string());
            if qs != ucum || bs != ucum || qu.is_none() || bu.is_none() {
                let w = if is_min { "minimum" } else { "maximum" };
                v.error(val, "invariant", "qr-qty-units", format!("The quantity {desc_q} cannot be compared to the allowed {w} of {desc_b} because no formal units are specified"));
                continue;
            }
            let (Some((k1, f1)), Some((k2, f2))) = (
                crate::ucum::canonical(qu.as_deref().unwrap()),
                crate::ucum::canonical(bu.as_deref().unwrap()),
            ) else {
                continue;
            };
            if k1 != k2 {
                let w = if is_min { "minimum" } else { "maximum" };
                v.error(
                    val,
                    "invariant",
                    "qr-qty-units",
                    format!(
                        "The quantity {desc_q} cannot be compared to the allowed {w} of {desc_b}"
                    ),
                );
                continue;
            }
            let o = (qv * f1).cmp(&(bv * f2));
            if is_min && o == Ordering::Less {
                v.error(
                    val,
                    "invariant",
                    "qr-qty-min",
                    format!("The quantity {desc_q} is less than the allowed minimum of {desc_b}"),
                );
            }
            if !is_min && o == Ordering::Greater {
                v.error(
                    val,
                    "invariant",
                    "qr-qty-max",
                    format!(
                        "The quantity {desc_q} is greater than the allowed maximum of {desc_b}"
                    ),
                );
            }
        }
    }
}

/// Evaluate enableWhen for a questionnaire item.
fn is_enabled(v: &VCtx, cx: &QCtx, qi: &QItem, parent: NodeId) -> bool {
    let conds = list(qi.j, "enableWhen");
    if conds.is_empty() {
        return true;
    }
    let behavior = qi.j.str_at("enableBehavior").unwrap_or("all");
    let results: Vec<bool> = conds
        .iter()
        .map(|c| eval_condition(v, cx, c, parent))
        .collect();
    if behavior == "any" {
        results.iter().any(|b| *b)
    } else {
        results.iter().all(|b| *b)
    }
}

fn answers_for(v: &VCtx, root: NodeId, link: &str) -> Vec<NodeId> {
    let t = &v.tree;
    let mut out = Vec::new();
    let mut stack = vec![root];
    while let Some(n) = stack.pop() {
        for c in &t.node(n).children {
            let cn = t.node(*c);
            if cn.name == "item" {
                if t.child_value(*c, "linkId") == Some(link) {
                    for a in t.children_named(*c, "answer") {
                        if let Some(val) = t.children_named(a, "value").next() {
                            out.push(val);
                        }
                    }
                }
                stack.push(*c);
            } else if cn.name == "answer" {
                stack.push(*c);
            }
        }
        let _ = Kind::Complex;
    }
    out
}

fn eval_condition(v: &VCtx, cx: &QCtx, c: &Json, scope: NodeId) -> bool {
    let Some(q) = c.str_at("question") else {
        return true;
    };
    let op = c.str_at("operator").unwrap_or("=");
    let answers = {
        // nearest enclosing scope that has an answer for the question
        let mut sc = scope;
        loop {
            let found = answers_for(v, sc, q);
            if !found.is_empty() || sc == cx.qr {
                break found;
            }
            match v.tree.node(sc).parent {
                Some(p) => sc = p,
                None => break found,
            }
        }
    };
    let Some(aval) = c.as_object().and_then(|o| {
        o.iter()
            .find(|(k, _, _)| k.starts_with("answer") && k.len() > 6)
            .map(|(_, _, v)| v)
    }) else {
        return true;
    };
    let _ = cx.all;
    if op == "exists" {
        let want = aval.as_bool().unwrap_or(true);
        return (!answers.is_empty()) == want;
    }
    let t = &v.tree;
    let matches = |val: NodeId| -> Option<Ordering> {
        let n = t.node(val);
        match n.type_code.as_str() {
            "Coding" => {
                let same = t.child_value(val, "system") == aval.str_at("system")
                    && t.child_value(val, "code") == aval.str_at("code");
                Some(if same {
                    Ordering::Equal
                } else {
                    Ordering::Less
                })
            }
            "Quantity" => {
                let a = t.child_value(val, "value").and_then(parse_decimal)?;
                let b = aval
                    .get("value")
                    .and_then(super::json_prim_text)
                    .and_then(|s| parse_decimal(&s))?;
                Some(a.cmp(&b))
            }
            "Reference" => Some(
                if t.child_value(val, "reference") == aval.str_at("reference") {
                    Ordering::Equal
                } else {
                    Ordering::Less
                },
            ),
            tc => {
                let a = n.value.clone()?;
                let b = super::json_prim_text(aval)?;
                match tc {
                    "integer" | "decimal" => Some(parse_decimal(&a)?.cmp(&parse_decimal(&b)?)),
                    "date" | "dateTime" => {
                        DT::parse_datetime(&a)?.compare(&DT::parse_datetime(&b)?)
                    }
                    "time" => DT::parse_time(&a)?.compare(&DT::parse_time(&b)?),
                    _ => Some(a.cmp(&b)),
                }
            }
        }
    };
    let any =
        |f: &dyn Fn(Ordering) -> bool| answers.iter().any(|&a| matches(a).map(f).unwrap_or(false));
    match op {
        "=" => any(&|o| o == Ordering::Equal),
        "!=" => answers.is_empty() || answers.iter().all(|&a| matches(a) != Some(Ordering::Equal)),
        ">" => any(&|o| o == Ordering::Greater),
        "<" => any(&|o| o == Ordering::Less),
        ">=" => any(&|o| o != Ordering::Less),
        "<=" => any(&|o| o != Ordering::Greater),
        _ => true,
    }
}
