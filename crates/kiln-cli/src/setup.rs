//! Command-line option parsing and validation-context setup, shared by the CLI and the server.

use crate::packages::PackageCache;
use kiln::outcome::Severity;
use kiln::validator::ValidationOptions;
use kiln::Context;
use std::path::{Path, PathBuf};

pub const HELP: &str = "kiln — fast, standalone FHIR validator

USAGE:
  kiln validate [OPTIONS] <FILE|DIR>...   Validate resources (JSON or XML)
  kiln fhirpath <EXPRESSION> [FILE]       Evaluate a FHIRPath expression
  kiln convert <IN> <OUT>                 Convert between FHIR JSON and XML
  kiln serve [--port N] [OPTIONS]         Run an HTTP server with $validate
  kiln packages [--ig ID#VER]...          Download packages into the cache
  kiln version

VALIDATE / SERVE OPTIONS:
  --version-fhir, -fv <4.0|4.3|5.0>  FHIR version (default 4.0)
  --ig, -ig <id#version|file.tgz|dir> Load an implementation guide package (repeatable)
  --load <file|dir>                  Load conformance resources from files (repeatable)
  --profile <url>                    Also validate against this profile (repeatable)
  --output <text|json|outcome>       Output format (default text)
  --level <error|warning|information>  Minimum severity to print (default information)
  --best-practice <ignore|warning|error>
  --allow-extension-domain <url>     Accept unknown extensions under this URL prefix
  --no-terminology-packages          Don't load hl7.terminology / extensions / tools packages
  --offline                          Never download packages
  --quiet, -q                        Only print the summary

Exit status: 0 = no errors, 1 = validation errors, 2 = usage or setup problem.";

pub struct Opts {
    pub fhir: String,
    pub igs: Vec<String>,
    pub loads: Vec<String>,
    pub profiles: Vec<String>,
    pub output: String,
    pub level: Severity,
    pub files: Vec<String>,
    pub vopts: ValidationOptions,
    pub no_tx_packages: bool,
    pub quiet: bool,
    pub port: u16,
}

pub fn parse_opts(args: &[String]) -> Result<Opts, String> {
    let mut o = Opts {
        fhir: "4.0".into(),
        igs: vec![],
        loads: vec![],
        profiles: vec![],
        output: "text".into(),
        level: Severity::Information,
        files: vec![],
        vopts: ValidationOptions::default(),
        no_tx_packages: false,
        quiet: false,
        port: 8080,
    };
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        let mut val = || -> Result<String, String> {
            i += 1;
            args.get(i).cloned().ok_or_else(|| format!("{a} needs a value"))
        };
        match a {
            "--version-fhir" | "-fv" | "--fhir" => o.fhir = val()?,
            "--ig" | "-ig" => o.igs.push(val()?),
            "--load" => o.loads.push(val()?),
            "--profile" | "-profile" => o.profiles.push(val()?),
            "--output" | "-o" => o.output = val()?,
            "--level" => {
                o.level = match val()?.as_str() {
                    "error" => Severity::Error,
                    "warning" => Severity::Warning,
                    _ => Severity::Information,
                }
            }
            "--best-practice" => {
                o.vopts.best_practice = match val()?.as_str() {
                    "error" => Some(Severity::Error),
                    "warning" => Some(Severity::Warning),
                    "information" | "hint" => Some(Severity::Information),
                    _ => None,
                }
            }
            "--allow-extension-domain" => o.vopts.allowed_extension_domains.push(val()?),
            "--any-extensions" => o.vopts.any_extensions = true,
            "--no-terminology-packages" => o.no_tx_packages = true,
            "--offline" => std::env::set_var("KILN_OFFLINE", "1"),
            "--quiet" | "-q" => o.quiet = true,
            "--port" => o.port = val()?.parse().map_err(|_| "bad port")?,
            "--allow-comments" => o.vopts.allow_comments = true,
            s if s.starts_with('-') => return Err(format!("unknown option {s}")),
            _ => o.files.push(a.to_string()),
        }
        i += 1;
    }
    o.vopts.profiles = o.profiles.clone();
    Ok(o)
}

pub fn build_context(o: &Opts) -> Result<Context, String> {
    let cache = PackageCache::new();
    let mut ctx = Context::new();
    cache.load(&mut ctx, PackageCache::core_for(&o.fhir))?;
    if !o.no_tx_packages {
        let r = if o.fhir.starts_with('5') {
            "r5"
        } else if o.fhir.starts_with("4.3") {
            "r4b"
        } else {
            "r4"
        };
        for spec in [format!("hl7.terminology.{r}"), format!("hl7.fhir.uv.extensions.{r}"), format!("hl7.fhir.uv.tools.{r}")] {
            if let Err(e) = cache.load(&mut ctx, &spec) {
                eprintln!("note: could not load {spec}: {e}");
            }
        }
    }
    for ig in &o.igs {
        let p = Path::new(ig);
        if p.exists() {
            ctx.load_package_path(p).map_err(|e| format!("{ig}: {e}"))?;
        } else {
            cache.load(&mut ctx, ig).map_err(|e| format!("{ig}: {e}"))?;
        }
    }
    for l in &o.loads {
        for f in expand_paths(l) {
            let text = std::fs::read_to_string(&f).map_err(|e| format!("{}: {e}", f.display()))?;
            ctx.add_file_text(&text, &f.to_string_lossy(), "local").map_err(|e| format!("{}: {e}", f.display()))?;
        }
    }
    Ok(ctx)
}

pub fn expand_paths(p: &str) -> Vec<PathBuf> {
    let path = Path::new(p);
    if path.is_dir() {
        let mut v: Vec<PathBuf> = std::fs::read_dir(path)
            .map(|rd| rd.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| matches!(p.extension().and_then(|e| e.to_str()), Some("json") | Some("xml"))).collect())
            .unwrap_or_default();
        v.sort();
        v
    } else {
        vec![path.to_path_buf()]
    }
}

