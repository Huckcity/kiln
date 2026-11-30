//! Kiln in the browser: validate FHIR resources, evaluate FHIRPath and convert
//! JSON/XML entirely client-side.

use kiln::json::{arr, obj, s, Json, JsonKind};
use kiln::validator::{ValidationOptions, Validator};
use kiln::Context;
use std::sync::Arc;
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = Date, js_name = now)]
    fn date_now() -> f64;
    #[wasm_bindgen(js_namespace = performance, js_name = now)]
    fn perf_now() -> f64;
}

fn now_secs() -> f64 {
    date_now() / 1000.0
}

#[wasm_bindgen]
pub struct Kiln {
    ctx: Option<Context>,
    validator: Option<Validator>,
    opts: ValidationOptions,
}

fn num(n: f64) -> Json {
    Json::new(JsonKind::Number(format!("{n:.2}")))
}

#[wasm_bindgen]
impl Kiln {
    #[wasm_bindgen(constructor)]
    pub fn new() -> Kiln {
        kiln::fhirpath::eval::set_now_provider(now_secs);
        Kiln {
            ctx: Some(Context::new()),
            validator: None,
            opts: ValidationOptions::default(),
        }
    }

    fn ctx_mut(&mut self) -> &mut Context {
        if let Some(v) = self.validator.take() {
            let ctx = Arc::try_unwrap(v.ctx).unwrap_or_else(|_| Context::new());
            self.ctx = Some(ctx);
        }
        self.ctx.get_or_insert_with(Context::new)
    }

    fn validator(&mut self) -> &Validator {
        if self.validator.is_none() {
            let ctx = self.ctx.take().unwrap_or_default();
            self.validator = Some(Validator::with_options(Arc::new(ctx), self.opts.clone()));
        }
        self.validator.as_ref().unwrap()
    }

    /// Load an npm package (.tgz bytes). Returns "name#version".
    #[wasm_bindgen(js_name = loadPackage)]
    pub fn load_package(&mut self, bytes: &[u8]) -> Result<String, JsValue> {
        self.ctx_mut()
            .load_package_tgz(bytes)
            .map(|(n, v)| format!("{n}#{v}"))
            .map_err(|e| JsValue::from_str(&e))
    }

    /// Load a conformance resource (StructureDefinition, ValueSet, ...) as JSON or XML text.
    #[wasm_bindgen(js_name = addResource)]
    pub fn add_resource(&mut self, text: &str, name: &str) -> Result<(), JsValue> {
        self.ctx_mut()
            .add_file_text(text, name, "local")
            .map_err(|e| JsValue::from_str(&e))
    }

    /// Show best-practice recommendations as warnings.
    #[wasm_bindgen(js_name = setBestPractice)]
    pub fn set_best_practice(&mut self, on: bool) {
        self.opts.best_practice = if on {
            Some(kiln::Severity::Warning)
        } else {
            None
        };
        if let Some(v) = self.validator.as_mut() {
            v.opts.best_practice = self.opts.best_practice;
        }
    }

    /// Canonical URLs of the loaded profiles (StructureDefinitions with derivation = constraint).
    pub fn profiles(&mut self) -> String {
        let ctx: &Context = match &self.validator {
            Some(v) => &v.ctx,
            None => self.ctx.as_ref().unwrap(),
        };
        let mut out: Vec<Json> = Vec::new();
        for e in ctx.all_of_type("StructureDefinition") {
            if e.package.starts_with("kiln.web") {
                continue;
            }
            let Some(u) = &e.url else { continue };
            if let Some(j) = e.json() {
                if j.str_at("derivation") == Some("constraint")
                    && j.str_at("type") != Some("Extension")
                {
                    out.push(s(u));
                }
            }
        }
        arr(out).to_string_compact()
    }

    /// Validate a resource. `profiles` is a JSON array of profile URLs. Returns JSON:
    /// {"issues":[{severity, code, message, path, line, col, rule}], "ms": n, "valid": bool}
    pub fn validate(&mut self, text: &str, profiles: &str) -> String {
        let profs: Vec<String> = kiln::json::parse(profiles)
            .ok()
            .and_then(|j| {
                j.as_array().map(|a| {
                    a.iter()
                        .filter_map(|x| x.as_str().map(String::from))
                        .collect()
                })
            })
            .unwrap_or_default();
        let t0 = perf_now();
        let out = self.validator().validate_text_with(text, &profs);
        let ms = perf_now() - t0;
        let issues: Vec<Json> = out
            .issues
            .iter()
            .map(|i| {
                obj(vec![
                    ("severity", s(i.severity.as_str())),
                    ("code", s(i.code)),
                    ("message", s(&i.message)),
                    ("path", s(&i.path)),
                    ("line", num(i.line as f64)),
                    ("col", num(i.col as f64)),
                    ("rule", s(i.rule)),
                ])
            })
            .collect();
        obj(vec![
            ("issues", arr(issues)),
            ("ms", num(ms)),
            ("valid", Json::new(JsonKind::Bool(out.is_valid()))),
            ("outcome", out.to_json()),
        ])
        .to_string_compact()
    }

    /// Evaluate FHIRPath against a resource. Returns JSON {"result":[...]} or {"error": "..."}.
    pub fn fhirpath(&mut self, expr: &str, text: &str) -> String {
        let v = self.validator();
        let ctx = v.ctx.clone();
        let input = if text.trim().is_empty() {
            vec![]
        } else {
            let (tree, issues) = kiln::parse::parse(&ctx, text, &Default::default());
            match tree {
                Some(t) => vec![kiln::fhirpath::Value::Node(kiln::fhirpath::NodeRef {
                    tree: Arc::new(t),
                    id: 0,
                })],
                None => {
                    return obj(vec![(
                        "error",
                        s(&issues
                            .first()
                            .map(|i| i.message.clone())
                            .unwrap_or_else(|| "cannot parse resource".into())),
                    )])
                    .to_string_compact()
                }
            }
        };
        let e = match kiln::fhirpath::parse(expr) {
            Ok(e) => e,
            Err(e) => {
                return obj(vec![("error", s(&format!("Syntax error: {e}")))]).to_string_compact()
            }
        };
        let hooks = kiln::fhirpath::NoHooks;
        let mut env = kiln::fhirpath::Env::new(Some(&ctx), &hooks);
        env.set_var("resource", input.clone());
        env.set_var("rootResource", input.clone());
        env.set_var("context", input.clone());
        match kiln::fhirpath::evaluate(&e, &input, &env) {
            Ok(r) => {
                let items: Vec<Json> = r
                    .iter()
                    .map(|v| match v {
                        kiln::fhirpath::Value::Node(n)
                            if n.node().kind != kiln::model::Kind::Primitive =>
                        {
                            let mut sub = kiln::model::Tree::new(kiln::model::Format::Json);
                            copy_subtree(&n.tree, &mut sub, n.id, None);
                            obj(vec![
                                ("type", s(&v.type_name())),
                                ("value", kiln::compose::to_json(&sub)),
                            ])
                        }
                        _ => obj(vec![
                            ("type", s(&v.type_name())),
                            (
                                "value",
                                s(&kiln::fhirpath::value::value_to_string(v).unwrap_or_default()),
                            ),
                        ]),
                    })
                    .collect();
                obj(vec![("result", arr(items))]).to_string_compact()
            }
            Err(e) => obj(vec![("error", s(&e.0))]).to_string_compact(),
        }
    }

    /// Convert between FHIR JSON and XML ("json" or "xml").
    pub fn convert(&mut self, text: &str, to: &str) -> String {
        let ctx = self.validator().ctx.clone();
        let (tree, issues) = kiln::parse::parse(&ctx, text, &Default::default());
        match tree {
            Some(t) => {
                if to == "xml" {
                    kiln::compose::to_xml(&t)
                } else {
                    kiln::compose::to_json(&t).to_string_pretty()
                }
            }
            None => format!(
                "Cannot convert: {}",
                issues
                    .first()
                    .map(|i| i.message.clone())
                    .unwrap_or_default()
            ),
        }
    }
}

impl Default for Kiln {
    fn default() -> Self {
        Self::new()
    }
}

fn copy_subtree(
    t: &kiln::model::Tree,
    sub: &mut kiln::model::Tree,
    id: usize,
    parent: Option<usize>,
) {
    let mut n = t.node(id).clone();
    n.children = vec![];
    n.parent = parent;
    let nid = sub.add(n);
    for &c in &t.node(id).children {
        copy_subtree(t, sub, c, Some(nid));
    }
}
