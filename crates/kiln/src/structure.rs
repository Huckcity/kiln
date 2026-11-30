//! Compiled StructureDefinitions: the snapshot as an indexed element tree
//! (children, slices, content references) with the ElementDefinition facts the
//! validator needs.

use crate::context::{list, Context};
use crate::json::{Json, JsonKind};

pub const UNBOUNDED: u32 = u32::MAX;

#[derive(Debug, Clone)]
pub struct TypeRef {
    pub code: String,
    pub profiles: Vec<String>,
    /// elementdefinition-profile-element: the element within each profile that applies
    pub profile_elements: Vec<Option<String>>,
    pub target_profiles: Vec<String>,
    pub aggregation: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct Binding {
    pub strength: String,
    pub value_set: Option<String>,
    pub description: Option<String>,
    pub additional: Vec<(String, String)>, // (purpose, valueSet) from additional-binding extensions
    pub max_value_set: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Constraint {
    pub key: String,
    pub severity: String,
    pub human: String,
    pub expression: Option<String>,
    pub source: Option<String>,
    pub best_practice: bool,
}

#[derive(Debug, Clone)]
pub struct Discriminator {
    pub kind: String,
    pub path: String,
}

#[derive(Debug, Clone)]
pub struct Slicing {
    pub discriminators: Vec<Discriminator>,
    pub ordered: bool,
    pub rules: String,
}

#[derive(Debug, Clone)]
pub struct ElemDef {
    pub id: String,
    pub path: String,
    pub name: String, // last path segment, e.g. "value[x]"
    pub slice_name: Option<String>,
    pub min: u32,
    pub max: u32,
    pub base_max: Option<u32>,
    pub base_path: Option<String>,
    pub types: Vec<TypeRef>,
    pub content_reference: Option<String>,
    pub fixed: Option<(String, Json)>,
    pub pattern: Option<(String, Json)>,
    pub binding: Option<Binding>,
    pub constraints: Vec<Constraint>,
    pub slicing: Option<Slicing>,
    pub max_length: Option<usize>,
    pub min_value: Option<(String, Json)>,
    pub max_value: Option<(String, Json)>,
    pub must_support: bool,
    pub is_modifier: bool,
    pub is_summary: bool,
    pub representation: Vec<String>,
    pub short: Option<String>,
    pub children: Vec<usize>,
    pub slices: Vec<usize>,
    pub slice_of: Option<usize>,
    pub parent: Option<usize>,
    pub raw: Json,
}

impl ElemDef {
    pub fn is_choice(&self) -> bool {
        self.name.ends_with("[x]")
    }
    pub fn base_name(&self) -> &str {
        self.name.trim_end_matches("[x]")
    }
    pub fn is_repeating(&self) -> bool {
        self.max > 1 || self.base_max.map(|m| m > 1).unwrap_or(false)
    }
    pub fn single_type(&self) -> Option<&str> {
        if self.types.len() == 1 {
            Some(&self.types[0].code)
        } else {
            None
        }
    }
    pub fn type_codes(&self) -> Vec<&str> {
        self.types.iter().map(|t| t.code.as_str()).collect()
    }
    pub fn has_representation(&self, r: &str) -> bool {
        self.representation.iter().any(|x| x == r)
    }
}

#[derive(Debug)]
pub struct StructDef {
    pub url: String,
    pub version: Option<String>,
    pub name: String,
    pub type_: String,
    pub kind: String,
    pub abstract_: bool,
    pub derivation: String,
    pub base_definition: Option<String>,
    pub elements: Vec<ElemDef>,
    pub contexts: Vec<(String, String)>,
    pub context_invariants: Vec<String>,
    pub status: Option<String>,
    pub raw: Json,
    pub snapshot_generated: bool,
}

pub fn parse_card_max(s: &str) -> u32 {
    if s == "*" {
        UNBOUNDED
    } else {
        s.parse().unwrap_or(UNBOUNDED)
    }
}

fn value_x(j: &Json, prefix: &str) -> Option<(String, Json)> {
    for (k, _, v) in j.as_object()? {
        if let Some(t) = k.strip_prefix(prefix) {
            if !t.is_empty() && t.chars().next().unwrap().is_ascii_uppercase() {
                return Some((t.to_string(), v.clone()));
            }
        }
    }
    None
}

pub fn ext_values<'a>(j: &'a Json, url: &str) -> Vec<&'a Json> {
    list(j, "extension")
        .into_iter()
        .filter(|e| e.str_at("url") == Some(url))
        .collect()
}

pub fn parse_elemdef(e: &Json) -> ElemDef {
    let path = e.str_at("path").unwrap_or("").to_string();
    let name = path.rsplit('.').next().unwrap_or("").to_string();
    let types = list(e, "type")
        .into_iter()
        .map(|t| {
            let mut code = t.str_at("code").unwrap_or("").to_string();
            // FHIRPath type extension for primitive values (System.String etc.)
            if code.is_empty() || code.starts_with("http://hl7.org/fhirpath/System.") {
                for x in ext_values(t, "http://hl7.org/fhir/StructureDefinition/structuredefinition-fhir-type") {
                    if let Some(v) = x.str_at("valueUrl").or(x.str_at("valueUri")) {
                        code = v.to_string();
                    }
                }
            }
            let profiles: Vec<String> = list(t, "profile").into_iter().filter_map(|p| p.as_str().map(String::from)).collect();
            let unds = list(t, "_profile");
            let profile_elements = (0..profiles.len())
                .map(|i| {
                    unds.get(i).and_then(|u| {
                        ext_values(u, "http://hl7.org/fhir/StructureDefinition/elementdefinition-profile-element").first().and_then(|x| x.str_at("valueString")).map(String::from)
                    })
                })
                .collect();
            TypeRef {
                code,
                profile_elements,
                profiles,
                target_profiles: list(t, "targetProfile").into_iter().filter_map(|p| p.as_str().map(String::from)).collect(),
                aggregation: list(t, "aggregation").into_iter().filter_map(|p| p.as_str().map(String::from)).collect(),
            }
        })
        .collect();
    let binding = e.get("binding").map(|b| {
        let mut additional = vec![];
        for x in ext_values(
            b,
            "http://hl7.org/fhir/tools/StructureDefinition/additional-binding",
        ) {
            let purpose = list(x, "extension")
                .iter()
                .find(|s| s.str_at("url") == Some("purpose"))
                .and_then(|s| s.str_at("valueCode"))
                .unwrap_or("")
                .to_string();
            let vs = list(x, "extension")
                .iter()
                .find(|s| s.str_at("url") == Some("valueSet"))
                .and_then(|s| s.str_at("valueCanonical"))
                .unwrap_or("")
                .to_string();
            additional.push((purpose, vs));
        }
        let max_value_set = ext_values(
            b,
            "http://hl7.org/fhir/StructureDefinition/elementdefinition-maxValueSet",
        )
        .first()
        .and_then(|x| x.str_at("valueCanonical").or(x.str_at("valueUri")))
        .map(String::from);
        Binding {
            strength: b.str_at("strength").unwrap_or("").to_string(),
            value_set: b
                .str_at("valueSet")
                .or(b
                    .get("valueSetReference")
                    .and_then(|r| r.str_at("reference")))
                .or(b.str_at("valueSetUri"))
                .map(String::from),
            description: b.str_at("description").map(String::from),
            additional,
            max_value_set,
        }
    });
    let constraints = list(e, "constraint")
        .into_iter()
        .map(|c| Constraint {
            key: c.str_at("key").unwrap_or("").to_string(),
            severity: c.str_at("severity").unwrap_or("error").to_string(),
            human: c.str_at("human").unwrap_or("").to_string(),
            expression: c.str_at("expression").map(String::from),
            source: c.str_at("source").map(String::from),
            best_practice: ext_values(
                c,
                "http://hl7.org/fhir/StructureDefinition/elementdefinition-bestpractice",
            )
            .iter()
            .any(|x| x.get("valueBoolean").and_then(|b| b.as_bool()) == Some(true)),
        })
        .collect();
    let slicing = e.get("slicing").map(|s| Slicing {
        discriminators: list(s, "discriminator")
            .into_iter()
            .map(|d| Discriminator {
                kind: d.str_at("type").unwrap_or("value").to_string(),
                path: d.str_at("path").unwrap_or("$this").to_string(),
            })
            .collect(),
        ordered: s.get("ordered").and_then(|b| b.as_bool()).unwrap_or(false),
        rules: s.str_at("rules").unwrap_or("open").to_string(),
    });
    let max_length = match e.get("maxLength").map(|m| &m.kind) {
        Some(JsonKind::Number(n)) => n.parse().ok(),
        _ => None,
    };
    let min = match e.get("min").map(|m| &m.kind) {
        Some(JsonKind::Number(n)) => n.parse().unwrap_or(0),
        _ => 0,
    };
    ElemDef {
        id: e
            .str_at("id")
            .map(String::from)
            .unwrap_or_else(|| path.clone()),
        name,
        path,
        slice_name: e.str_at("sliceName").map(String::from),
        min,
        max: e.str_at("max").map(parse_card_max).unwrap_or(UNBOUNDED),
        base_max: e
            .get("base")
            .and_then(|b| b.str_at("max"))
            .map(parse_card_max),
        base_path: e
            .get("base")
            .and_then(|b| b.str_at("path"))
            .map(String::from),
        types,
        content_reference: e.str_at("contentReference").map(String::from),
        fixed: value_x(e, "fixed"),
        pattern: value_x(e, "pattern"),
        binding,
        constraints,
        slicing,
        max_length,
        min_value: value_x(e, "minValue"),
        max_value: value_x(e, "maxValue"),
        must_support: e
            .get("mustSupport")
            .and_then(|b| b.as_bool())
            .unwrap_or(false),
        is_modifier: e
            .get("isModifier")
            .and_then(|b| b.as_bool())
            .unwrap_or(false),
        is_summary: e
            .get("isSummary")
            .and_then(|b| b.as_bool())
            .unwrap_or(false),
        representation: list(e, "representation")
            .into_iter()
            .filter_map(|r| r.as_str().map(String::from))
            .collect(),
        short: e.str_at("short").map(String::from),
        children: vec![],
        slices: vec![],
        slice_of: None,
        parent: None,
        raw: e.clone(),
    }
}

impl StructDef {
    pub fn compile(j: &Json, ctx: &Context) -> Option<StructDef> {
        let mut generated = false;
        let snapshot_elems: Vec<Json> = match j
            .get("snapshot")
            .and_then(|s| s.get("element"))
            .and_then(|e| e.as_array())
        {
            Some(a) if !a.is_empty() => a.to_vec(),
            _ => {
                generated = true;
                crate::snapshot::generate(j, ctx)?
            }
        };
        let elements: Vec<ElemDef> = snapshot_elems.iter().map(parse_elemdef).collect();
        let mut sd = StructDef {
            url: j.str_at("url").unwrap_or("").to_string(),
            version: j.str_at("version").map(String::from),
            name: j.str_at("name").unwrap_or("").to_string(),
            type_: j.str_at("type").unwrap_or("").to_string(),
            kind: j.str_at("kind").unwrap_or("").to_string(),
            abstract_: j.get("abstract").and_then(|b| b.as_bool()).unwrap_or(false),
            derivation: j
                .str_at("derivation")
                .unwrap_or("specialization")
                .to_string(),
            base_definition: j.str_at("baseDefinition").map(String::from),
            elements,
            contexts: list(j, "context")
                .into_iter()
                .map(|c| {
                    (
                        c.str_at("type").unwrap_or("element").to_string(),
                        c.str_at("expression").unwrap_or("").to_string(),
                    )
                })
                .collect(),
            context_invariants: list(j, "contextInvariant")
                .into_iter()
                .filter_map(|c| c.as_str().map(String::from))
                .collect(),
            status: j.str_at("status").map(String::from),
            raw: j.clone(),
            snapshot_generated: generated,
        };
        // R4 contexts can be plain strings (STU3 style "contextType" + "context")
        if sd.contexts.is_empty() {
            if let Some(ct) = j.str_at("contextType") {
                sd.contexts = list(j, "context")
                    .into_iter()
                    .filter_map(|c| c.as_str())
                    .map(|c| (ct.to_string(), c.to_string()))
                    .collect();
            }
        }
        sd.link();
        Some(sd)
    }

    fn link(&mut self) {
        let mut stack: Vec<usize> = Vec::new();
        for i in 0..self.elements.len() {
            let path = self.elements[i].path.clone();
            while let Some(&top) = stack.last() {
                let tp = &self.elements[top].path;
                if path.len() > tp.len()
                    && path.starts_with(tp.as_str())
                    && path.as_bytes()[tp.len()] == b'.'
                {
                    break;
                }
                // same path: this may be a slice of the top
                if tp == &path {
                    break;
                }
                stack.pop();
            }
            // if stack top has identical path, this is a slice (or a sibling slice)
            let mut parent = stack.last().copied();
            let mut base_for_slice = None;
            if let Some(p) = parent {
                if self.elements[p].path == path {
                    // find the unsliced base element
                    stack.pop();
                    parent = stack.last().copied();
                    let mut b = p;
                    while let Some(so) = self.elements[b].slice_of {
                        b = so;
                    }
                    base_for_slice = Some(b);
                }
            }
            if i == 0 {
                stack.push(0);
                continue;
            }
            self.elements[i].parent = parent;
            if let Some(b) = base_for_slice {
                // re-slicing "a/b": attach to slice "a"
                let mut target = b;
                if let Some(sn) = self.elements[i].slice_name.clone() {
                    if let Some((head, _)) = sn.rsplit_once('/') {
                        if let Some(&s) = self.elements[b]
                            .slices
                            .iter()
                            .find(|&&s| self.elements[s].slice_name.as_deref() == Some(head))
                        {
                            target = s;
                        }
                    }
                }
                if self.elements[i].slice_name.is_some() {
                    self.elements[i].slice_of = Some(target);
                    self.elements[target].slices.push(i);
                } else {
                    // duplicate unsliced path (malformed); treat as child of parent
                    if let Some(p) = parent {
                        self.elements[p].children.push(i);
                    }
                }
            } else if let Some(p) = parent {
                self.elements[p].children.push(i);
            }
            stack.push(i);
        }
    }

    pub fn root(&self) -> &ElemDef {
        &self.elements[0]
    }

    /// Children of element `i`. If the element has no nested children and a
    /// content reference, the referenced element's children are used.
    pub fn children_of(&self, i: usize) -> Option<&[usize]> {
        let e = &self.elements[i];
        if !e.children.is_empty() {
            return Some(&e.children);
        }
        if let Some(cr) = &e.content_reference {
            let target = cr.rsplit_once('#').map(|(_, t)| t).unwrap_or(cr);
            if let Some(t) = self
                .find_by_id(target)
                .or_else(|| self.find_by_path(target))
            {
                let te = &self.elements[t];
                if !te.children.is_empty() {
                    return Some(&te.children);
                }
            }
        }
        None
    }

    pub fn content_ref_target(&self, i: usize) -> Option<usize> {
        let cr = self.elements[i].content_reference.as_ref()?;
        let target = cr.rsplit_once('#').map(|(_, t)| t).unwrap_or(cr);
        self.find_by_id(target)
            .or_else(|| self.find_by_path(target))
    }

    pub fn find_by_id(&self, id: &str) -> Option<usize> {
        self.elements.iter().position(|e| e.id == id)
    }
    pub fn find_by_path(&self, path: &str) -> Option<usize> {
        self.elements
            .iter()
            .position(|e| e.path == path && e.slice_name.is_none())
    }

    /// Find the child definition of `parent` matching a JSON/XML property name.
    /// Returns (child index, resolved type code for choices).
    pub fn match_child(&self, parent: usize, name: &str) -> Option<(usize, Option<String>)> {
        let kids = self.children_of(parent)?;
        for &k in kids {
            let e = &self.elements[k];
            if e.name == name {
                return Some((k, None));
            }
        }
        for &k in kids {
            let e = &self.elements[k];
            if e.is_choice() {
                let base = e.base_name();
                if let Some(rest) = name.strip_prefix(base) {
                    if rest.is_empty() {
                        continue;
                    }
                    for t in &e.types {
                        if type_suffix_matches(&t.code, rest) {
                            return Some((k, Some(t.code.clone())));
                        }
                    }
                    // choice with "*" types (R4 extension value[x] lists them all) or unknown
                    if rest
                        .chars()
                        .next()
                        .map(|c| c.is_ascii_uppercase())
                        .unwrap_or(false)
                        && e.types.is_empty()
                    {
                        return Some((k, Some(lower_first(rest))));
                    }
                }
            }
        }
        None
    }

    pub fn is_profile(&self) -> bool {
        self.derivation == "constraint"
    }
}

pub fn lower_first(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_lowercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

pub fn upper_first(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

pub fn type_suffix_matches(code: &str, suffix: &str) -> bool {
    let tail = code.rsplit('/').next().unwrap_or(code);
    upper_first(tail) == suffix
}
