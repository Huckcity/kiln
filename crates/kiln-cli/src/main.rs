//! kiln — a fast FHIR validator.

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

use kiln::outcome::Outcome;
use kiln::validator::Validator;
use kiln::Context;
use kiln_cli::packages::PackageCache;
use kiln_cli::setup::{build_context, expand_paths, parse_opts, tx_client, Opts, HELP};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

fn print_outcome(file: &str, o: &Outcome, opts: &Opts) {
    match opts.output.as_str() {
        "json" | "outcome" => {}
        _ => {
            if opts.quiet {
                return;
            }
            for i in o.issues.iter().filter(|i| i.severity <= opts.level) {
                println!("{file}:{}", i.display());
            }
        }
    }
}

fn cmd_validate(args: &[String]) -> ExitCode {
    let o = match parse_opts(args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("error: {e}\n\n{HELP}");
            return ExitCode::from(2);
        }
    };
    if o.files.is_empty() {
        eprintln!("error: no files to validate\n\n{HELP}");
        return ExitCode::from(2);
    }
    // Kiln Pro options need a licence
    let pro: Vec<&str> = [
        (!o.reports.is_empty()).then_some("--report"),
        o.baseline.as_ref().map(|_| "--baseline"),
        o.write_baseline.as_ref().map(|_| "--write-baseline"),
        o.fail_on_warning.then_some("--fail-on warning"),
    ]
    .into_iter()
    .flatten()
    .collect();
    if let Some(first) = pro.first() {
        if let Err(e) = kiln_cli::licence::require_pro(first) {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    }
    let t0 = std::time::Instant::now();
    let ctx = match build_context(&o) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    let load_ms = t0.elapsed().as_millis();
    let mut v = Validator::with_options(Arc::new(ctx), o.vopts.clone());
    if let Some(tx) = tx_client(&o) {
        v = v.with_terminology(tx);
    }
    let files: Vec<PathBuf> = o.files.iter().flat_map(|f| expand_paths(f)).collect();
    let (mut errs, mut warns, mut infos, mut bad_files) = (0, 0, 0, 0);
    let mut json_out = Vec::new();
    // validate in parallel, report in order
    let results: Vec<Option<(String, kiln::outcome::Outcome)>> = {
        let next = std::sync::atomic::AtomicUsize::new(0);
        let slots: Vec<std::sync::Mutex<Option<(String, kiln::outcome::Outcome)>>> =
            files.iter().map(|_| std::sync::Mutex::new(None)).collect();
        let threads = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
            .min(files.len().max(1));
        std::thread::scope(|scope| {
            for _ in 0..threads {
                scope.spawn(|| loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if i >= files.len() {
                        break;
                    }
                    let name = files[i].to_string_lossy().to_string();
                    let r = match std::fs::read_to_string(&files[i]) {
                        Ok(text) if o.auto_ig => {
                            let ctx2 = kiln_cli::autoload::augment(
                                &v.ctx,
                                &text,
                                &o.profiles,
                                &PackageCache::new(),
                            );
                            let mut v2 = Validator::with_options(ctx2, o.vopts.clone());
                            if let Some(tx) = v.tx.clone() {
                                v2 = v2.with_terminology(tx);
                            }
                            Some((name, v2.validate_text(&text)))
                        }
                        Ok(text) => Some((name, v.validate_text(&text))),
                        Err(e) => {
                            eprintln!("error: {name}: {e}");
                            None
                        }
                    };
                    *slots[i].lock().unwrap() = r;
                });
            }
        });
        slots.into_iter().map(|m| m.into_inner().unwrap()).collect()
    };
    let mut results: Vec<kiln_cli::report::FileResult> = results
        .into_iter()
        .filter_map(|r| match r {
            Some((file, outcome)) => Some(kiln_cli::report::FileResult { file, outcome }),
            None => {
                bad_files += 1;
                None
            }
        })
        .collect();
    if let Some(b) = &o.write_baseline {
        if let Err(e) = std::fs::write(b, kiln_cli::report::write_baseline(&results)) {
            eprintln!("error: {b}: {e}");
            return ExitCode::from(2);
        }
    }
    if let Some(b) = &o.baseline {
        match std::fs::read_to_string(b)
            .map_err(|e| format!("{b}: {e}"))
            .and_then(|t| kiln_cli::report::read_baseline(&t))
        {
            Ok(base) => {
                let n = kiln_cli::report::apply_baseline(&mut results, &base);
                eprintln!("baseline: {n} known issue(s) ignored");
            }
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        }
    }
    let total_ms = t0.elapsed().as_millis();
    for (kind, file) in &o.reports {
        let text = match kind.as_str() {
            "junit" => kiln_cli::report::junit(&results, total_ms),
            "sarif" => kiln_cli::report::sarif(&results),
            _ => kiln_cli::report::html(&results, total_ms),
        };
        if let Err(e) = std::fs::write(file, text) {
            eprintln!("error: {file}: {e}");
            return ExitCode::from(2);
        }
    }
    for r in results {
        let (name, out) = (r.file, r.outcome);
        errs += out.errors();
        warns += out.warnings();
        infos += out.infos();
        if out.errors() > 0 {
            bad_files += 1;
        }
        print_outcome(&name, &out, &o);
        if o.output == "json" || o.output == "outcome" {
            let mut oo = out.clone();
            oo.issues.retain(|i| i.severity <= o.level);
            json_out.push((name, oo.to_json()));
        }
    }
    match o.output.as_str() {
        "outcome" if json_out.len() == 1 => println!("{}", json_out[0].1.to_string_pretty()),
        "json" | "outcome" => {
            let arr: Vec<kiln::json::Json> = json_out
                .into_iter()
                .map(|(n, j)| kiln::json::obj(vec![("file", kiln::json::s(&n)), ("outcome", j)]))
                .collect();
            println!("{}", kiln::json::arr(arr).to_string_pretty());
        }
        _ => {
            eprintln!(
                "{} file(s): {} error(s), {} warning(s), {} information — {} with errors ({} ms loading, {} ms total)",
                files.len(),
                errs,
                warns,
                infos,
                bad_files,
                load_ms,
                t0.elapsed().as_millis()
            );
        }
    }
    if errs > 0 || bad_files > 0 || (o.fail_on_warning && warns > 0) {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}

fn cmd_fhirpath(args: &[String]) -> ExitCode {
    let Some(expr) = args.first() else {
        eprintln!("usage: kiln fhirpath <expression> [file]");
        return ExitCode::from(2);
    };
    let mut ctx = Context::new();
    let cache = PackageCache::new();
    if let Err(e) = cache.load(&mut ctx, PackageCache::core_for("4.0")) {
        eprintln!("error: {e}");
        return ExitCode::from(2);
    }
    let input = match args.get(1) {
        Some(f) => {
            let text = match std::fs::read_to_string(f) {
                Ok(t) => t,
                Err(e) => {
                    eprintln!("error: {f}: {e}");
                    return ExitCode::from(2);
                }
            };
            let (tree, issues) = kiln::parse::parse(&ctx, &text, &Default::default());
            match tree {
                Some(t) => vec![kiln::fhirpath::Value::Node(kiln::fhirpath::NodeRef {
                    tree: Arc::new(t),
                    id: 0,
                })],
                None => {
                    for i in issues {
                        eprintln!("{}", i.display());
                    }
                    return ExitCode::from(2);
                }
            }
        }
        None => vec![],
    };
    let e = match kiln::fhirpath::parse(expr) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("syntax error: {e}");
            return ExitCode::from(2);
        }
    };
    let hooks = kiln::fhirpath::NoHooks;
    let mut env = kiln::fhirpath::Env::new(Some(&ctx), &hooks);
    env.set_var("resource", input.clone());
    env.set_var("rootResource", input.clone());
    env.set_var("context", input.clone());
    match kiln::fhirpath::evaluate(&e, &input, &env) {
        Ok(r) => {
            for v in r {
                match &v {
                    kiln::fhirpath::Value::Node(n)
                        if n.node().kind != kiln::model::Kind::Primitive =>
                    {
                        let mut sub = kiln::model::Tree::new(kiln::model::Format::Json);
                        copy_subtree(&n.tree, &mut sub, n.id, None);
                        println!("{}", kiln::compose::to_json(&sub).to_string_compact());
                    }
                    _ => println!(
                        "{}",
                        kiln::fhirpath::value::value_to_string(&v).unwrap_or_else(|| v.type_name())
                    ),
                }
            }
            for (l, t) in env.trace.borrow().iter() {
                eprintln!("trace {l}: {t}");
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(1)
        }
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

fn cmd_convert(args: &[String]) -> ExitCode {
    if args.len() != 2 {
        eprintln!("usage: kiln convert <in.json|in.xml> <out.json|out.xml>");
        return ExitCode::from(2);
    }
    let mut ctx = Context::new();
    if let Err(e) = PackageCache::new().load(&mut ctx, PackageCache::core_for("4.0")) {
        eprintln!("error: {e}");
        return ExitCode::from(2);
    }
    let text = match std::fs::read_to_string(&args[0]) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("error: {}: {e}", args[0]);
            return ExitCode::from(2);
        }
    };
    let (tree, issues) = kiln::parse::parse(&ctx, &text, &Default::default());
    for i in &issues {
        eprintln!("{}", i.display());
    }
    let Some(tree) = tree else {
        return ExitCode::from(1);
    };
    let out = if args[1].ends_with(".xml") {
        kiln::compose::to_xml(&tree)
    } else {
        kiln::compose::to_json(&tree).to_string_pretty() + "\n"
    };
    if let Err(e) = std::fs::write(&args[1], out) {
        eprintln!("error: {}: {e}", args[1]);
        return ExitCode::from(2);
    }
    ExitCode::SUCCESS
}

fn cmd_packages(args: &[String]) -> ExitCode {
    let o = match parse_opts(args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    let mut cache = PackageCache::new();
    cache.verbose = true;
    let mut ctx = Context::new();
    for ig in o.igs.iter().chain(o.files.iter()) {
        match cache.load(&mut ctx, ig) {
            Ok((n, v)) => println!("{n}#{v}"),
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        }
    }
    println!("cache: {}", cache.dir.display());
    ExitCode::SUCCESS
}

fn cmd_licence(args: &[String]) -> ExitCode {
    use kiln_cli::licence;
    match args.first().map(|s| s.as_str()) {
        Some("install") => {
            let Some(key) = args.get(1) else {
                eprintln!("usage: kiln licence install <key>");
                return ExitCode::from(2);
            };
            match licence::install(key) {
                Ok(l) => {
                    println!(
                        "Kiln Pro licence {} installed (licensed to {}, issued {}).",
                        l.id, l.licensed_to, l.issued
                    );
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    ExitCode::from(1)
                }
            }
        }
        Some("remove") => {
            licence::remove();
            println!("Licence removed.");
            ExitCode::SUCCESS
        }
        _ => {
            licence::refresh_revoked();
            status_of(licence::current())
        }
    }
}

fn status_of(current: Option<Result<kiln_cli::licence::Licence, String>>) -> ExitCode {
    use kiln_cli::licence;
    match current {
        Some(Ok(l)) => {
            println!(
                "Kiln Pro ({}) licence {}, licensed to {}, issued {}.",
                l.kind, l.id, l.licensed_to, l.issued
            );
            ExitCode::SUCCESS
        }
        Some(Err(e)) => {
            eprintln!("The installed licence isn't valid: {e}");
            ExitCode::from(1)
        }
        None => {
            println!("No Kiln Pro licence. Kiln's free features need none; Pro adds CI reports, baselines and a commercial licence: {}", licence::BUY_URL);
            ExitCode::from(1)
        }
    }
}

fn cmd_pack(args: &[String]) -> ExitCode {
    // kiln pack --out file.tgz --name id --version v <id#ver>...
    let mut out = None;
    let mut name = "kiln.bundle".to_string();
    let mut version = "1.0.0".to_string();
    let mut specs = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--out" => {
                i += 1;
                out = args.get(i).cloned();
            }
            "--name" => {
                i += 1;
                name = args.get(i).cloned().unwrap_or(name);
            }
            "--version" => {
                i += 1;
                version = args.get(i).cloned().unwrap_or(version);
            }
            s => specs.push(s.to_string()),
        }
        i += 1;
    }
    let Some(out) = out else {
        eprintln!(
            "usage: kiln pack --out bundle.tgz [--name id] [--version v] <package#version>..."
        );
        return ExitCode::from(2);
    };
    let cache = PackageCache::new();
    let mut folders = Vec::new();
    for s in &specs {
        let (id, v) = s
            .split_once('#')
            .map(|(a, b)| (a.to_string(), Some(b.to_string())))
            .unwrap_or((s.clone(), None));
        match cache
            .resolve_version(&id, v.as_deref())
            .and_then(|v| cache.fetch(&id, &v))
        {
            Ok(f) => folders.push(f),
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        }
    }
    match kiln_cli::pack::pack(&folders, &name, &version, Path::new(&out)) {
        Ok((n, size)) => {
            println!("{out}: {n} resources, {:.1} MB", size as f64 / 1e6);
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(2)
        }
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() > 1 && args[1..].iter().any(|a| a == "--help" || a == "-h") {
        println!("{HELP}");
        return ExitCode::SUCCESS;
    }
    match args.first().map(|s| s.as_str()) {
        Some("validate") => cmd_validate(&args[1..]),
        Some("fhirpath") => cmd_fhirpath(&args[1..]),
        Some("convert") => cmd_convert(&args[1..]),
        Some("serve") => kiln_cli::server::serve(&args[1..]),
        Some("packages") => cmd_packages(&args[1..]),
        Some("pack") => cmd_pack(&args[1..]),
        Some("licence") | Some("license") => cmd_licence(&args[1..]),
        Some("version") | Some("--version") | Some("-V") => {
            println!("kiln {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Some("help") | Some("--help") | Some("-h") | None => {
            println!("{HELP}");
            ExitCode::SUCCESS
        }
        Some(f) if Path::new(f).exists() => cmd_validate(&args),
        Some(other) => {
            eprintln!("unknown command {other}\n\n{HELP}");
            ExitCode::from(2)
        }
    }
}
