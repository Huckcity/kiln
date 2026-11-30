//! FHIR npm package cache (the standard ~/.fhir/packages layout shared with
//! other FHIR tools) with download from packages.fhir.org and dependency loading.

use kiln::Context;
use std::path::{Path, PathBuf};

pub struct PackageCache {
    pub dir: PathBuf,
    pub offline: bool,
    pub verbose: bool,
    /// Look up the newest version online even when a version is cached.
    pub update: bool,
}

impl PackageCache {
    pub fn new() -> PackageCache {
        let dir = std::env::var("KILN_PACKAGE_CACHE")
            .map(PathBuf::from)
            .unwrap_or_else(|_| {
                let home = std::env::var("HOME")
                    .or_else(|_| std::env::var("USERPROFILE"))
                    .unwrap_or_else(|_| ".".into());
                Path::new(&home).join(".fhir").join("packages")
            });
        PackageCache {
            dir,
            offline: std::env::var("KILN_OFFLINE").is_ok(),
            verbose: false,
            update: std::env::var("KILN_UPDATE").is_ok(),
        }
    }

    pub fn with_dir(dir: PathBuf) -> PackageCache {
        PackageCache {
            dir,
            offline: false,
            verbose: false,
            update: false,
        }
    }

    fn folder(&self, id: &str, version: &str) -> PathBuf {
        self.dir.join(format!("{id}#{version}"))
    }

    /// Resolve "latest"/missing versions and wildcard versions like 1.0.x.
    pub fn resolve_version(&self, id: &str, version: Option<&str>) -> Result<String, String> {
        if let Some(v) = version {
            if !v.ends_with(".x") && v != "latest" && v != "current" && !v.is_empty() {
                return Ok(v.to_string());
            }
        }
        // look locally first
        let mut local: Vec<String> = std::fs::read_dir(&self.dir)
            .map(|rd| {
                rd.filter_map(|e| e.ok())
                    .map(|e| e.file_name().to_string_lossy().to_string())
                    .filter_map(|n| n.strip_prefix(&format!("{id}#")).map(String::from))
                    .collect()
            })
            .unwrap_or_default();
        if let Some(v) = version.filter(|v| v.ends_with(".x")) {
            let prefix = v.trim_end_matches('x');
            local.retain(|l| l.starts_with(prefix));
        }
        local.retain(|l| {
            self.folder(id, l)
                .join("package")
                .join("package.json")
                .exists()
        });
        local.sort_by(|a, b| kiln::context::compare_versions(Some(a), Some(b)));
        // prefer released versions over pre-releases
        let released: Vec<&String> = local.iter().filter(|l| !l.contains('-')).collect();
        if !self.update || self.offline {
            if let Some(v) = released
                .last()
                .map(|s| s.to_string())
                .or_else(|| local.last().cloned())
            {
                return Ok(v);
            }
        }
        if self.offline {
            return Err(format!("package {id} not in cache (offline)"));
        }
        let url = format!("https://packages.fhir.org/{id}");
        let body = http_get(&url).map_err(|e| format!("cannot look up {id}: {e}"))?;
        let j = kiln::json::parse(&String::from_utf8_lossy(&body)).map_err(|e| e.to_string())?;
        if let Some(v) = version.filter(|v| v.ends_with(".x")) {
            let prefix = v.trim_end_matches('x');
            let mut vs: Vec<String> = j
                .get("versions")
                .and_then(|x| x.as_object())
                .map(|o| {
                    o.iter()
                        .map(|(k, _, _)| k.clone())
                        .filter(|k| k.starts_with(prefix))
                        .collect()
                })
                .unwrap_or_default();
            vs.sort_by(|a, b| kiln::context::compare_versions(Some(a), Some(b)));
            return vs
                .pop()
                .ok_or_else(|| format!("no version of {id} matches {v}"));
        }
        j.get("dist-tags")
            .and_then(|d| d.str_at("latest"))
            .map(String::from)
            .ok_or_else(|| format!("no latest version for {id}"))
    }

    /// Ensure a package is in the cache; returns its folder.
    pub fn fetch(&self, id: &str, version: &str) -> Result<PathBuf, String> {
        let f = self.folder(id, version);
        if f.join("package").join("package.json").exists() {
            return Ok(f);
        }
        if self.offline {
            return Err(format!(
                "package {id}#{version} is not in the cache {} (offline)",
                self.dir.display()
            ));
        }
        if self.verbose {
            eprintln!("downloading {id}#{version}");
        }
        let urls = [
            format!("https://packages.fhir.org/{id}/{version}"),
            format!("https://packages2.fhir.org/packages/{id}/{version}"),
        ];
        let mut last = String::new();
        for u in &urls {
            match http_get(u) {
                Ok(bytes) => {
                    unpack(&bytes, &f)?;
                    return Ok(f);
                }
                Err(e) => last = e,
            }
        }
        Err(format!("cannot download {id}#{version}: {last}"))
    }

    /// Load a package and its dependencies (excluding FHIR core packages) into a context.
    pub fn load(&self, ctx: &mut Context, spec: &str) -> Result<(String, String), String> {
        let (id, ver) = match spec.split_once('#') {
            Some((i, v)) => (i.to_string(), Some(v.to_string())),
            None => (spec.to_string(), None),
        };
        let version = self.resolve_version(&id, ver.as_deref())?;
        if ctx.has_package(&id, &version) {
            return Ok((id, version));
        }
        let folder = self.fetch(&id, &version)?;
        let r = ctx.load_package_dir(&folder)?;
        // dependencies
        let pj = std::fs::read_to_string(folder.join("package").join("package.json"))
            .map_err(|e| e.to_string())?;
        let pj = kiln::json::parse(&pj).map_err(|e| e.to_string())?;
        if let Some(deps) = pj.get("dependencies").and_then(|d| d.as_object()) {
            for (dep, _, dv) in deps {
                if dep.starts_with("hl7.fhir.r") && dep.ends_with(".core")
                    || dep.starts_with("hl7.fhir.core")
                {
                    continue;
                }
                if dep.contains(".r5") && ctx.fhir_version.starts_with('4')
                    || dep.ends_with(".r4b") && ctx.fhir_version.starts_with("4.0")
                {
                    continue;
                }
                // shared infrastructure packages: one version only (the first loaded wins)
                let family = dep
                    .trim_end_matches(".r4")
                    .trim_end_matches(".r4b")
                    .trim_end_matches(".r5");
                if matches!(
                    family,
                    "hl7.terminology" | "hl7.fhir.uv.extensions" | "hl7.fhir.uv.tools"
                ) && ctx.all_packages().iter().any(|(n, _)| {
                    n.trim_end_matches(".r4")
                        .trim_end_matches(".r4b")
                        .trim_end_matches(".r5")
                        == family
                }) {
                    continue;
                }
                let spec = format!("{dep}#{}", dv.as_str().unwrap_or("latest"));
                if let Err(e) = self.load(ctx, &spec) {
                    if self.verbose {
                        eprintln!("warning: dependency {spec}: {e}");
                    }
                }
            }
        }
        Ok(r)
    }

    /// The core package for a FHIR version ("4.0", "4.3", "5.0", or full).
    pub fn core_for(version: &str) -> &'static str {
        match version {
            v if v.starts_with("4.3") => "hl7.fhir.r4b.core#4.3.0",
            v if v.starts_with('5') => "hl7.fhir.r5.core#5.0.0",
            v if v.starts_with("3.0") => "hl7.fhir.r3.core#3.0.2",
            _ => "hl7.fhir.r4.core#4.0.1",
        }
    }
}

impl Default for PackageCache {
    fn default() -> Self {
        Self::new()
    }
}

fn http_get(url: &str) -> Result<Vec<u8>, String> {
    let mut resp = ureq::get(url)
        .header("Accept", "application/json, application/tar+gzip, */*")
        .call()
        .map_err(|e| e.to_string())?;
    resp.body_mut()
        .with_config()
        .limit(500 * 1024 * 1024)
        .read_to_vec()
        .map_err(|e| e.to_string())
}

fn unpack(bytes: &[u8], dest: &Path) -> Result<(), String> {
    let tmp = dest.with_extension(format!("tmp{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    kiln::context::extract_tgz(bytes, &tmp)?;
    // another process may have installed the same package meanwhile: that copy is fine
    if dest.join("package").join("package.json").exists() {
        let _ = std::fs::remove_dir_all(&tmp);
        return Ok(());
    }
    if let Err(e) = std::fs::rename(&tmp, dest) {
        let _ = std::fs::remove_dir_all(&tmp);
        if dest.join("package").join("package.json").exists() {
            return Ok(());
        }
        return Err(e.to_string());
    }
    Ok(())
}
