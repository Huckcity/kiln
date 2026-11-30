//! Validation behaviour on hand-written fixtures (tests/fixtures, MIT licensed).
//! Needs the FHIR R4 core package; it is downloaded into the package cache on first use.

use kiln::validator::Validator;
use kiln::Context;
use kiln_cli::packages::PackageCache;
use std::path::Path;
use std::sync::{Arc, OnceLock};

fn core() -> Arc<Context> {
    static CORE: OnceLock<Arc<Context>> = OnceLock::new();
    CORE.get_or_init(|| {
        let mut ctx = Context::new();
        PackageCache::new()
            .load(&mut ctx, "hl7.fhir.r4.core#4.0.1")
            .expect("FHIR R4 core package");
        Arc::new(ctx)
    })
    .clone()
}

fn fixtures() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures"))
}

#[test]
fn fixture_cases() {
    let cases = kiln::json::parse(
        &std::fs::read_to_string(fixtures().parent().unwrap().join("cases.json")).unwrap(),
    )
    .unwrap();
    let mut failures = Vec::new();
    for case in cases.as_array().unwrap() {
        let file = case.str_at("file").unwrap();
        let mut ctx = Context::layered(core());
        for l in kiln::context::list(case, "load") {
            let name = l.as_str().unwrap();
            ctx.add_file_text(
                &std::fs::read_to_string(fixtures().join(name)).unwrap(),
                name,
                "test",
            )
            .unwrap();
        }
        let v = Validator::new(Arc::new(ctx));
        let out = v.validate_text(&std::fs::read_to_string(fixtures().join(file)).unwrap());
        let errors: Vec<_> = out
            .issues
            .iter()
            .filter(|i| i.severity.is_error())
            .collect();
        if let Some(n) = case
            .get("errors")
            .and_then(|n| n.to_string_compact().parse::<usize>().ok())
        {
            if errors.len() != n {
                failures.push(format!(
                    "{file}: expected {n} errors, got {}: {:#?}",
                    errors.len(),
                    errors.iter().map(|e| e.display()).collect::<Vec<_>>()
                ));
                continue;
            }
        }
        for r in kiln::context::list(case, "rules") {
            let r = r.as_str().unwrap();
            if !errors.iter().any(|e| e.rule == r) {
                failures.push(format!(
                    "{file}: expected an error from rule {r}, got {:#?}",
                    errors
                        .iter()
                        .map(|e| format!("{} {}", e.rule, e.display()))
                        .collect::<Vec<_>>()
                ));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn fhirpath_on_resources() {
    let ctx = core();
    let text = std::fs::read_to_string(fixtures().join("patient-ok.json")).unwrap();
    let (tree, _) = kiln::parse::parse(&ctx, &text, &Default::default());
    let input = vec![kiln::fhirpath::Value::Node(kiln::fhirpath::NodeRef {
        tree: Arc::new(tree.unwrap()),
        id: 0,
    })];
    let hooks = kiln::fhirpath::NoHooks;
    let env = kiln::fhirpath::Env::new(Some(&ctx), &hooks);
    let eval = |e: &str| -> Vec<String> {
        let expr = kiln::fhirpath::parse(e).unwrap();
        kiln::fhirpath::evaluate(&expr, &input, &env)
            .unwrap()
            .iter()
            .map(|v| kiln::fhirpath::value::value_to_string(v).unwrap_or_default())
            .collect()
    };
    assert_eq!(eval("Patient.name.given"), vec!["Jo"]);
    assert_eq!(
        eval("name.family & ', ' & name.given.first()"),
        vec!["Bloggs, Jo"]
    );
    assert_eq!(eval("birthDate < @2000-01-01"), vec!["true"]);
    assert_eq!(eval("gender.is(code) and gender.is(string)"), vec!["true"]);
    assert_eq!(
        eval("(birthDate + 10 years).toString()"),
        vec!["2000-05-01"]
    );
    assert_eq!(eval("1 'm' = 100 'cm'"), vec!["true"]);
    assert_eq!(eval("descendants().count() > 5"), vec!["true"]);
}

#[test]
fn json_xml_round_trip() {
    let ctx = core();
    let xml = std::fs::read_to_string(fixtures().join("patient-ok.xml")).unwrap();
    let (tree, issues) = kiln::parse::parse(&ctx, &xml, &Default::default());
    assert!(issues.is_empty());
    let json = kiln::compose::to_json(tree.as_ref().unwrap());
    assert_eq!(
        json.get("name").unwrap().as_array().unwrap()[0]
            .get("given")
            .unwrap()
            .as_array()
            .unwrap()[0]
            .as_str(),
        Some("Jo")
    );
    let (tree2, issues2) = kiln::parse::parse(&ctx, &json.to_string_pretty(), &Default::default());
    assert!(issues2.is_empty());
    let xml2 = kiln::compose::to_xml(tree2.as_ref().unwrap());
    let (tree3, _) = kiln::parse::parse(&ctx, &xml2, &Default::default());
    assert_eq!(
        kiln::compose::to_json(tree3.as_ref().unwrap()).to_string_compact(),
        json.to_string_compact()
    );
}

#[test]
fn snapshot_generated_from_differential() {
    let mut ctx = Context::layered(core());
    ctx.add_file_text(
        &std::fs::read_to_string(fixtures().join("profile-adult-patient.json")).unwrap(),
        "p",
        "test",
    )
    .unwrap();
    let sd = ctx
        .structure("https://profiles.kiln.test/StructureDefinition/named-patient")
        .expect("snapshot");
    assert!(sd.snapshot_generated);
    let name = sd.find_by_path("Patient.name").unwrap();
    assert_eq!(sd.elements[name].min, 1);
    let slice = sd.find_by_id("Patient.identifier:nhs").expect("slice");
    assert_eq!(sd.elements[slice].max, 1);
    assert!(sd.find_by_id("Patient.identifier:nhs.system").is_some());
}
