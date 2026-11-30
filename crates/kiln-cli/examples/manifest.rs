//! Judge: run the official FHIR validator test manifest (fhir-test-cases/validator)
//! and compare Kiln's outcomes with the reference Java validator's expected outcomes.
//!
//! Usage: manifest <fhir-test-cases/validator> [--version 4.0] [--filter text] [--out dir] [-v]
//!   [--write-outcomes dir]   write Kiln's OperationOutcome for each base step whose verdict
//!                            matches the reference, as <dir>/kiln/<id>-base.json plus index.tsv
use kiln::json::Json;
use kiln::outcome::{Issue, Severity};
use kiln::validator::{ValidationOptions, Validator};
use kiln::Context;
use kiln_cli::packages::PackageCache;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Default, Clone)]
struct Score {
    tests: usize,
    verdict: usize,
    exact: usize,
    paths: usize,
    warn_exact: usize,
}

impl Score {
    fn add(&mut self, s: &StepResult) {
        self.tests += 1;
        self.verdict += s.verdict as usize;
        self.exact += s.exact as usize;
        self.paths += s.paths as usize;
        self.warn_exact += s.warn_exact as usize;
    }
    fn row(&self, name: &str) -> String {
        let p = |x: usize| {
            if self.tests == 0 {
                0.0
            } else {
                100.0 * x as f64 / self.tests as f64
            }
        };
        format!(
            "| {name} | {} | {:.1}% | {:.1}% | {:.1}% | {:.1}% |",
            self.tests,
            p(self.verdict),
            p(self.exact),
            p(self.paths),
            p(self.warn_exact)
        )
    }
}

struct StepResult {
    verdict: bool,
    exact: bool,
    paths: bool,
    warn_exact: bool,
}

fn norm_path(p: &str) -> String {
    // strip /*...*/ comments
    let mut out = String::new();
    let mut rest = p;
    while let Some(i) = rest.find("/*") {
        out.push_str(&rest[..i]);
        match rest[i..].find("*/") {
            Some(j) => rest = &rest[i + j + 2..],
            None => {
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

#[derive(Debug, Clone)]
struct Exp {
    sev: Severity,
    path: String,
    msg: String,
}

fn load_expected(path: &Path) -> Option<Vec<Exp>> {
    let text = std::fs::read_to_string(path).ok()?;
    let j = kiln::json::parse(&text).ok()?;
    // Firely SDK outcomes are a list of strings: "[ERROR] message (at path)"
    if let Some(items) = j.as_array() {
        return Some(
            items
                .iter()
                .filter_map(|x| x.as_str())
                .map(|line| {
                    let (sev, rest) = match line.strip_prefix('[').and_then(|l| l.split_once(']')) {
                        Some((s, r)) => (s.to_ascii_lowercase(), r.trim()),
                        None => ("error".to_string(), line),
                    };
                    let (msg, path) = match rest.rfind(" (at ") {
                        Some(i) if rest.ends_with(')') => {
                            (&rest[..i], &rest[i + 5..rest.len() - 1])
                        }
                        _ => (rest, ""),
                    };
                    Exp {
                        sev: Severity::parse(&sev),
                        path: norm_path(path),
                        msg: msg.to_string(),
                    }
                })
                .collect(),
        );
    }
    Some(
        kiln::context::list(&j, "issue")
            .into_iter()
            .map(|i| Exp {
                sev: Severity::parse(i.str_at("severity").unwrap_or("information")),
                path: i
                    .get("expression")
                    .and_then(|e| e.as_array())
                    .and_then(|a| a.first())
                    .and_then(|x| x.as_str())
                    .map(norm_path)
                    .unwrap_or_default(),
                msg: i
                    .get("details")
                    .and_then(|d| d.str_at("text"))
                    .unwrap_or("")
                    .to_string(),
            })
            .filter(|e| !(e.sev == Severity::Information && e.msg == "All OK"))
            .collect(),
    )
}

fn compare(exp: &[Exp], got: &[Exp]) -> StepResult {
    let ee: Vec<&Exp> = exp.iter().filter(|e| e.sev.is_error()).collect();
    let ge: Vec<&Exp> = got.iter().filter(|e| e.sev.is_error()).collect();
    let mut ep: Vec<String> = ee.iter().map(|e| e.path.clone()).collect();
    let mut gp: Vec<String> = ge.iter().map(|e| e.path.clone()).collect();
    ep.sort();
    gp.sort();
    let ew = exp.iter().filter(|e| e.sev == Severity::Warning).count();
    let gw = got.iter().filter(|e| e.sev == Severity::Warning).count();
    StepResult {
        verdict: ee.is_empty() == ge.is_empty(),
        exact: ee.len() == ge.len(),
        paths: ep == gp,
        warn_exact: ew == gw,
    }
}

fn issues_to_exp(issues: &[Issue]) -> Vec<Exp> {
    issues
        .iter()
        .map(|i| Exp {
            sev: i.severity,
            path: norm_path(&i.path),
            msg: i.message.clone(),
        })
        .collect()
}

fn strs(j: &Json, key: &str) -> Vec<String> {
    kiln::context::list(j, key)
        .into_iter()
        .filter_map(|x| x.as_str().map(String::from))
        .collect()
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let dir = PathBuf::from(&args[1]);
    let arg = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
            .cloned()
    };
    let version = arg("--version").unwrap_or_else(|| "4.0".into());
    let filter = arg("--filter");
    let out_dir = arg("--out").map(PathBuf::from);
    let verbose = args.iter().any(|a| a == "-v");
    let write_outcomes = arg("--write-outcomes").map(PathBuf::from);
    let mut outcome_index: Vec<String> = Vec::new();
    let tx: Option<Arc<kiln_cli::tx::TxClient>> = arg("--tx").map(|u| {
        Arc::new(kiln_cli::tx::TxClient::new(
            &u,
            Some(PathBuf::from("bench/tx-cache")),
        ))
    });
    let manifest =
        kiln::json::parse(&std::fs::read_to_string(dir.join("manifest.json")).unwrap()).unwrap();
    let mut cache = PackageCache::new();
    cache.verbose = verbose;

    // base context: core + terminology + extensions
    let mut base = Context::new();
    let core = PackageCache::core_for(&version);
    cache.load(&mut base, core).expect("core package");
    let vers = manifest.get("versions");
    let term_ver = vers
        .and_then(|v| v.str_at("terminology"))
        .unwrap_or("latest")
        .to_string();
    let ext_ver = vers
        .and_then(|v| v.str_at("extensions"))
        .unwrap_or("latest")
        .to_string();
    let rsuffix = if version.starts_with('5') {
        "r5"
    } else if version.starts_with("4.3") {
        "r4b"
    } else {
        "r4"
    };
    for spec in [
        format!("hl7.terminology.{rsuffix}#{term_ver}"),
        format!("hl7.fhir.uv.extensions.{rsuffix}#{ext_ver}"),
        format!("hl7.fhir.uv.tools.{rsuffix}"),
    ] {
        if let Err(e) = cache.load(&mut base, &spec) {
            eprintln!("warning: {spec}: {e}");
        }
    }
    let base = Arc::new(base);

    let mut total = Score::default();
    let mut firely = Score::default();
    let mut kiln_on_firely = Score::default();
    let mut brianpos = Score::default();
    let mut kiln_on_brianpos = Score::default();
    let mut by_suite: BTreeMap<String, Score> = BTreeMap::new();
    let mut failures: Vec<String> = Vec::new();
    let mut skipped = 0;
    let t0 = std::time::Instant::now();
    let mut kiln_ms = 0.0f64;
    for suite in manifest
        .get("suites")
        .and_then(|s| s.as_array())
        .unwrap_or(&[])
    {
        let sname = suite.str_at("name").unwrap_or("?").to_string();
        for sub in kiln::context::list(suite, "suites") {
            if sub.str_at("version") != Some(version.as_str()) {
                continue;
            }
            for t in kiln::context::list(sub, "tests") {
                let name = t.str_at("name").unwrap_or("?").to_string();
                if let Some(f) = &filter {
                    if !name.contains(f.as_str()) && !sname.contains(f.as_str()) {
                        continue;
                    }
                }
                if t.get("use-test").and_then(|b| b.as_bool()) == Some(false) {
                    continue;
                }
                let file = t.str_at("file").unwrap_or("").to_string();
                if !(file.ends_with(".json") || file.ends_with(".xml"))
                    || t.get("logical").is_some()
                {
                    skipped += 1;
                    continue;
                }
                let Some(java_rel) = t.str_at("java") else {
                    skipped += 1;
                    continue;
                };
                let Some(expected) = load_expected(&dir.join("outcomes").join(java_rel)) else {
                    skipped += 1;
                    continue;
                };
                // build context
                let mut ctx = Context::layered(base.clone());
                let mut setup_errors = Vec::new();
                for p in strs(t, "packages") {
                    if p.ends_with(".tgz") {
                        match std::fs::read(dir.join(&p)) {
                            Ok(b) => {
                                if let Err(e) = ctx.load_package_tgz(&b) {
                                    setup_errors.push(format!("{p}: {e}"));
                                }
                            }
                            Err(e) => setup_errors.push(format!("{p}: {e}")),
                        }
                    } else if let Err(e) = cache.load(&mut ctx, &p) {
                        setup_errors.push(format!("{p}: {e}"));
                    }
                }
                for s in strs(t, "supporting").into_iter().chain(strs(t, "profiles")) {
                    match std::fs::read_to_string(dir.join(&s)) {
                        Ok(text) => {
                            if let Err(e) = ctx.add_file_text(&text, &s, "test") {
                                setup_errors.push(e);
                            }
                        }
                        Err(e) => setup_errors.push(format!("{s}: {e}")),
                    }
                }
                let mut opts = ValidationOptions::default();
                if let Some(bp) = t.str_at("best-practice") {
                    opts.best_practice = match bp {
                        "Error" | "error" => Some(Severity::Error),
                        "Warning" | "warning" => Some(Severity::Warning),
                        "Hint" | "hint" | "Information" => Some(Severity::Information),
                        _ => None,
                    };
                }
                if let Some(d) = t.str_at("allowed-extension-domain") {
                    opts.allowed_extension_domains.push(d.to_string());
                }
                opts.allowed_extension_domains
                    .extend(strs(t, "allowed-extension-domains"));
                opts.examples_mode = t.get("examples").and_then(|b| b.as_bool()).unwrap_or(true);
                if t.str_at("wrong-displays") == Some("warning") {
                    opts.wrong_display = Severity::Warning;
                }
                opts.allow_comments = t
                    .get("allow-comments")
                    .and_then(|b| b.as_bool())
                    .unwrap_or(false);
                let text = match std::fs::read_to_string(dir.join(&file)) {
                    Ok(t) => t,
                    Err(_) => {
                        skipped += 1;
                        continue;
                    }
                };
                let ctx = Arc::new(ctx);
                let extra: Vec<String> = t
                    .get("profile")
                    .and_then(|p| p.str_at("source"))
                    .filter(|s| s.starts_with("http"))
                    .map(|s| vec![s.to_string()])
                    .unwrap_or_default();
                let ctx = if !args.iter().any(|a| a == "--auto-ig") {
                    ctx
                } else {
                    kiln_cli::autoload::augment(&ctx, &text, &extra, &cache)
                };
                let mut v = Validator::with_options(ctx.clone(), opts);
                if let Some(tx) = &tx {
                    v = v.with_terminology(tx.clone());
                }
                let t1 = std::time::Instant::now();
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    v.validate_text(&text)
                }));
                kiln_ms += t1.elapsed().as_secs_f64() * 1000.0;
                let got = match &outcome {
                    Ok(o) => issues_to_exp(&o.issues),
                    Err(_) => vec![Exp {
                        sev: Severity::Fatal,
                        path: "PANIC".into(),
                        msg: "panic".into(),
                    }],
                };
                let r = compare(&expected, &got);
                if let (Some(wd), Ok(o)) = (&write_outcomes, &outcome) {
                    if r.verdict && setup_errors.is_empty() {
                        let fname = java_rel.rsplit('/').next().unwrap_or(java_rel);
                        let kdir = wd.join("kiln");
                        std::fs::create_dir_all(&kdir).unwrap();
                        std::fs::write(kdir.join(fname), o.to_json().to_string_pretty() + "\n")
                            .unwrap();
                        outcome_index.push(format!("{version}\t{sname}\t{name}\tkiln/{fname}"));
                    }
                }
                total.add(&r);
                by_suite.entry(sname.clone()).or_default().add(&r);
                // .NET validator (Brian Postlethwaite) on the same expected outcomes
                if let Some(brel) = t.str_at("brianpos") {
                    if let Some(bo) = load_expected(&dir.join("outcomes").join(brel)) {
                        brianpos.add(&compare(&expected, &bo));
                        kiln_on_brianpos.add(&r);
                    }
                }
                // firely comparison on the same expected outcomes
                if let Some(frel) = t.str_at("firely-sdk-current") {
                    if let Some(fo) = load_expected(&dir.join("outcomes").join(frel)) {
                        firely.add(&compare(&expected, &fo));
                        kiln_on_firely.add(&r);
                    }
                }
                if !r.paths {
                    let mut s = format!(
                        "## {sname}/{name} ({file}) verdict={} exact={}\n",
                        r.verdict, r.exact
                    );
                    for e in &setup_errors {
                        s.push_str(&format!("  SETUP {e}\n"));
                    }
                    for e in expected.iter().filter(|e| e.sev.is_error()) {
                        s.push_str(&format!("  JAVA  {} | {}\n", e.path, e.msg));
                    }
                    for e in got.iter().filter(|e| e.sev.is_error()) {
                        s.push_str(&format!("  KILN  {} | {}\n", e.path, e.msg));
                    }
                    failures.push(s);
                }
                // profile step
                if let Some(pstep) = t.get("profile") {
                    let Some(src) = pstep.str_at("source") else {
                        continue;
                    };
                    let Some(pj) = pstep.str_at("java") else {
                        continue;
                    };
                    let Some(pexp) = load_expected(&dir.join("outcomes").join(pj)) else {
                        continue;
                    };
                    let mut pctx = Context::layered(ctx.clone());
                    for s in strs(pstep, "supporting") {
                        if let Ok(text) = std::fs::read_to_string(dir.join(&s)) {
                            let _ = pctx.add_file_text(&text, &s, "test");
                        }
                    }
                    for p in strs(pstep, "packages") {
                        let _ = cache.load(&mut pctx, &p);
                    }
                    let mut purl = src.to_string();
                    if !src.starts_with("http") {
                        if let Ok(text) = std::fs::read_to_string(dir.join(src)) {
                            if let Some(j) =
                                kiln::context::parse_resource_text(&text, src, Some(&pctx))
                            {
                                purl = j.str_at("url").unwrap_or(src).to_string();
                            }
                            let _ = pctx.add_file_text(&text, src, "test");
                        }
                    }
                    let mut pv = Validator::with_options(Arc::new(pctx), v.opts.clone());
                    if let Some(tx) = &tx {
                        pv = pv.with_terminology(tx.clone());
                    }
                    let po = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        pv.validate_text_with(&text, &[purl.clone()])
                    }));
                    let pgot = match po {
                        Ok(o) => issues_to_exp(&o.issues),
                        Err(_) => vec![Exp {
                            sev: Severity::Fatal,
                            path: "PANIC".into(),
                            msg: "panic".into(),
                        }],
                    };
                    let pr = compare(&pexp, &pgot);
                    total.add(&pr);
                    by_suite
                        .entry(format!("{sname} (profile)"))
                        .or_default()
                        .add(&pr);
                    if !pr.paths {
                        let mut s = format!(
                            "## {sname}/{name} PROFILE {purl} verdict={} exact={}\n",
                            pr.verdict, pr.exact
                        );
                        for e in pexp.iter().filter(|e| e.sev.is_error()) {
                            s.push_str(&format!("  JAVA  {} | {}\n", e.path, e.msg));
                        }
                        for e in pgot.iter().filter(|e| e.sev.is_error()) {
                            s.push_str(&format!("  KILN  {} | {}\n", e.path, e.msg));
                        }
                        failures.push(s);
                    }
                }
            }
        }
    }
    let mut report = String::new();
    report.push_str(&format!(
        "# Kiln vs reference validator — fhir-test-cases manifest, FHIR {version}\n\n"
    ));
    report.push_str("Agreement with the Java reference validator's expected outcomes (errors only unless noted).\n\n");
    report.push_str("| Suite | Steps | Same verdict | Same error count | Same error locations | Same warning count |\n|---|---|---|---|---|---|\n");
    for (s, sc) in &by_suite {
        report.push_str(&sc.row(s));
        report.push('\n');
    }
    report.push_str(&total.row("**All**"));
    report.push_str("\n\nHead to head on the steps that have a Firely SDK outcome:\n\n| Validator | Steps | Same verdict | Same error count | Same error locations | Same warning count |\n|---|---|---|---|---|---|\n");
    report.push_str(&kiln_on_firely.row("Kiln"));
    report.push('\n');
    report.push_str(&firely.row("Firely SDK (current)"));
    report.push_str("\n\nHead to head on the steps that have an outcome from Brian Postlethwaite's .NET validator:\n\n| Validator | Steps | Same verdict | Same error count | Same error locations | Same warning count |\n|---|---|---|---|---|---|\n");
    report.push_str(&kiln_on_brianpos.row("Kiln"));
    report.push('\n');
    report.push_str(&brianpos.row(".NET validator (brianpos)"));
    report.push_str(&format!("\n\nSkipped (non-FHIR formats / logical models / no expected outcome): {skipped}. Wall time {:.1}s, Kiln validation time {:.0} ms.\n", t0.elapsed().as_secs_f64(), kiln_ms));
    if let Some(tx) = &tx {
        let st = tx.stats.lock().unwrap();
        report.push_str(&format!(
            "Terminology server {}: {} cached, {} fetched.\n",
            tx.base, st.0, st.1
        ));
    }
    println!("{report}");
    if let Some(wd) = &write_outcomes {
        std::fs::create_dir_all(wd).unwrap();
        std::fs::write(
            wd.join(format!("index-{version}.tsv")),
            outcome_index.join("\n") + "\n",
        )
        .unwrap();
    }
    if let Some(od) = out_dir {
        std::fs::create_dir_all(&od).unwrap();
        std::fs::write(od.join(format!("manifest-{version}.md")), &report).unwrap();
        std::fs::write(
            od.join(format!("failures-{version}.txt")),
            failures.join("\n"),
        )
        .unwrap();
    }
}
