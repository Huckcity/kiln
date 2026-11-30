//! Kiln Pro reports for CI: JUnit XML, SARIF 2.1.0 (GitHub code scanning), a self-contained HTML
//! report, and baselines that let a pipeline fail only on new issues.

use kiln::json::{arr, obj, s, Json, JsonKind};
use kiln::outcome::{Issue, Outcome, Severity};
use sha2::{Digest, Sha256};
use std::collections::HashSet;

pub struct FileResult {
    pub file: String,
    pub outcome: Outcome,
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn num(n: usize) -> Json {
    Json::new(JsonKind::Number(n.to_string()))
}

/// JUnit XML: one test case per file; errors are failures, warnings go to system-out.
pub fn junit(results: &[FileResult], ms: u128) -> String {
    let failures = results.iter().filter(|r| r.outcome.errors() > 0).count();
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    out.push_str(&format!(
        "<testsuites name=\"kiln\" tests=\"{}\" failures=\"{}\" time=\"{:.3}\">\n  <testsuite name=\"FHIR validation\" tests=\"{}\" failures=\"{}\">\n",
        results.len(),
        failures,
        ms as f64 / 1000.0,
        results.len(),
        failures
    ));
    for r in results {
        out.push_str(&format!(
            "    <testcase classname=\"fhir\" name=\"{}\">\n",
            xml_escape(&r.file)
        ));
        let errs: Vec<&Issue> = r
            .outcome
            .issues
            .iter()
            .filter(|i| i.severity.is_error())
            .collect();
        if !errs.is_empty() {
            let body: Vec<String> = errs
                .iter()
                .map(|i| format!("{}:{} {} — {}", i.line, i.col, i.path, i.message))
                .collect();
            out.push_str(&format!(
                "      <failure message=\"{} error(s)\" type=\"validation\">{}</failure>\n",
                errs.len(),
                xml_escape(&body.join("\n"))
            ));
        }
        let others: Vec<String> = r
            .outcome
            .issues
            .iter()
            .filter(|i| !i.severity.is_error())
            .map(|i| {
                format!(
                    "{} {}:{} {} — {}",
                    i.severity.as_str(),
                    i.line,
                    i.col,
                    i.path,
                    i.message
                )
            })
            .collect();
        if !others.is_empty() {
            out.push_str(&format!(
                "      <system-out>{}</system-out>\n",
                xml_escape(&others.join("\n"))
            ));
        }
        out.push_str("    </testcase>\n");
    }
    out.push_str("  </testsuite>\n</testsuites>\n");
    out
}

/// SARIF 2.1.0, ready for GitHub code scanning (upload-sarif).
pub fn sarif(results: &[FileResult]) -> String {
    let mut rules: Vec<&str> = Vec::new();
    let mut sarif_results = Vec::new();
    for r in results {
        for i in &r.outcome.issues {
            if !rules.contains(&i.rule) {
                rules.push(i.rule);
            }
            let level = match i.severity {
                Severity::Fatal | Severity::Error => "error",
                Severity::Warning => "warning",
                Severity::Information => "note",
            };
            sarif_results.push(obj(vec![
                ("ruleId", s(i.rule)),
                ("level", s(level)),
                ("message", obj(vec![("text", s(&i.message))])),
                (
                    "locations",
                    arr(vec![obj(vec![
                        (
                            "physicalLocation",
                            obj(vec![
                                (
                                    "artifactLocation",
                                    obj(vec![("uri", s(&r.file.replace('\\', "/")))]),
                                ),
                                (
                                    "region",
                                    obj(vec![
                                        ("startLine", num(i.line.max(1) as usize)),
                                        ("startColumn", num(i.col.max(1) as usize)),
                                    ]),
                                ),
                            ]),
                        ),
                        (
                            "logicalLocations",
                            arr(vec![obj(vec![("fullyQualifiedName", s(&i.path))])]),
                        ),
                    ])]),
                ),
                (
                    "partialFingerprints",
                    obj(vec![("kilnIssue/v1", s(&fingerprint(&r.file, i)))]),
                ),
            ]));
        }
    }
    let rules_json: Vec<Json> = rules
        .iter()
        .map(|r| obj(vec![("id", s(r)), ("name", s(r))]))
        .collect();
    let run = obj(vec![
        (
            "tool",
            obj(vec![(
                "driver",
                obj(vec![
                    ("name", s("Kiln")),
                    ("informationUri", s("https://github.com/Huckcity/kiln")),
                    ("version", s(env!("CARGO_PKG_VERSION"))),
                    ("rules", arr(rules_json)),
                ]),
            )]),
        ),
        ("results", arr(sarif_results)),
    ]);
    obj(vec![
        (
            "$schema",
            s("https://json.schemastore.org/sarif-2.1.0.json"),
        ),
        ("version", s("2.1.0")),
        ("runs", arr(vec![run])),
    ])
    .to_string_pretty()
}

/// A self-contained HTML report (no external assets).
pub fn html(results: &[FileResult], ms: u128) -> String {
    let (mut e, mut w, mut n) = (0, 0, 0);
    for r in results {
        e += r.outcome.errors();
        w += r.outcome.warnings();
        n += r.outcome.infos();
    }
    let bad = results.iter().filter(|r| r.outcome.errors() > 0).count();
    let mut rows = String::new();
    for r in results {
        let cls = if r.outcome.errors() > 0 {
            "bad"
        } else if r.outcome.warnings() > 0 {
            "warn"
        } else {
            "ok"
        };
        rows.push_str(&format!(
            "<details class=\"{cls}\"{}><summary><span class=\"f\">{}</span><span class=\"c\">{} errors, {} warnings</span></summary>",
            if r.outcome.errors() > 0 { " open" } else { "" },
            xml_escape(&r.file),
            r.outcome.errors(),
            r.outcome.warnings()
        ));
        if !r.outcome.issues.is_empty() {
            rows.push_str("<table><tbody>");
            for i in &r.outcome.issues {
                rows.push_str(&format!(
                    "<tr class=\"{}\"><td>{}</td><td>{}:{}</td><td><code>{}</code></td><td>{}</td></tr>",
                    i.severity.as_str(),
                    i.severity.as_str(),
                    i.line,
                    i.col,
                    xml_escape(&i.path),
                    xml_escape(&i.message)
                ));
            }
            rows.push_str("</tbody></table>");
        }
        rows.push_str("</details>\n");
    }
    format!(
        r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>Kiln validation report</title>
<style>
body{{font-family:system-ui,sans-serif;background:#edf1ee;color:#1a2327;margin:0;padding:2rem clamp(1rem,4vw,3rem)}}
h1{{margin:0 0 .3rem;font-size:1.6rem}} .sum{{color:#5b6b70;margin:0 0 1.5rem}}
details{{background:#fff;border-radius:8px;margin:.5rem 0;border-left:4px solid #7faf95}}
details.bad{{border-left-color:#b3243b}} details.warn{{border-left-color:#b97a12}}
summary{{display:flex;justify-content:space-between;gap:1rem;padding:.7rem 1rem;cursor:pointer}}
.f{{font-weight:600;overflow-wrap:anywhere}} .c{{color:#5b6b70;white-space:nowrap}}
table{{border-collapse:collapse;width:100%;font-size:.9rem}} td{{padding:.4rem 1rem;border-top:1px solid #e3e9e5;vertical-align:top}}
tr.error td:first-child,tr.fatal td:first-child{{color:#b3243b;font-weight:600}} tr.warning td:first-child{{color:#b97a12;font-weight:600}}
code{{font-size:.85rem;overflow-wrap:anywhere}}
</style></head><body><h1>Kiln validation report</h1>
<p class="sum">{} files, {} with errors. {} errors, {} warnings, {} information. Validated in {} ms by Kiln {}.</p>
{}</body></html>
"#,
        results.len(),
        bad,
        e,
        w,
        n,
        ms,
        env!("CARGO_PKG_VERSION"),
        rows
    )
}

/// A stable fingerprint for an issue: file, location path, rule and message (not line numbers).
pub fn fingerprint(file: &str, i: &Issue) -> String {
    let mut h = Sha256::new();
    h.update(file.replace('\\', "/").as_bytes());
    h.update([0]);
    h.update(i.path.as_bytes());
    h.update([0]);
    h.update(i.rule.as_bytes());
    h.update([0]);
    h.update(i.message.as_bytes());
    h.finalize()
        .iter()
        .take(12)
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Write a baseline file: the fingerprints of every warning and error now present.
pub fn write_baseline(results: &[FileResult]) -> String {
    let mut fps: Vec<String> = results
        .iter()
        .flat_map(|r| {
            r.outcome
                .issues
                .iter()
                .filter(|i| i.severity <= Severity::Warning)
                .map(move |i| fingerprint(&r.file, i))
        })
        .collect();
    fps.sort();
    fps.dedup();
    obj(vec![
        ("kiln-baseline", Json::new(JsonKind::Number("1".into()))),
        ("issues", arr(fps.iter().map(|f| s(f)).collect())),
    ])
    .to_string_pretty()
}

pub fn read_baseline(text: &str) -> Result<HashSet<String>, String> {
    let j = kiln::json::parse(text).map_err(|e| format!("baseline: {e}"))?;
    Ok(kiln::context::list(&j, "issues")
        .into_iter()
        .filter_map(|x| x.as_str().map(String::from))
        .collect())
}

/// Drop issues present in the baseline. Returns how many were suppressed.
pub fn apply_baseline(results: &mut [FileResult], base: &HashSet<String>) -> usize {
    let mut n = 0;
    for r in results.iter_mut() {
        let file = r.file.clone();
        let before = r.outcome.issues.len();
        r.outcome
            .issues
            .retain(|i| !base.contains(&fingerprint(&file, i)));
        n += before - r.outcome.issues.len();
    }
    n
}
