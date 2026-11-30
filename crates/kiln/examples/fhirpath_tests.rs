//! Run HL7's official FHIRPath test suite (tests-fhir-r4.xml) against Kiln.
//! Usage: fhirpath_tests <core-package> <tests.xml> [filter] [-v]
use kiln::fhirpath::{self, value::value_to_string, Env, NoHooks, NodeRef, Value};
use kiln::Context;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

fn val_str(v: &Value) -> String {
    match v.to_system() {
        Some(Value::Date(d)) | Some(Value::DateTime(d)) => format!("@{}", d.to_fhirpath_string()),
        Some(Value::Time(d)) => format!("@T{}", d.to_fhirpath_string()),
        Some(sv) => value_to_string(&sv).unwrap_or_else(|| format!("<{}>", v.type_name())),
        None => format!("<{}>", v.type_name()),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut ctx = Context::new();
    ctx.load_package_path(Path::new(&args[1])).unwrap();
    let tests_path = Path::new(&args[2]);
    let dir = tests_path.parent().unwrap().parent().unwrap();
    let filter = args.get(3).filter(|a| !a.starts_with('-')).cloned();
    let verbose = args.iter().any(|a| a == "-v");
    let text = std::fs::read_to_string(tests_path).unwrap();
    let doc = roxmltree::Document::parse(&text).unwrap();
    let mut trees: HashMap<String, Option<Arc<kiln::model::Tree>>> = HashMap::new();
    let (mut pass, mut fail, mut skipped) = (0, 0, 0);
    let mut by_group: Vec<(String, usize, usize)> = vec![];
    for group in doc
        .root_element()
        .children()
        .filter(|n| n.has_tag_name("group"))
    {
        let gname = group.attribute("name").unwrap_or("").to_string();
        let (mut gp, mut gf) = (0, 0);
        for t in group.children().filter(|n| n.has_tag_name("test")) {
            let name = t.attribute("name").unwrap_or("");
            if let Some(f) = &filter {
                if !name.contains(f.as_str()) && !gname.contains(f.as_str()) {
                    continue;
                }
            }
            if group.attribute("mode") == Some("custom") || t.attribute("mode") == Some("custom") {
                skipped += 1;
                continue;
            }
            let ex = t.children().find(|n| n.has_tag_name("expression")).unwrap();
            let expr_src = ex.text().unwrap_or("").to_string();
            let invalid = ex.attribute("invalid");
            let outputs: Vec<(Option<String>, String)> = t
                .children()
                .filter(|n| n.has_tag_name("output"))
                .map(|o| {
                    (
                        o.attribute("type").map(String::from),
                        o.text().unwrap_or("").to_string(),
                    )
                })
                .collect();
            let input: Vec<Value> = match t.attribute("inputfile") {
                Some(f) => {
                    let tree = trees
                        .entry(f.to_string())
                        .or_insert_with(|| {
                            let txt = std::fs::read_to_string(dir.join(f)).ok()?;
                            let (tree, issues) =
                                kiln::parse::parse(&ctx, &txt, &Default::default());
                            if !issues.is_empty() && verbose {
                                eprintln!("parse issues in {f}: {}", issues[0].display());
                            }
                            tree.map(Arc::new)
                        })
                        .clone();
                    match tree {
                        Some(tr) => vec![Value::Node(NodeRef { tree: tr, id: 0 })],
                        None => {
                            println!("FAIL {gname}/{name}: cannot load {f}");
                            fail += 1;
                            gf += 1;
                            continue;
                        }
                    }
                }
                None => vec![],
            };
            let mut env = Env::new(Some(&ctx), &NoHooks);
            env.set_var("resource", input.clone());
            env.set_var("rootResource", input.clone());
            env.set_var("context", input.clone());
            let result = fhirpath::parse(&expr_src)
                .map_err(|e| e.to_string())
                .and_then(|e| {
                    let mut focus = input.clone();
                    if let Some(c) = t.attribute("context") {
                        let ce = fhirpath::parse(c).map_err(|e| e.to_string())?;
                        focus = fhirpath::evaluate(&ce, &input, &env).map_err(|e| e.0)?;
                    }
                    fhirpath::evaluate(&e, &focus, &env).map_err(|e| e.0)
                });
            let predicate = t.attribute("predicate") == Some("true");
            let ok = match (&result, invalid) {
                (Err(_), Some(_)) => true,
                (Ok(_), Some(_)) => false,
                (Err(_), None) => false,
                (Ok(r), None) => {
                    let r: Vec<Value> = if predicate {
                        vec![Value::Bool(!r.is_empty())]
                    } else {
                        r.clone()
                    };
                    let got: Vec<String> = r.iter().map(val_str).collect();
                    let want: Vec<String> = outputs
                        .iter()
                        .map(|(ty, v)| match ty.as_deref() {
                            Some("Quantity") => v.clone(),
                            _ => v.clone(),
                        })
                        .collect();
                    if t.attribute("ordered") == Some("false") {
                        let mut a = got.clone();
                        let mut b = want.clone();
                        a.sort();
                        b.sort();
                        a == b
                    } else {
                        got == want
                    }
                }
            };
            if ok {
                pass += 1;
                gp += 1;
            } else {
                fail += 1;
                gf += 1;
                let got = match &result {
                    Ok(r) => r.iter().map(val_str).collect::<Vec<_>>().join(", "),
                    Err(e) => format!("ERROR {e}"),
                };
                let want = if let Some(inv) = invalid {
                    format!("invalid({inv})")
                } else {
                    outputs
                        .iter()
                        .map(|o| o.1.clone())
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                println!("FAIL {gname}/{name}: {expr_src}\n     want [{want}]\n     got  [{got}]");
            }
        }
        by_group.push((gname, gp, gf));
    }
    if verbose {
        for (g, p, f) in &by_group {
            if *f > 0 {
                println!("  {g}: {p}/{}", p + f);
            }
        }
    }
    println!(
        "FHIRPath tests: {pass} passed, {fail} failed, {skipped} skipped (custom mode); {:.1}%",
        100.0 * pass as f64 / (pass + fail).max(1) as f64
    );
}
