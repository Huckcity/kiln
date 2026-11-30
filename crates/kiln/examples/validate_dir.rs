//! Validate every file in a folder; print per-rule error counts.
//! Usage: validate_dir <dir> <package>... [-v]
use kiln::validator::Validator;
use kiln::Context;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let verbose = args.iter().any(|a| a == "-v");
    let mut ctx = Context::new();
    for p in args[2..].iter().filter(|a| !a.starts_with('-')) {
        ctx.load_package_path(Path::new(p)).unwrap();
    }
    let v = Validator::new(Arc::new(ctx));
    let mut files: Vec<_> = std::fs::read_dir(&args[1])
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    files.sort();
    let mut by_rule: BTreeMap<String, usize> = BTreeMap::new();
    let (mut n, mut clean, mut errs) = (0, 0, 0);
    let t0 = std::time::Instant::now();
    for f in files {
        let text = std::fs::read_to_string(&f).unwrap();
        n += 1;
        if std::env::var("TRACE").is_ok() {
            eprintln!("> {}", f.display());
        }
        let t1 = std::time::Instant::now();
        let o = v.validate_text(&text);
        let el = t1.elapsed().as_millis();
        if el > 300 {
            eprintln!("SLOW {} {} ms", f.display(), el);
        }
        let e = o.errors();
        errs += e;
        if e == 0 {
            clean += 1;
        }
        for i in o.issues.iter().filter(|i| i.severity.is_error()) {
            *by_rule.entry(i.rule.to_string()).or_default() += 1;
            if verbose {
                println!(
                    "{}: {}",
                    f.file_name().unwrap().to_string_lossy(),
                    i.display()
                );
            }
        }
    }
    let dt = t0.elapsed();
    for (r, c) in &by_rule {
        println!("{c:6} {r}");
    }
    println!(
        "{n} files, {clean} without errors, {errs} errors, {:.1} ms/file",
        dt.as_secs_f64() * 1000.0 / n as f64
    );
}
