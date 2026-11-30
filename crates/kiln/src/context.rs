//! The validation context: every conformance resource the validator can see
//! (StructureDefinitions, ValueSets, CodeSystems, ...), loaded from FHIR npm
//! packages (.tgz or extracted folders) or individual files.
//!
//! Resources are indexed from each package's `.index.json` and parsed only
//! when first used, so loading the whole R4 core package takes milliseconds.

use crate::json::{self, Json, JsonKind, JsonOptions, JsonParser};
use crate::structure::StructDef;
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::sync::{Arc, OnceLock, RwLock};

pub struct ResourceEntry {
    pub rtype: String,
    pub id: String,
    pub url: Option<String>,
    pub version: Option<String>,
    pub package: String,
    pub filename: String,
    raw: RwLock<Option<Arc<[u8]>>>,
    path: Option<std::path::PathBuf>,
    parsed: OnceLock<Option<Arc<Json>>>,
}

impl ResourceEntry {
    pub fn json(&self) -> Option<Arc<Json>> {
        self.parsed
            .get_or_init(|| {
                let raw: Arc<[u8]> = match self.raw.write().ok()?.take() {
                    Some(r) => r,
                    None => std::fs::read(self.path.as_ref()?).ok()?.into(),
                };
                let text = String::from_utf8_lossy(&raw);
                parse_resource_text(&text, &self.filename, None).map(Arc::new)
            })
            .clone()
    }
    fn from_json(j: Json, package: &str, filename: &str) -> Option<ResourceEntry> {
        let rtype = j.str_at("resourceType")?.to_string();
        let e = ResourceEntry {
            rtype,
            id: j.str_at("id").unwrap_or("").to_string(),
            url: j.str_at("url").map(|s| s.to_string()),
            version: j.str_at("version").map(|s| s.to_string()),
            package: package.to_string(),
            filename: filename.to_string(),
            raw: RwLock::new(None),
            path: None,
            parsed: OnceLock::new(),
        };
        let _ = e.parsed.set(Some(Arc::new(j)));
        Some(e)
    }
}

pub fn parse_resource_text(text: &str, filename: &str, ctx: Option<&Context>) -> Option<Json> {
    if filename.ends_with(".xml")
        || text
            .trim_start_matches('\u{feff}')
            .trim_start()
            .starts_with('<')
    {
        let ctx = ctx?;
        let (tree, _) =
            crate::parse::Parser::new(ctx, crate::model::Format::Xml).parse_xml_text(text);
        tree.map(|t| crate::compose::to_json(&t))
    } else {
        JsonParser::new(
            text,
            JsonOptions {
                allow_comments: true,
                lenient: false,
            },
        )
        .parse()
        .ok()
        .map(|(j, _)| j)
    }
}

/// Resource types that are definitional and worth indexing from packages.
pub fn is_conformance_type(t: &str) -> bool {
    matches!(
        t,
        "StructureDefinition"
            | "ValueSet"
            | "CodeSystem"
            | "ConceptMap"
            | "SearchParameter"
            | "OperationDefinition"
            | "CapabilityStatement"
            | "NamingSystem"
            | "ImplementationGuide"
            | "Questionnaire"
            | "Library"
            | "Measure"
            | "StructureMap"
            | "CompartmentDefinition"
            | "GraphDefinition"
            | "ActivityDefinition"
            | "PlanDefinition"
            | "TerminologyCapabilities"
            | "MessageDefinition"
            | "EventDefinition"
            | "ExampleScenario"
            | "TestScript"
            | "ObservationDefinition"
            | "SpecimenDefinition"
            | "ChargeItemDefinition"
            | "EffectEvidenceSynthesis"
            | "Requirements"
            | "ActorDefinition"
    )
}

type CodeSystemCache = HashMap<(String, Option<String>), Option<Arc<crate::terminology::CodeSys>>>;

#[derive(Default)]
pub struct Context {
    parent: Option<Arc<Context>>,
    entries: Vec<Arc<ResourceEntry>>,
    by_url: HashMap<String, Vec<usize>>,
    by_type_id: HashMap<(String, String), usize>,
    pub packages: Vec<(String, String)>,
    sd_cache: RwLock<HashMap<String, Option<Arc<StructDef>>>>,
    pub(crate) vs_cache: RwLock<HashMap<String, Arc<crate::terminology::Expansion>>>,
    pub(crate) cs_cache: RwLock<CodeSystemCache>,
    pub fhir_version: String,
}

impl Context {
    pub fn new() -> Context {
        Context {
            fhir_version: "4.0.1".into(),
            ..Default::default()
        }
    }

    /// A new layer on top of `parent`: lookups fall through to the parent.
    pub fn layered(parent: Arc<Context>) -> Context {
        let v = parent.fhir_version.clone();
        Context {
            parent: Some(parent),
            fhir_version: v,
            ..Default::default()
        }
    }

    pub fn parent(&self) -> Option<&Arc<Context>> {
        self.parent.as_ref()
    }

    fn push(&mut self, e: ResourceEntry) {
        let idx = self.entries.len();
        if let Some(u) = &e.url {
            self.by_url.entry(u.clone()).or_default().push(idx);
        }
        if !e.id.is_empty() {
            self.by_type_id.insert((e.rtype.clone(), e.id.clone()), idx);
        }
        self.entries.push(Arc::new(e));
    }

    /// Add a parsed resource (any type). Bundles are not unpacked.
    pub fn add_resource(&mut self, j: Json, package: &str, filename: &str) {
        if let Some(e) = ResourceEntry::from_json(j, package, filename) {
            if let Some(u) = &e.url {
                // newest addition wins for identical url|version
                let key = u.clone();
                if let Some(list) = self.by_url.get_mut(&key) {
                    let ver = e.version.clone();
                    list.retain(|&i| self.entries[i].version != ver);
                }
            }
            self.push(e);
            self.sd_cache.write().unwrap().clear();
            self.vs_cache.write().unwrap().clear();
            self.cs_cache.write().unwrap().clear();
        }
    }

    /// Load a resource file (JSON or XML). Bundles of conformance resources are unpacked.
    pub fn add_file_text(
        &mut self,
        text: &str,
        filename: &str,
        package: &str,
    ) -> Result<(), String> {
        let j = parse_resource_text(text, filename, Some(self))
            .ok_or_else(|| format!("cannot parse {filename}"))?;
        if j.str_at("resourceType") == Some("Bundle") {
            if let Some(entries) = j.get("entry").and_then(|e| e.as_array()) {
                for en in entries {
                    if let Some(r) = en.get("resource") {
                        if r.str_at("resourceType")
                            .map(is_conformance_type)
                            .unwrap_or(false)
                        {
                            self.add_resource(r.clone(), package, filename);
                        }
                    }
                }
            }
            self.add_resource(j, package, filename);
            return Ok(());
        }
        self.add_resource(j, package, filename);
        Ok(())
    }

    /// Load an npm package from a .tgz byte buffer.
    pub fn load_package_tgz(&mut self, bytes: &[u8]) -> Result<(String, String), String> {
        let gz = flate2::read::GzDecoder::new(bytes);
        let mut ar = tar::Archive::new(gz);
        let mut files: HashMap<String, Vec<u8>> = HashMap::new();
        for ent in ar.entries().map_err(|e| e.to_string())? {
            let mut ent = ent.map_err(|e| e.to_string())?;
            let path = ent
                .path()
                .map_err(|e| e.to_string())?
                .to_string_lossy()
                .replace('\\', "/");
            let Some(rel) = path.strip_prefix("package/") else {
                continue;
            };
            if rel.contains('/') {
                continue;
            }
            if !(rel.ends_with(".json")) {
                continue;
            }
            let mut buf = Vec::with_capacity(ent.size() as usize);
            ent.read_to_end(&mut buf).map_err(|e| e.to_string())?;
            files.insert(rel.to_string(), buf);
        }
        self.load_package_files(files)
    }

    /// Load an extracted npm package folder (the folder containing `package/`, or `package/` itself).
    pub fn load_package_dir(&mut self, dir: &Path) -> Result<(String, String), String> {
        let pdir = if dir.join("package").is_dir() {
            dir.join("package")
        } else {
            dir.to_path_buf()
        };
        // fast path: index + lazy file reads
        let index_path = pdir.join(".index.json");
        let pj_path = pdir.join("package.json");
        if index_path.exists() && pj_path.exists() {
            let pj = json::parse(&std::fs::read_to_string(&pj_path).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
            let index =
                json::parse(&std::fs::read_to_string(&index_path).map_err(|e| e.to_string())?)
                    .map_err(|e| e.to_string())?;
            if let Some(list) = index.get("files").and_then(|f| f.as_array()) {
                let name = pj.str_at("name").unwrap_or("?").to_string();
                let version = pj.str_at("version").unwrap_or("?").to_string();
                if self.has_package(&name, &version) {
                    return Ok((name, version));
                }
                self.note_core_version(&name, &pj);
                let pkg = format!("{name}#{version}");
                for f in list {
                    let (Some(fname), Some(rt)) = (f.str_at("filename"), f.str_at("resourceType"))
                    else {
                        continue;
                    };
                    if !is_conformance_type(rt) {
                        continue;
                    }
                    self.push(ResourceEntry {
                        rtype: rt.to_string(),
                        id: f.str_at("id").unwrap_or("").to_string(),
                        url: f.str_at("url").map(|s| s.to_string()),
                        version: f.str_at("version").map(|s| s.to_string()),
                        package: pkg.clone(),
                        filename: fname.to_string(),
                        raw: RwLock::new(None),
                        path: Some(pdir.join(fname)),
                        parsed: OnceLock::new(),
                    });
                }
                self.packages.push((name.clone(), version.clone()));
                self.sd_cache.write().unwrap().clear();
                return Ok((name, version));
            }
        }
        let mut files = HashMap::new();
        for ent in std::fs::read_dir(&pdir).map_err(|e| format!("{}: {e}", pdir.display()))? {
            let ent = ent.map_err(|e| e.to_string())?;
            let name = ent.file_name().to_string_lossy().to_string();
            if name.ends_with(".json") && ent.file_type().map(|t| t.is_file()).unwrap_or(false) {
                files.insert(name, std::fs::read(ent.path()).map_err(|e| e.to_string())?);
            }
        }
        self.load_package_files(files)
    }

    fn note_core_version(&mut self, name: &str, pj: &Json) {
        if let Some(fv) = pj
            .get("fhirVersions")
            .and_then(|v| v.as_array())
            .and_then(|a| a.first())
            .and_then(|v| v.as_str())
        {
            if name.starts_with("hl7.fhir.r") && name.ends_with(".core") {
                self.fhir_version = fv.to_string();
            }
        }
    }

    fn load_package_files(
        &mut self,
        mut files: HashMap<String, Vec<u8>>,
    ) -> Result<(String, String), String> {
        let pj = files
            .remove("package.json")
            .ok_or("package has no package.json")?;
        let pj = json::parse(&String::from_utf8_lossy(&pj)).map_err(|e| e.to_string())?;
        let name = pj.str_at("name").unwrap_or("?").to_string();
        let version = pj.str_at("version").unwrap_or("?").to_string();
        let pkg = format!("{name}#{version}");
        if self.has_package(&name, &version) {
            return Ok((name, version));
        }
        if let Some(fv) = pj
            .get("fhirVersions")
            .and_then(|v| v.as_array())
            .and_then(|a| a.first())
            .and_then(|v| v.as_str())
        {
            if name.starts_with("hl7.fhir.r") && name.ends_with(".core") {
                self.fhir_version = fv.to_string();
            }
        }
        let index = files
            .remove(".index.json")
            .and_then(|b| json::parse(&String::from_utf8_lossy(&b)).ok());
        let mut indexed = false;
        if let Some(index) = index {
            if let Some(list) = index.get("files").and_then(|f| f.as_array()) {
                indexed = true;
                for f in list {
                    let (Some(fname), Some(rt)) = (f.str_at("filename"), f.str_at("resourceType"))
                    else {
                        continue;
                    };
                    let Some(raw) = files.remove(fname) else {
                        continue;
                    };
                    if !is_conformance_type(rt) {
                        continue;
                    }
                    self.push(ResourceEntry {
                        rtype: rt.to_string(),
                        id: f.str_at("id").unwrap_or("").to_string(),
                        url: f.str_at("url").map(|s| s.to_string()),
                        version: f.str_at("version").map(|s| s.to_string()),
                        package: pkg.clone(),
                        filename: fname.to_string(),
                        raw: RwLock::new(Some(raw.into())),
                        path: None,
                        parsed: OnceLock::new(),
                    });
                }
            }
        }
        if !indexed {
            let mut names: Vec<_> = files.keys().cloned().collect();
            names.sort();
            for n in names {
                if n.starts_with("other/") || n.contains('/') {
                    continue;
                }
                let raw = files.remove(&n).unwrap();
                let text = String::from_utf8_lossy(&raw);
                if let Some(j) = parse_resource_text(&text, &n, None) {
                    if j.str_at("resourceType")
                        .map(is_conformance_type)
                        .unwrap_or(false)
                    {
                        if let Some(e) = ResourceEntry::from_json(j, &pkg, &n) {
                            self.push(e);
                        }
                    }
                }
            }
        }
        self.packages.push((name.clone(), version.clone()));
        self.sd_cache.write().unwrap().clear();
        Ok((name, version))
    }

    /// Load a package from a path: a .tgz file or an extracted folder.
    pub fn load_package_path(&mut self, path: &Path) -> Result<(String, String), String> {
        if path.is_dir() {
            self.load_package_dir(path)
        } else {
            let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
            self.load_package_tgz(&bytes)
        }
    }

    pub fn has_package(&self, name: &str, version: &str) -> bool {
        self.packages
            .iter()
            .any(|(n, v)| n == name && (v == version || version.is_empty()))
            || self
                .parent
                .as_ref()
                .map(|p| p.has_package(name, version))
                .unwrap_or(false)
    }

    pub fn all_packages(&self) -> Vec<(String, String)> {
        let mut v = self
            .parent
            .as_ref()
            .map(|p| p.all_packages())
            .unwrap_or_default();
        v.extend(self.packages.iter().cloned());
        v
    }

    /// Find a resource by canonical URL (optionally `url|version`).
    pub fn fetch(&self, canonical: &str) -> Option<Arc<ResourceEntry>> {
        let (url, ver) = match canonical.split_once('|') {
            Some((u, v)) => (u, Some(v)),
            None => (canonical, None),
        };
        self.fetch_version(url, ver)
    }

    pub fn fetch_version(&self, url: &str, ver: Option<&str>) -> Option<Arc<ResourceEntry>> {
        if let Some(list) = self.by_url.get(url) {
            let mut best: Option<&Arc<ResourceEntry>> = None;
            for &i in list.iter() {
                let e = &self.entries[i];
                match ver {
                    Some(v) => {
                        if let Some(ev) = &e.version {
                            if ev == v || ev.starts_with(&format!("{v}.")) {
                                best = Some(e);
                            }
                        }
                    }
                    None => {
                        best = match best {
                            None => Some(e),
                            Some(b) => {
                                if compare_versions(e.version.as_deref(), b.version.as_deref())
                                    != std::cmp::Ordering::Less
                                {
                                    Some(e)
                                } else {
                                    Some(b)
                                }
                            }
                        }
                    }
                }
            }
            if let Some(b) = best {
                return Some(b.clone());
            }
        }
        self.parent.as_ref().and_then(|p| p.fetch_version(url, ver))
    }

    /// All versions known for a canonical URL.
    pub fn fetch_all_versions(&self, url: &str) -> Vec<Arc<ResourceEntry>> {
        let mut out = self
            .parent
            .as_ref()
            .map(|p| p.fetch_all_versions(url))
            .unwrap_or_default();
        if let Some(list) = self.by_url.get(url) {
            out.extend(list.iter().map(|&i| self.entries[i].clone()));
        }
        out
    }

    pub fn fetch_by_id(&self, rtype: &str, id: &str) -> Option<Arc<ResourceEntry>> {
        if let Some(&i) = self.by_type_id.get(&(rtype.to_string(), id.to_string())) {
            return Some(self.entries[i].clone());
        }
        self.parent.as_ref().and_then(|p| p.fetch_by_id(rtype, id))
    }

    pub fn fetch_json(&self, canonical: &str) -> Option<Arc<Json>> {
        self.fetch(canonical).and_then(|e| e.json())
    }

    /// Iterate all entries (this layer and parents) of a resource type.
    pub fn all_of_type(&self, rtype: &str) -> Vec<Arc<ResourceEntry>> {
        let mut out = self
            .parent
            .as_ref()
            .map(|p| p.all_of_type(rtype))
            .unwrap_or_default();
        out.extend(self.entries.iter().filter(|e| e.rtype == rtype).cloned());
        out
    }

    /// Compiled StructureDefinition by URL. A bare type name (e.g. "Patient")
    /// resolves to the core definition.
    pub fn structure(&self, url: &str) -> Option<Arc<StructDef>> {
        let key = if url.contains(':') || url.contains('/') {
            url.to_string()
        } else {
            format!("http://hl7.org/fhir/StructureDefinition/{url}")
        };
        if let Some(v) = self.sd_cache.read().unwrap().get(&key) {
            return v.clone();
        }
        let sd = self
            .fetch(&key)
            .filter(|e| e.rtype == "StructureDefinition")
            .and_then(|e| e.json())
            .and_then(|j| {
                let sd = StructDef::compile(&j, self);
                sd.map(Arc::new)
            });
        self.sd_cache.write().unwrap().insert(key, sd.clone());
        sd
    }

    /// The core StructureDefinition for a type code (datatype or resource).
    pub fn type_def(&self, code: &str) -> Option<Arc<StructDef>> {
        self.structure(&type_url(code))
    }

    pub fn is_resource_type(&self, name: &str) -> bool {
        self.type_def(name)
            .map(|sd| sd.kind == "resource" && sd.derivation != "constraint")
            .unwrap_or(false)
    }

    pub fn is_primitive_type(&self, code: &str) -> bool {
        is_primitive(code)
    }
}

/// Extract a package .tgz into a folder (keeps the package/ layout). Only regular files
/// with safe relative paths are written.
pub fn extract_tgz(bytes: &[u8], dest: &Path) -> Result<(), String> {
    let gz = flate2::read::GzDecoder::new(bytes);
    let mut ar = tar::Archive::new(gz);
    for ent in ar.entries().map_err(|e| e.to_string())? {
        let mut ent = ent.map_err(|e| e.to_string())?;
        if !ent.header().entry_type().is_file() {
            continue;
        }
        let path = ent.path().map_err(|e| e.to_string())?.to_path_buf();
        if path
            .components()
            .any(|c| !matches!(c, std::path::Component::Normal(_)))
        {
            continue;
        }
        let out = dest.join(&path);
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut buf = Vec::new();
        ent.read_to_end(&mut buf).map_err(|e| e.to_string())?;
        std::fs::write(&out, buf).map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub fn type_url(code: &str) -> String {
    if code.contains(':') {
        code.to_string()
    } else {
        format!("http://hl7.org/fhir/StructureDefinition/{code}")
    }
}

pub fn is_primitive(code: &str) -> bool {
    matches!(
        code,
        "boolean"
            | "integer"
            | "integer64"
            | "string"
            | "decimal"
            | "uri"
            | "url"
            | "canonical"
            | "base64Binary"
            | "instant"
            | "date"
            | "dateTime"
            | "time"
            | "code"
            | "oid"
            | "id"
            | "markdown"
            | "unsignedInt"
            | "positiveInt"
            | "uuid"
            | "xhtml"
    )
}

pub fn compare_versions(a: Option<&str>, b: Option<&str>) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    match (a, b) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Less,
        (Some(_), None) => Ordering::Greater,
        (Some(a), Some(b)) => {
            let pa: Vec<&str> = a.split(['.', '-']).collect();
            let pb: Vec<&str> = b.split(['.', '-']).collect();
            for (x, y) in pa.iter().zip(pb.iter()) {
                let o = match (x.parse::<u64>(), y.parse::<u64>()) {
                    (Ok(x), Ok(y)) => x.cmp(&y),
                    _ => x.cmp(y),
                };
                if o != Ordering::Equal {
                    return o;
                }
            }
            pa.len().cmp(&pb.len())
        }
    }
}

/// A Json helper used by many modules: iterate an array property (or a single value).
pub fn list<'a>(j: &'a Json, key: &str) -> Vec<&'a Json> {
    match j.get(key) {
        Some(Json {
            kind: JsonKind::Array(a),
            ..
        }) => a.iter().collect(),
        Some(v) => vec![v],
        None => vec![],
    }
}
