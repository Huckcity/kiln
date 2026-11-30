//! Local terminology: ValueSet expansion (compose include/exclude, filters,
//! nested value sets, pre-expanded value sets) and CodeSystem lookups,
//! with UCUM handled as a computable code system.

use crate::context::{list, Context};
use crate::json::Json;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

pub const UCUM: &str = "http://unitsofmeasure.org";

/// Systems that are well known but too large to ship; codes from them can only be
/// checked by a terminology server.
pub fn is_external_system(system: &str) -> bool {
    matches!(
        system,
        "http://snomed.info/sct"
            | "http://loinc.org"
            | "http://www.nlm.nih.gov/research/umls/rxnorm"
            | "http://hl7.org/fhir/sid/icd-10"
            | "http://hl7.org/fhir/sid/icd-10-cm"
            | "http://hl7.org/fhir/sid/icd-9-cm"
            | "http://www.ama-assn.org/go/cpt"
            | "http://hl7.org/fhir/sid/ndc"
            | "http://hl7.org/fhir/sid/cvx"
            | "urn:ietf:bcp:47"
            | "urn:ietf:bcp:13"
            | "urn:iso:std:iso:3166"
            | "urn:iso:std:iso:3166:-2"
            | "urn:iso:std:iso:4217"
            | "http://unstats.un.org/unsd/methods/m49/m49.htm"
            | "http://www.whocc.no/atc"
            | "http://nucc.org/provider-taxonomy"
            | "http://www.nubc.org/patient-discharge"
            | "https://www.usps.com/"
            | "http://hl7.org/fhir/sid/us-npi"
            | "http://hl7.org/fhir/sid/us-ssn"
            | "http://fdasis.nlm.nih.gov"
            | "urn:oid:2.16.840.1.113883.6.238"
            | "http://varnomen.hgvs.org"
            | "http://www.genenames.org"
            | "http://www.ensembl.org"
            | "http://www.ncbi.nlm.nih.gov/clinvar"
            | "http://sequenceontology.org"
            | "http://hl7.org/fhir/sid/dsm5"
            | "http://dicom.nema.org/resources/ontology/DCM"
            | "urn:ietf:rfc:3986"
            | "http://www.ada.org/cdt"
            | "http://hl7.org/fhir/sid/icd-10-pcs"
            | "http://www.cms.gov/Medicare/Coding/ICD10"
            | "http://terminology.hl7.org/CodeSystem/umls"
            | "http://ncimeta.nci.nih.gov"
            | "http://ncit.nci.nih.gov"
            | "http://www.nlm.nih.gov/research/umls/rxnorm/"
    )
}

#[derive(Debug, Clone)]
pub struct Concept {
    pub code: String,
    pub display: Option<String>,
    pub designations: Vec<String>,
    pub parents: Vec<String>,
    pub abstract_: bool,
    pub inactive: bool,
    pub deprecated: bool,
}

/// A compiled CodeSystem.
#[derive(Debug)]
pub struct CodeSys {
    pub url: String,
    pub version: Option<String>,
    pub content: String,
    pub case_sensitive: bool,
    pub concepts: HashMap<String, Concept>,
    pub order: Vec<String>,
    pub status: Option<String>,
    pub experimental: bool,
    pub supplements: Option<String>,
}

impl CodeSys {
    pub fn compile(j: &Json) -> CodeSys {
        let mut cs = CodeSys {
            url: j.str_at("url").unwrap_or("").to_string(),
            version: j.str_at("version").map(String::from),
            content: j.str_at("content").unwrap_or("complete").to_string(),
            case_sensitive: j
                .get("caseSensitive")
                .and_then(|b| b.as_bool())
                .unwrap_or(true),
            concepts: HashMap::new(),
            order: Vec::new(),
            status: j.str_at("status").map(String::from),
            experimental: j
                .get("experimental")
                .and_then(|b| b.as_bool())
                .unwrap_or(false),
            supplements: j.str_at("supplements").map(String::from),
        };
        fn walk(cs: &mut CodeSys, list_: Vec<&Json>, parent: Option<&str>) {
            for c in list_ {
                let Some(code) = c.str_at("code") else {
                    continue;
                };
                let mut abstract_ = false;
                let mut inactive = false;
                let mut deprecated = false;
                let mut parents: Vec<String> =
                    parent.map(|p| vec![p.to_string()]).unwrap_or_default();
                for p in list(c, "property") {
                    match p.str_at("code") {
                        Some("notSelectable") | Some("abstract") => {
                            abstract_ = p
                                .get("valueBoolean")
                                .and_then(|b| b.as_bool())
                                .unwrap_or(false)
                        }
                        Some("status") => {
                            let v = p.str_at("valueCode").unwrap_or("");
                            inactive = matches!(v, "retired" | "inactive");
                            deprecated = v == "deprecated";
                        }
                        Some("inactive") => {
                            inactive = p
                                .get("valueBoolean")
                                .and_then(|b| b.as_bool())
                                .unwrap_or(false)
                        }
                        Some("deprecated") | Some("deprecationDate") => deprecated = true,
                        Some("parent") | Some("subsumedBy") => {
                            if let Some(v) = p.str_at("valueCode") {
                                parents.push(v.to_string());
                            }
                        }
                        _ => {}
                    }
                }
                for x in list(c, "extension") {
                    if x.str_at("url")
                        == Some(
                            "http://hl7.org/fhir/StructureDefinition/codesystem-concept-comments",
                        )
                    {
                        continue;
                    }
                    if x.str_at("url")
                        == Some("http://hl7.org/fhir/StructureDefinition/codesystem-deprecated")
                    {
                        deprecated = true;
                    }
                }
                let designations = list(c, "designation")
                    .into_iter()
                    .filter_map(|d| d.str_at("value").map(String::from))
                    .collect();
                let key = if cs.case_sensitive {
                    code.to_string()
                } else {
                    code.to_lowercase()
                };
                cs.order.push(key.clone());
                cs.concepts.insert(
                    key,
                    Concept {
                        code: code.to_string(),
                        display: c.str_at("display").map(String::from),
                        designations,
                        parents,
                        abstract_,
                        inactive,
                        deprecated,
                    },
                );
                walk(cs, list(c, "concept"), Some(code));
            }
        }
        walk(&mut cs, list(j, "concept"), None);
        cs
    }

    pub fn lookup(&self, code: &str) -> Option<&Concept> {
        if self.case_sensitive {
            self.concepts.get(code)
        } else {
            self.concepts.get(&code.to_lowercase())
        }
    }

    /// Is `code` equal to or a descendant of `ancestor`?
    pub fn is_a(&self, code: &str, ancestor: &str) -> bool {
        let mut seen = HashSet::new();
        let mut stack = vec![code.to_string()];
        while let Some(c) = stack.pop() {
            if c == ancestor {
                return true;
            }
            if !seen.insert(c.clone()) {
                continue;
            }
            if let Some(con) = self.lookup(&c) {
                stack.extend(con.parents.iter().cloned());
            }
        }
        false
    }

    pub fn complete(&self) -> bool {
        self.content == "complete"
    }
}

#[derive(Debug, Clone, Default)]
pub struct Expansion {
    /// (system, code) → display
    pub codes: HashMap<(String, String), Option<String>>,
    /// Systems included in full (all codes of a system), or whose membership could not be enumerated.
    pub whole_systems: HashSet<String>,
    /// Systems referenced but not available locally: membership can't be determined.
    pub unknown_systems: HashSet<String>,
    /// Problems found while expanding.
    pub errors: Vec<String>,
    pub incomplete: bool,
    pub name: String,
    pub url: String,
    /// Codes excluded explicitly.
    pub excluded: HashSet<(String, String)>,
    /// Filters that could not be evaluated locally (system → description).
    pub unevaluated: Vec<String>,
}

pub enum Membership {
    Yes,
    No,
    /// Unknown, with a reason.
    Unknown(String),
}

impl Expansion {
    pub fn contains(&self, system: &str, code: &str, ctx: &Context) -> Membership {
        if self
            .excluded
            .contains(&(system.to_string(), code.to_string()))
        {
            return Membership::No;
        }
        if self
            .codes
            .contains_key(&(system.to_string(), code.to_string()))
        {
            return Membership::Yes;
        }
        // case-insensitive systems
        if let Some(cs) = code_system(ctx, system) {
            if !cs.case_sensitive
                && self
                    .codes
                    .keys()
                    .any(|(s, c)| s == system && c.eq_ignore_ascii_case(code))
            {
                return Membership::Yes;
            }
        }
        if self.whole_systems.contains(system) {
            if system == UCUM {
                return if crate::ucum::validate(code).is_ok() {
                    Membership::Yes
                } else {
                    Membership::No
                };
            }
            if let Some(cs) = code_system(ctx, system) {
                if cs.complete() {
                    return if cs.lookup(code).is_some() {
                        Membership::Yes
                    } else {
                        Membership::No
                    };
                }
            }
            return Membership::Unknown(format!(
                "the code system {system} is not available locally"
            ));
        }
        if self.unknown_systems.contains(system) {
            return Membership::Unknown(format!(
                "the code system {system} is not available locally"
            ));
        }
        if self.incomplete {
            return Membership::Unknown("the value set could not be fully expanded".into());
        }
        Membership::No
    }

    pub fn display_of(&self, system: &str, code: &str) -> Option<&str> {
        self.codes
            .get(&(system.to_string(), code.to_string()))
            .and_then(|d| d.as_deref())
    }
}

/// Cached compiled CodeSystem lookup (supplements are merged in by the caller when needed).
pub fn code_system(ctx: &Context, url: &str) -> Option<Arc<CodeSys>> {
    code_system_version(ctx, url, None)
}

pub fn code_system_version(
    ctx: &Context,
    url: &str,
    version: Option<&str>,
) -> Option<Arc<CodeSys>> {
    let key = (url.to_string(), version.map(String::from));
    if let Some(v) = ctx.cs_cache.read().unwrap().get(&key) {
        return v.clone();
    }
    let e = ctx
        .fetch_version(url, version)
        .filter(|e| e.rtype == "CodeSystem");
    let cs = e
        .and_then(|e| e.json())
        .map(|j| Arc::new(CodeSys::compile(&j)));
    ctx.cs_cache.write().unwrap().insert(key, cs.clone());
    cs
}

/// Expand a ValueSet by canonical URL (cached per context).
pub fn expand(ctx: &Context, vs_url: &str) -> Arc<Expansion> {
    if let Some(e) = ctx.vs_cache.read().unwrap().get(vs_url) {
        return e.clone();
    }
    let mut stack = Vec::new();
    let e = Arc::new(expand_inner(ctx, vs_url, &mut stack));
    ctx.vs_cache
        .write()
        .unwrap()
        .insert(vs_url.to_string(), e.clone());
    e
}

pub fn expand_json(ctx: &Context, vs: &Json) -> Expansion {
    let mut stack = Vec::new();
    expand_vs_json(ctx, vs, &mut stack)
}

fn expand_inner(ctx: &Context, vs_url: &str, stack: &mut Vec<String>) -> Expansion {
    if stack.iter().any(|s| s == vs_url) {
        return Expansion {
            incomplete: true,
            errors: vec![format!("Circular value set reference {vs_url}")],
            ..Default::default()
        };
    }
    let Some(vs) = ctx
        .fetch(vs_url)
        .filter(|e| e.rtype == "ValueSet")
        .and_then(|e| e.json())
    else {
        return Expansion {
            incomplete: true,
            errors: vec![format!("ValueSet {vs_url} not found")],
            url: vs_url.to_string(),
            ..Default::default()
        };
    };
    stack.push(vs_url.to_string());
    let e = expand_vs_json(ctx, &vs, stack);
    stack.pop();
    e
}

fn expand_vs_json(ctx: &Context, vs: &Json, stack: &mut Vec<String>) -> Expansion {
    let mut out = Expansion {
        name: vs
            .str_at("title")
            .or(vs.str_at("name"))
            .unwrap_or("")
            .to_string(),
        url: vs.str_at("url").unwrap_or("").to_string(),
        ..Default::default()
    };
    if let Some(compose) = vs.get("compose") {
        for inc in list(compose, "include") {
            include(ctx, inc, &mut out, stack, false);
        }
        for exc in list(compose, "exclude") {
            include(ctx, exc, &mut out, stack, true);
        }
        return out;
    }
    if let Some(exp) = vs.get("expansion") {
        fn walk(out: &mut Expansion, c: Vec<&Json>) {
            for x in c {
                if let (Some(s), Some(code)) = (x.str_at("system"), x.str_at("code")) {
                    out.codes.insert(
                        (s.to_string(), code.to_string()),
                        x.str_at("display").map(String::from),
                    );
                }
                walk(out, list(x, "contains"));
            }
        }
        walk(&mut out, list(exp, "contains"));
        if let (Some(total), Some(_)) = (exp.get("total"), exp.get("contains")) {
            let _ = total;
        }
        return out;
    }
    out.incomplete = true;
    out
}

fn include(ctx: &Context, inc: &Json, out: &mut Expansion, stack: &mut Vec<String>, exclude: bool) {
    let system = inc.str_at("system");
    let version = inc.str_at("version");
    let value_sets: Vec<String> = list(inc, "valueSet")
        .into_iter()
        .filter_map(|v| v.as_str().map(String::from))
        .collect();
    // codes selected by system part
    let mut sel: Option<Expansion> = None;
    if let Some(sys) = system {
        let mut e = Expansion::default();
        let concepts = list(inc, "concept");
        let filters = list(inc, "filter");
        let cs = code_system_version(ctx, sys, version).or_else(|| code_system(ctx, sys));
        if !concepts.is_empty() {
            for c in concepts {
                if let Some(code) = c.str_at("code") {
                    let display = c.str_at("display").map(String::from).or_else(|| {
                        cs.as_ref()
                            .and_then(|cs| cs.lookup(code))
                            .and_then(|cc| cc.display.clone())
                    });
                    e.codes.insert((sys.to_string(), code.to_string()), display);
                    if let Some(cs) = &cs {
                        if cs.complete() && cs.lookup(code).is_none() {
                            e.errors.push(format!("The value set includes the code '{code}', which is not in the code system {sys}"));
                        }
                    }
                }
            }
        } else if !filters.is_empty() {
            match &cs {
                Some(cs) if cs.complete() || cs.content == "fragment" => {
                    for key in &cs.order {
                        let con = &cs.concepts[key];
                        if filters.iter().all(|f| filter_match(cs, con, f)) {
                            e.codes
                                .insert((sys.to_string(), con.code.clone()), con.display.clone());
                        }
                    }
                    if cs.content == "fragment" {
                        e.unknown_systems.insert(sys.to_string());
                    }
                }
                _ => {
                    if sys == UCUM {
                        e.whole_systems.insert(sys.to_string());
                    } else {
                        e.unknown_systems.insert(sys.to_string());
                        e.unevaluated.push(sys.to_string());
                    }
                }
            }
        } else {
            // whole system
            match &cs {
                Some(cs) if cs.complete() => {
                    for key in &cs.order {
                        let con = &cs.concepts[key];
                        e.codes
                            .insert((sys.to_string(), con.code.clone()), con.display.clone());
                    }
                }
                Some(_) => {
                    e.whole_systems.insert(sys.to_string());
                    e.unknown_systems.insert(sys.to_string());
                }
                None => {
                    e.whole_systems.insert(sys.to_string());
                    if sys != UCUM {
                        e.unknown_systems.insert(sys.to_string());
                    }
                }
            }
        }
        sel = Some(e);
    }
    // intersect with value sets
    let mut vs_exps: Vec<Arc<Expansion>> = Vec::new();
    for v in &value_sets {
        let cached = ctx.vs_cache.read().unwrap().get(v).cloned();
        let ve = if let Some(e) = cached {
            e
        } else {
            let e = Arc::new(expand_inner(ctx, v, stack));
            if e.errors.iter().all(|m| !m.starts_with("Circular")) {
                ctx.vs_cache.write().unwrap().insert(v.clone(), e.clone());
            }
            e
        };
        vs_exps.push(ve);
    }
    let result: Expansion = match sel {
        Some(mut e) => {
            for ve in &vs_exps {
                e.codes
                    .retain(|k, _| ve.codes.contains_key(k) || ve.whole_systems.contains(&k.0));
                e.incomplete |= ve.incomplete;
            }
            e
        }
        None => {
            let mut e = Expansion::default();
            for (i, ve) in vs_exps.iter().enumerate() {
                if i == 0 {
                    e.codes = ve.codes.clone();
                    e.whole_systems = ve.whole_systems.clone();
                    e.unknown_systems = ve.unknown_systems.clone();
                    e.incomplete = ve.incomplete;
                    e.errors = ve.errors.clone();
                } else {
                    e.codes.retain(|k, _| ve.codes.contains_key(k));
                    e.incomplete |= ve.incomplete;
                }
            }
            e
        }
    };
    if exclude {
        for k in result.codes.keys() {
            out.codes.remove(k);
            out.excluded.insert(k.clone());
        }
    } else {
        out.codes.extend(result.codes);
        out.whole_systems.extend(result.whole_systems);
        out.unknown_systems.extend(result.unknown_systems);
        out.incomplete |= result.incomplete;
        out.errors.extend(result.errors);
        out.unevaluated.extend(result.unevaluated);
    }
}

fn filter_match(cs: &CodeSys, con: &Concept, f: &Json) -> bool {
    let prop = f.str_at("property").unwrap_or("");
    let op = f.str_at("op").unwrap_or("");
    let val = f.str_at("value").unwrap_or("");
    match (prop, op) {
        ("concept" | "code", "is-a") => cs.is_a(&con.code, val),
        ("concept" | "code", "descendent-of") => con.code != val && cs.is_a(&con.code, val),
        ("concept" | "code", "is-not-a") => !cs.is_a(&con.code, val),
        ("concept" | "code", "generalizes") => cs.is_a(val, &con.code),
        ("concept" | "code", "in") => val.split(',').any(|v| v.trim() == con.code),
        ("concept" | "code", "not-in") => !val.split(',').any(|v| v.trim() == con.code),
        ("concept" | "code", "regex") => regex::Regex::new(&format!("^(?:{val})$"))
            .map(|r| r.is_match(&con.code))
            .unwrap_or(false),
        ("concept" | "code", "=") => con.code == val,
        ("parent", "=") => con.parents.iter().any(|p| p == val),
        ("child", "exists") => true,
        ("notSelectable" | "abstract", "=") => (val == "true") == con.abstract_,
        ("status", "=") => (val == "retired" || val == "inactive") == con.inactive,
        ("inactive", "=") => (val == "true") == con.inactive,
        ("display", "=") => con.display.as_deref() == Some(val),
        ("display", "regex") => regex::Regex::new(&format!("^(?:{val})$"))
            .map(|r| {
                con.display
                    .as_deref()
                    .map(|d| r.is_match(d))
                    .unwrap_or(false)
            })
            .unwrap_or(false),
        _ => false,
    }
}

// ---------------------------------------------------------------------------
// External terminology services

/// A code validation request sent to a terminology service.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TxRequest {
    pub system: Option<String>,
    pub version: Option<String>,
    pub code: String,
    pub display: Option<String>,
    /// When set, validate membership in this value set; otherwise validate against the code system.
    pub value_set: Option<String>,
}

#[derive(Debug, Clone)]
pub struct TxIssue {
    pub severity: crate::outcome::Severity,
    pub text: String,
    /// The part of the coding the issue is about: "code", "display", "system", "version" or "".
    pub location: String,
}

#[derive(Debug, Clone)]
pub struct TxResponse {
    pub result: bool,
    pub display: Option<String>,
    pub message: Option<String>,
    pub issues: Vec<TxIssue>,
}

/// A terminology service (for example a FHIR terminology server reached over HTTP).
/// The core library never does I/O itself; hosts plug an implementation in.
pub trait Terminology: Send + Sync {
    fn validate_code(&self, req: &TxRequest) -> Option<TxResponse>;
}
