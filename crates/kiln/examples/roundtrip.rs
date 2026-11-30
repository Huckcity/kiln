//! Input-layer check: parse every official R4 XML example, compose it as JSON
//! and compare with the official JSON rendering of the same example.
use kiln::json::{Json, JsonKind};
use kiln::Context;
use std::path::Path;

fn norm(j: &Json, path: &str, diffs: &mut Vec<String>, other: &Json) {
    match (&j.kind, &other.kind) {
        (JsonKind::Object(a), JsonKind::Object(b)) => {
            for (k, _, v) in a {
                if k == "div" || k == "fhir_comments" || k == "meta" {
                    continue;
                }
                match b.iter().find(|(kk, _, _)| kk == k) {
                    Some((_, _, w)) => norm(v, &format!("{path}.{k}"), diffs, w),
                    None => diffs.push(format!("{path}.{k}: missing in official")),
                }
            }
            for (k, _, _) in b {
                if k == "div" || k == "fhir_comments" || k == "meta" {
                    continue;
                }
                if !a.iter().any(|(kk, _, _)| kk == k) {
                    diffs.push(format!("{path}.{k}: missing in ours"));
                }
            }
        }
        (JsonKind::Array(a), JsonKind::Array(b)) => {
            if a.len() != b.len() {
                diffs.push(format!("{path}: array len {} vs {}", a.len(), b.len()));
                return;
            }
            for (i, (x, y)) in a.iter().zip(b.iter()).enumerate() {
                norm(x, &format!("{path}[{i}]"), diffs, y);
            }
        }
        (JsonKind::Number(x), JsonKind::Number(y)) => {
            if x != y && x.parse::<f64>().ok() != y.parse::<f64>().ok() {
                diffs.push(format!("{path}: {x} vs {y}"));
            }
        }
        (x, y) => {
            if x != y {
                let xs = format!("{:?}", x);
                let ys = format!("{:?}", y);
                diffs.push(format!(
                    "{path}: {} vs {}",
                    &xs[..xs.len().min(80)],
                    &ys[..ys.len().min(80)]
                ));
            }
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut ctx = Context::new();
    ctx.load_package_path(Path::new(&args[1])).unwrap();
    let xml_dir = Path::new(&args[2]);
    let json_dir = Path::new(&args[3]);
    let (mut n, mut same, mut parse_issues, mut missing) = (0, 0, 0, 0);
    let mut entries: Vec<_> = std::fs::read_dir(xml_dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    entries.sort();
    for p in entries {
        let name = p.file_name().unwrap().to_string_lossy().to_string();
        let stem = name.trim_end_matches(".xml");
        let stem = match stem.find('(') {
            Some(i) => &stem[..i],
            None => stem,
        };
        let jname = format!("{stem}.json");
        let jp = json_dir.join(&jname);
        if !jp.exists() {
            missing += 1;
            continue;
        }
        n += 1;
        let text = std::fs::read_to_string(&p).unwrap();
        let (tree, issues) = kiln::parse::parse(&ctx, &text, &Default::default());
        if !issues.is_empty() {
            parse_issues += 1;
            for i in issues.iter().take(3) {
                println!("PARSE {name}: {}", i.display());
            }
        }
        let Some(tree) = tree else { continue };
        let ours = kiln::compose::to_json(&tree);
        let official = kiln::json::parse(&std::fs::read_to_string(&jp).unwrap()).unwrap();
        let mut diffs = vec![];
        norm(&ours, "", &mut diffs, &official);
        if diffs.is_empty() {
            same += 1;
        } else {
            println!(
                "DIFF {name}: {} diffs, first: {}",
                diffs.len(),
                diffs[..diffs.len().min(3)].join(" | ")
            );
        }
    }
    println!("compared {n} (no json twin: {missing}); identical {same}; with parse issues {parse_issues}");
}
