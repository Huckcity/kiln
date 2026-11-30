//! A FHIR terminology server client ($validate-code) with an on-disk response cache.

use kiln::json::Json;
use kiln::outcome::Severity;
use kiln::terminology::{Terminology, TxIssue, TxRequest, TxResponse};
use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

pub struct TxClient {
    pub base: String,
    cache: Mutex<HashMap<String, Option<String>>>,
    cache_file: Option<PathBuf>,
    pub offline: bool,
    pub stats: Mutex<(usize, usize)>,
}

fn enc(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                o.push(b as char)
            }
            _ => o.push_str(&format!("%{b:02X}")),
        }
    }
    o
}

impl TxClient {
    pub fn new(base: &str, cache_dir: Option<PathBuf>) -> TxClient {
        let mut cache = HashMap::new();
        let cache_file = cache_dir.map(|d| {
            let _ = std::fs::create_dir_all(&d);
            d.join("tx-cache.jsonl")
        });
        if let Some(f) = &cache_file {
            if let Ok(text) = std::fs::read_to_string(f) {
                for line in text.lines() {
                    if let Ok(j) = kiln::json::parse(line) {
                        if let Some(k) = j.str_at("k") {
                            cache.insert(k.to_string(), j.str_at("v").map(String::from));
                        }
                    }
                }
            }
        }
        TxClient {
            base: base.trim_end_matches('/').to_string(),
            cache: Mutex::new(cache),
            cache_file,
            offline: std::env::var("KILN_OFFLINE").is_ok(),
            stats: Mutex::new((0, 0)),
        }
    }

    fn url_for(&self, r: &TxRequest) -> String {
        let mut q: Vec<String> = Vec::new();
        let target = match &r.value_set {
            Some(vs) => {
                q.push(format!("url={}", enc(vs)));
                if let Some(s) = &r.system {
                    q.push(format!("system={}", enc(s)));
                }
                "ValueSet"
            }
            None => {
                if let Some(s) = &r.system {
                    q.push(format!("url={}", enc(s)));
                }
                "CodeSystem"
            }
        };
        if let Some(v) = &r.version {
            q.push(format!(
                "{}={}",
                if r.value_set.is_some() {
                    "systemVersion"
                } else {
                    "version"
                },
                enc(v)
            ));
        }
        q.push(format!("code={}", enc(&r.code)));
        if let Some(d) = &r.display {
            q.push(format!("display={}", enc(d)));
        }
        format!("{}/{}/$validate-code?{}", self.base, target, q.join("&"))
    }

    fn fetch(&self, url: &str) -> Option<String> {
        if let Some(v) = self.cache.lock().unwrap().get(url) {
            self.stats.lock().unwrap().0 += 1;
            return v.clone();
        }
        if self.offline {
            return None;
        }
        self.stats.lock().unwrap().1 += 1;
        let resp = ureq::get(url)
            .header("Accept", "application/fhir+json")
            .header("User-Agent", "kiln-fhir-validator")
            .call();
        let body = match resp {
            Ok(mut r) => r.body_mut().read_to_string().ok(),
            Err(ureq::Error::StatusCode(code)) if (400..500).contains(&code) => None,
            Err(_) => return None, // network problem: don't cache
        };
        self.cache
            .lock()
            .unwrap()
            .insert(url.to_string(), body.clone());
        if let Some(f) = &self.cache_file {
            if let Ok(mut fh) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(f)
            {
                let mut line = String::from("{\"k\":");
                kiln::json::write_json_string(&mut line, url);
                line.push_str(",\"v\":");
                match &body {
                    Some(b) => kiln::json::write_json_string(&mut line, b),
                    None => line.push_str("null"),
                }
                line.push('}');
                let _ = writeln!(fh, "{line}");
            }
        }
        body
    }
}

fn param<'a>(p: &'a Json, name: &str) -> Option<&'a Json> {
    kiln::context::list(p, "parameter")
        .into_iter()
        .find(|x| x.str_at("name") == Some(name))
}

impl Terminology for TxClient {
    fn validate_code(&self, req: &TxRequest) -> Option<TxResponse> {
        let url = self.url_for(req);
        let body = self.fetch(&url)?;
        let j = kiln::json::parse(&body).ok()?;
        if j.str_at("resourceType") != Some("Parameters") {
            return None;
        }
        let result = param(&j, "result")
            .and_then(|p| p.get("valueBoolean"))
            .and_then(|b| b.as_bool())
            .unwrap_or(false);
        let message = param(&j, "message")
            .and_then(|p| p.str_at("valueString"))
            .map(String::from);
        let display = param(&j, "display")
            .and_then(|p| p.str_at("valueString"))
            .map(String::from);
        let mut issues = Vec::new();
        if let Some(oo) = param(&j, "issues").and_then(|p| p.get("resource")) {
            for i in kiln::context::list(oo, "issue") {
                let text = i
                    .get("details")
                    .and_then(|d| d.str_at("text"))
                    .or(i.str_at("diagnostics"))
                    .unwrap_or("")
                    .to_string();
                if text.is_empty() {
                    continue;
                }
                let loc = i
                    .get("expression")
                    .or(i.get("location"))
                    .and_then(|e| e.as_array())
                    .and_then(|a| a.first())
                    .and_then(|x| x.as_str())
                    .map(|s| s.rsplit('.').next().unwrap_or("").to_string())
                    .unwrap_or_default();
                // only report problems with the coding itself (value set membership is reported by the binding check)
                let code = i
                    .get("details")
                    .and_then(|d| {
                        kiln::context::list(d, "coding")
                            .first()
                            .and_then(|c| c.str_at("code"))
                    })
                    .unwrap_or("");
                if req.value_set.is_none() && code == "not-in-vs" {
                    continue;
                }
                issues.push(TxIssue {
                    severity: Severity::parse(i.str_at("severity").unwrap_or("error")),
                    text,
                    location: loc,
                });
            }
        } else if !result {
            if let Some(m) = &message {
                issues.push(TxIssue {
                    severity: Severity::Error,
                    text: m.clone(),
                    location: "code".into(),
                });
            }
        }
        Some(TxResponse {
            result,
            display,
            message,
            issues,
        })
    }
}
