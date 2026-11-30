//! The validator: walks an instance tree against StructureDefinitions (base
//! types, declared profiles, requested profiles), checking cardinality, types,
//! slicing, fixed/pattern values, invariants, bindings, extensions, references
//! and the resource-specific rules.

mod binding;
mod bundle;
mod primitive;
mod questionnaire;
mod resources;
mod xhtml;

use crate::context::Context;
use crate::fhirpath::{self, value::NodeRef, Env, ExprCache, Hooks, Value};
use crate::json::{Json, JsonKind};
use crate::model::{Kind, NodeId, Tree};
use crate::outcome::{Issue, Outcome, Severity};
use crate::parse::ParseOptions;
use crate::structure::{ElemDef, StructDef};
use std::collections::HashSet;
use std::sync::Arc;

#[derive(Debug, Clone)]
pub struct ValidationOptions {
    /// Extra profiles every resource is validated against.
    pub profiles: Vec<String>,
    /// Severity for best-practice invariants (None = ignore).
    pub best_practice: Option<Severity>,
    /// Extension URLs starting with any of these are accepted without a definition.
    pub allowed_extension_domains: Vec<String>,
    pub any_extensions: bool,
    /// Accept example.org / acme.com references without checking them.
    pub examples_mode: bool,
    /// Severity of a wrong display name.
    pub wrong_display: Severity,
    pub allow_comments: bool,
    pub security_checks: bool,
    /// Check that each Bundle entry resource reference resolves.
    pub check_bundle_references: bool,
    /// Report information-level issues.
    pub include_information: bool,
}

impl Default for ValidationOptions {
    fn default() -> Self {
        ValidationOptions {
            profiles: vec![],
            best_practice: None,
            allowed_extension_domains: vec![],
            any_extensions: false,
            examples_mode: false,
            wrong_display: Severity::Error,
            allow_comments: false,
            security_checks: false,
            check_bundle_references: true,
            include_information: true,
        }
    }
}

pub struct Validator {
    pub ctx: Arc<Context>,
    pub opts: ValidationOptions,
    pub(crate) exprs: ExprCache,
    /// Optional terminology service for code systems that aren't available locally.
    pub tx: Option<Arc<dyn crate::terminology::Terminology>>,
}

impl Validator {
    pub fn new(ctx: Arc<Context>) -> Validator {
        Validator {
            ctx,
            opts: ValidationOptions::default(),
            exprs: ExprCache::default(),
            tx: None,
        }
    }
    pub fn with_options(ctx: Arc<Context>, opts: ValidationOptions) -> Validator {
        Validator {
            ctx,
            opts,
            exprs: ExprCache::default(),
            tx: None,
        }
    }

    /// Attach a terminology service.
    pub fn with_terminology(mut self, tx: Arc<dyn crate::terminology::Terminology>) -> Validator {
        self.tx = Some(tx);
        self
    }

    /// Parse and validate a document (JSON or XML).
    pub fn validate_text(&self, text: &str) -> Outcome {
        self.validate_text_with(text, &self.opts.profiles)
    }

    pub fn validate_text_with(&self, text: &str, profiles: &[String]) -> Outcome {
        let (tree, mut issues) = crate::parse::parse(
            &self.ctx,
            text,
            &ParseOptions {
                allow_comments: self.opts.allow_comments,
            },
        );
        if let Some(tree) = tree {
            let tree = Arc::new(tree);
            issues.extend(self.validate_tree(&tree, profiles));
        }
        finish(issues, self.opts.include_information)
    }

    /// Validate an already-parsed tree.
    pub fn validate_tree(&self, tree: &Arc<Tree>, profiles: &[String]) -> Vec<Issue> {
        let mut v = VCtx::new(self, tree.clone());
        v.validate_root(profiles);
        v.issues
    }

    /// Does the node conform to the profile (no errors)?
    pub fn conforms(&self, tree: &Arc<Tree>, node: NodeId, profile: &str) -> Option<bool> {
        let sd = self.ctx.structure(profile)?;
        let mut v = VCtx::new(self, tree.clone());
        v.silent_depth = 1;
        v.validate_element(node, &sd, 0);
        Some(!v.issues.iter().any(|i| i.severity.is_error()))
    }
}

/// Sort, de-duplicate and wrap issues.
pub fn finish(mut issues: Vec<Issue>, include_info: bool) -> Outcome {
    if !include_info {
        issues.retain(|i| i.severity != Severity::Information);
    }
    let mut seen = HashSet::new();
    issues.retain(|i| seen.insert((i.severity, i.path.clone(), i.message.clone())));
    issues.sort_by_key(|i| (i.line, i.col));
    Outcome { issues }
}

pub(crate) struct VCtx<'v> {
    pub v: &'v Validator,
    pub ctx: &'v Context,
    pub tree: Arc<Tree>,
    pub issues: Vec<Issue>,
    done: HashSet<(NodeId, String)>,
    /// > 0 while probing (slice matching): issues are collected but discarded by the caller.
    pub silent_depth: usize,
    depth: usize,
}

pub(crate) fn sd_label(sd: &StructDef) -> String {
    match &sd.version {
        Some(v) => format!("{}|{}", sd.url, v),
        None => sd.url.clone(),
    }
}

impl<'v> VCtx<'v> {
    pub fn new(v: &'v Validator, tree: Arc<Tree>) -> VCtx<'v> {
        VCtx {
            v,
            ctx: &v.ctx,
            tree,
            issues: Vec::new(),
            done: HashSet::new(),
            silent_depth: 0,
            depth: 0,
        }
    }

    pub fn issue(
        &mut self,
        node: NodeId,
        sev: Severity,
        code: &'static str,
        rule: &'static str,
        msg: String,
    ) {
        let n = self.tree.node(node);
        let path = jpath(&self.tree, node);
        self.issues.push(Issue {
            severity: sev,
            code,
            message: msg,
            path,
            line: n.pos.line,
            col: n.pos.col,
            rule,
            source: None,
        });
    }

    pub fn error(&mut self, node: NodeId, code: &'static str, rule: &'static str, msg: String) {
        self.issue(node, Severity::Error, code, rule, msg);
    }
    pub fn warning(&mut self, node: NodeId, code: &'static str, rule: &'static str, msg: String) {
        self.issue(node, Severity::Warning, code, rule, msg);
    }
    pub fn info(&mut self, node: NodeId, code: &'static str, rule: &'static str, msg: String) {
        self.issue(node, Severity::Information, code, rule, msg);
    }

    pub(crate) fn depth_ok(&self) -> bool {
        self.depth < 40
    }
    pub(crate) fn current_depth(&self) -> usize {
        self.depth
    }
    pub(crate) fn set_depth(&mut self, d: usize) {
        self.depth = d;
    }

    /// Returns true the first time a key is seen for a node.
    pub fn once(&mut self, node: NodeId, key: String) -> bool {
        self.done.insert((node, key))
    }

    fn validate_root(&mut self, profiles: &[String]) {
        let root = self.tree.root();
        let rt = self.tree.node(root).type_code.clone();
        let Some(sd) = self.ctx.type_def(&rt) else {
            return;
        };
        self.validate_resource(root, &sd);
        for p in profiles {
            match self.ctx.structure(p) {
                Some(psd) => {
                    if psd.type_ != rt && rt == "Bundle" {
                        // apply to the matching entries
                        let entries: Vec<NodeId> = self
                            .tree
                            .children_named(root, "entry")
                            .filter_map(|e| self.tree.child(e, "resource"))
                            .collect();
                        for r in entries {
                            if self.tree.node(r).type_code == psd.type_
                                && self.once(r, format!("resource|{}", psd.url))
                            {
                                self.validate_element(r, &psd, 0);
                            }
                        }
                    } else if psd.type_ != rt
                        && !(psd.kind == "resource"
                            && matches!(psd.type_.as_str(), "Resource" | "DomainResource"))
                    {
                        self.error(
                            root,
                            "invalid",
                            "profile-wrong-type",
                            format!(
                                "Profile {} is for type {}, not {}",
                                sd_label(&psd),
                                psd.type_,
                                rt
                            ),
                        );
                    } else {
                        self.validate_element(root, &psd, 0);
                    }
                }
                None => self.error(
                    root,
                    "not-found",
                    "profile-unknown",
                    format!("Unable to resolve profile {p}"),
                ),
            }
        }
    }

    /// Validate a resource node against its base definition and its declared profiles.
    pub fn validate_resource(&mut self, node: NodeId, sd: &Arc<StructDef>) {
        if !self.once(node, format!("resource|{}", sd.url)) {
            return;
        }
        self.validate_element(node, sd, 0);
        // declared profiles
        if let Some(meta) = self.tree.child(node, "meta") {
            let profs: Vec<(NodeId, String)> = self
                .tree
                .children_named(meta, "profile")
                .filter_map(|p| self.tree.node(p).value.clone().map(|v| (p, v)))
                .collect();
            for (pn, url) in profs {
                match self.ctx.structure(&url) {
                    Some(psd) => {
                        if psd.url == sd.url {
                            continue;
                        }
                        let rt = &self.tree.node(node).type_code;
                        if psd.type_ != *rt
                            && psd.type_ != "Resource"
                            && psd.type_ != "DomainResource"
                        {
                            self.error(
                                pn,
                                "invalid",
                                "profile-wrong-type",
                                format!(
                                    "Profile {} is for type {}, but the resource is a {}",
                                    sd_label(&psd),
                                    psd.type_,
                                    rt
                                ),
                            );
                            continue;
                        }
                        if self.once(node, format!("resource|{}", psd.url)) {
                            self.validate_element(node, &psd, 0);
                        }
                    }
                    None => {
                        self.warning(
                            pn,
                            "informational",
                            "profile-not-found",
                            format!("Profile reference '{url}' has not been checked because it could not be found, and the validator is set to not fetch unknown profiles"),
                        );
                    }
                }
            }
        }
        resources::check_resource(self, node);
    }

    /// Validate `node` against element `ei` of `sd`, then its children.
    pub fn validate_element(&mut self, node: NodeId, sd: &Arc<StructDef>, ei: usize) {
        if self.depth > 60 {
            return;
        }
        self.depth += 1;
        self.local_checks(node, sd, ei);
        if let Some((csd, cei)) = self.children_context(node, sd, ei) {
            if cei == 0 && !Arc::ptr_eq(&csd, sd) {
                self.local_checks(node, &csd, 0);
            }
            self.validate_children(node, &csd, cei);
        }
        self.depth -= 1;
    }

    /// Where the children of `node` are defined.
    fn children_context(
        &mut self,
        node: NodeId,
        sd: &Arc<StructDef>,
        ei: usize,
    ) -> Option<(Arc<StructDef>, usize)> {
        let n = self.tree.node(node);
        let ed = &sd.elements[ei];
        if n.kind == Kind::Primitive {
            // primitive children: id / extension, from the primitive's own definition
            if n.children.is_empty() {
                return None;
            }
            return self.ctx.type_def(&n.type_code).map(|t| (t, 0));
        }
        if !ed.children.is_empty() {
            return Some((sd.clone(), ei));
        }
        if let Some(t) = sd.content_ref_target(ei) {
            return Some((sd.clone(), t));
        }
        if ei == 0 && n.kind == Kind::Resource && sd.elements.len() > 1 {
            return Some((sd.clone(), 0));
        }
        let tc = n.type_code.clone();
        // type profile?
        let tref = ed
            .types
            .iter()
            .find(|t| t.code == tc || (ed.types.len() == 1));
        if let Some(tr) = tref {
            if tr.profiles.len() > 1 && tc != "Reference" && tc != "Extension" {
                let psds: Vec<Arc<StructDef>> = tr
                    .profiles
                    .iter()
                    .filter_map(|p| self.ctx.structure(p))
                    .collect();
                if !psds.is_empty() {
                    for psd in &psds {
                        if self.probe(node, psd, 0) {
                            return Some((psd.clone(), 0));
                        }
                    }
                    if self.once(node, "multiprof".into()) {
                        let names: Vec<String> = psds.iter().map(|p| p.url.clone()).collect();
                        self.error(node, "structure", "type-profile-none", format!("Unable to find a match for the specified profile among choices: {}", names.join(", ")));
                        for psd in psds.iter().skip(1) {
                            self.local_checks(node, psd, 0);
                            self.validate_children(node, psd, 0);
                        }
                    }
                    return Some((psds[0].clone(), 0));
                }
            }
            if !tr.profiles.is_empty() && tc != "Reference" {
                for (pi, p) in tr.profiles.iter().enumerate() {
                    if let Some(psd) = self.ctx.structure(p) {
                        if let Some(Some(el)) = tr.profile_elements.get(pi) {
                            if let Some(ix) = psd.find_by_id(el) {
                                return Some((psd, ix));
                            }
                        }
                        return Some((psd, 0));
                    }
                }
                let p = tr.profiles[0].clone();
                if tc != "Extension" && self.once(node, format!("typeprof|{p}")) {
                    self.error(
                        node,
                        "not-found",
                        "type-profile-unknown",
                        format!("Unable to find profile {p} for the type {tc}"),
                    );
                }
            }
        }
        if tc == "Extension" {
            return self.extension_context(node, sd, ei);
        }
        self.ctx.type_def(&tc).map(|t| (t, 0))
    }

    fn extension_context(
        &mut self,
        node: NodeId,
        sd: &Arc<StructDef>,
        ei: usize,
    ) -> Option<(Arc<StructDef>, usize)> {
        let base = self.ctx.type_def("Extension")?;
        let url = self
            .tree
            .child_value(node, "url")
            .map(String::from)
            .unwrap_or_default();
        if url.is_empty() {
            if self.once(node, "ext-no-url".into()) {
                self.error(node, "structure", "extension-no-url", "Extension.url is required in order to identify, use and validate the extension".into());
            }
            return Some((base, 0));
        }
        // nested extension inside a complex extension definition: url is a local name
        if !url.contains(':') && sd.type_ == "Extension" {
            let defined = sd.find_by_path("Extension.extension").map(|ix| {
                sd.elements[ix].slices.iter().any(|&sl| {
                    sd.children_of(sl)
                        .map(|kids| {
                            kids.iter().any(|&k| {
                                sd.elements[k].name == "url"
                                    && sd.elements[k]
                                        .fixed
                                        .as_ref()
                                        .and_then(|(_, j)| json_prim_text(j))
                                        .as_deref()
                                        == Some(url.as_str())
                            })
                        })
                        .unwrap_or(false)
                        || sd.elements[sl].slice_name.as_deref() == Some(url.as_str())
                })
            });
            if defined == Some(false)
                && sd.derivation == "constraint"
                && self.once(node, "subext".into())
            {
                let p = format!("{}[url='{}']", jpath(&self.tree, node), url);
                let n = self.tree.node(node);
                self.issues.push(Issue {
                    severity: Severity::Error,
                    code: "structure",
                    message: format!(
                        "Sub-extension url '{url}' is not defined by the Extension {}",
                        sd_label(sd)
                    ),
                    path: p,
                    line: n.pos.line,
                    col: n.pos.col,
                    rule: "extension-sub-unknown",
                    source: None,
                });
            }
            return Some((base, 0));
        }
        let url = match url.split_once('|') {
            Some((u, ver)) => {
                if self.once(node, "ext-versioned".into()) {
                    self.error(
                        node,
                        "structure",
                        "extension-versioned",
                        format!("The extension URL must not contain a version (found '|{ver}')"),
                    );
                }
                u.to_string()
            }
            None => url,
        };
        if self.v.opts.any_extensions
            || self
                .v
                .opts
                .allowed_extension_domains
                .iter()
                .any(|d| url.starts_with(d.as_str()))
        {
            if let Some(esd) = self.ctx.structure(&url) {
                return Some((esd, 0));
            }
            return Some((base, 0));
        }
        let _ = ei;
        match self.ctx.structure(&url) {
            Some(esd) => {
                if esd.type_ != "Extension" {
                    self.error(node, "structure", "extension-not-extension", format!("The URL {url} refers to a StructureDefinition of type {}, not an extension definition", esd.type_));
                    return Some((base, 0));
                }
                self.check_extension_context(node, &esd);
                if self.tree.node(node).name == "modifierExtension" {
                    let is_mod = esd
                        .elements
                        .iter()
                        .find(|e| e.path == "Extension")
                        .map(|e| e.is_modifier)
                        .unwrap_or(false);
                    if !is_mod {
                        self.error(node, "structure", "extension-not-modifier", format!("Extension {url} is not a modifier extension, but is used as a modifierExtension"));
                    }
                } else if esd.elements.first().map(|e| e.is_modifier).unwrap_or(false) {
                    self.error(node, "structure", "extension-is-modifier", format!("Extension {url} is a modifier extension, and must be used as a modifierExtension"));
                }
                if let Some(status) = esd.raw.str_at("status") {
                    if status == "retired" {
                        self.warning(
                            node,
                            "business-rule",
                            "extension-retired",
                            format!("The extension {url} is retired"),
                        );
                    }
                }
                Some((esd, 0))
            }
            None => {
                if self.once(node, "ext-unknown".into()) {
                    let example = url.starts_with("http://example.org")
                        || url.starts_with("https://example.org")
                        || url.starts_with("http://acme.com");
                    if example && !self.v.opts.examples_mode {
                        if let Some(u) = self.tree.child(node, "url") {
                            self.error(
                                u,
                                "invalid",
                                "example-url",
                                format!("Example URLs are not allowed in this context ({url})"),
                            );
                        }
                    }
                    if example && self.v.opts.examples_mode {
                        // example URLs are accepted in examples mode
                    } else {
                        self.error(
                            node,
                            "structure",
                            "extension-unknown",
                            format!(
                                "The extension {url} could not be found so is not allowed here"
                            ),
                        );
                    }
                }
                Some((base, 0))
            }
        }
    }

    fn check_extension_context(&mut self, node: NodeId, esd: &Arc<StructDef>) {
        if esd.contexts.is_empty() {
            return;
        }
        let Some(parent) = self.tree.node(node).parent else {
            return;
        };
        let pn = self.tree.node(parent);
        // element path of the parent, without indexes: Patient.name / HumanName
        let parent_path = def_path(&self.tree, parent);
        let parent_def_path = pn
            .def
            .as_ref()
            .map(|(sd, i)| sd.elements[*i].path.clone())
            .unwrap_or_default();
        let parent_ref_path = pn
            .def
            .as_ref()
            .and_then(|(sd, i)| {
                sd.content_ref_target(*i)
                    .map(|t| sd.elements[t].path.clone())
            })
            .unwrap_or_default();
        let parent_type = pn.type_code.clone();
        let parent_url = if parent_type == "Extension" {
            self.tree.child_value(parent, "url").map(String::from)
        } else {
            None
        };
        let mut ok = false;
        for (ctype, expr) in &esd.contexts {
            match ctype.as_str() {
                "element" => {
                    let e = expr.as_str();
                    if e == "Element"
                        || e == "Base"
                        || e == "*"
                        || e == parent_path
                        || e == parent_type
                        || e == parent_def_path
                        || (!parent_ref_path.is_empty() && e == parent_ref_path)
                        || ((e == "Resource" || e == "DomainResource") && pn.kind == Kind::Resource)
                        || (matches!(e, "CanonicalResource" | "MetadataResource")
                            && pn.kind == Kind::Resource
                            && self
                                .ctx
                                .type_def(&parent_type)
                                .and_then(|sd| sd.find_by_path(&format!("{parent_type}.url")))
                                .is_some())
                        || self.inside_datatype(parent, e)
                        || is_subtype(self.ctx, &parent_type, e)
                    {
                        ok = true;
                    } else if let Some(stripped) = e.strip_suffix("[x]") {
                        if parent_path.starts_with(stripped) {
                            ok = true;
                        }
                    } else if e.contains('.') && self.context_path_matches(parent, e) {
                        ok = true;
                    }
                    // extension on an extension of a given url: "Extension" context with "#" notation
                    if let Some((u, _)) = e.split_once('#') {
                        if parent_url.as_deref() == Some(u) {
                            ok = true;
                        }
                    }
                }
                "extension" => {
                    if parent_url.as_deref() == Some(expr.as_str()) {
                        ok = true;
                    }
                }
                "fhirpath" => {
                    ok = true;
                    if let Ok(e) = self.v.exprs.get(expr) {
                        let hooks = VHooks {
                            v: self.v,
                            tree: self.tree.clone(),
                        };
                        let env = Env::new(Some(self.ctx), &hooks);
                        let input = vec![Value::Node(NodeRef {
                            tree: self.tree.clone(),
                            id: self.tree.resource_of(parent),
                        })];
                        if let Ok(r) = fhirpath::evaluate(&e, &input, &env) {
                            ok = r
                                .iter()
                                .any(|x| matches!(x, Value::Node(n) if n.id == parent));
                        }
                    }
                }
                _ => ok = true,
            }
            if ok {
                break;
            }
        }
        if ok {
            for inv in esd.context_invariants.clone() {
                if let Ok(Some(false)) = self.eval_bool(parent, &inv) {
                    self.error(
                        parent,
                        "structure",
                        "extension-context-invariant",
                        format!("The extension {} is not allowed to be used at this point (based on context invariant '{inv}')", esd.url),
                    );
                }
            }
        }
        if !ok {
            let allowed: Vec<String> = esd
                .contexts
                .iter()
                .map(|(t, e)| format!("{}:{}", &t[..1], e))
                .collect();
            self.error(
                parent,
                "structure",
                "extension-context",
                format!("The extension {} is not allowed to be used at this point (allowed = {}; this element is [{}; {}])", esd.url, allowed.join(", "), parent_path, parent_type),
            );
        }
    }

    /// Is the node nested inside an element of datatype `t` (not a resource type)?
    fn inside_datatype(&self, node: NodeId, t: &str) -> bool {
        if self.ctx.is_resource_type(t)
            || matches!(
                t,
                "Element" | "BackboneElement" | "Resource" | "DomainResource"
            )
        {
            return false;
        }
        let mut cur = self.tree.node(node).parent;
        while let Some(c) = cur {
            let n = self.tree.node(c);
            if n.kind == Kind::Resource {
                return false;
            }
            if n.type_code == t {
                return true;
            }
            cur = n.parent;
        }
        false
    }

    /// Does a context like "HumanName.family" or "Patient.contact.name" match the node?
    fn context_path_matches(&self, node: NodeId, ctx_path: &str) -> bool {
        let segs: Vec<&str> = ctx_path.split('.').collect();
        let mut cur = node;
        for seg in segs[1..].iter().rev() {
            let n = self.tree.node(cur);
            let seg = seg.trim_end_matches("[x]");
            if n.name != seg {
                return false;
            }
            match n.parent {
                Some(p) => cur = p,
                None => return false,
            }
        }
        let n = self.tree.node(cur);
        let ty = segs[0];
        n.type_code == ty
            || is_subtype(self.ctx, &n.type_code, ty)
            || (n.kind == Kind::Resource && matches!(ty, "Resource" | "DomainResource"))
    }

    fn validate_children(&mut self, node: NodeId, sd: &Arc<StructDef>, ei: usize) {
        let Some(defs) = sd.children_of(ei).map(|d| d.to_vec()) else {
            return;
        };
        let kids: Vec<NodeId> = self.tree.node(node).children.clone();
        let mut claimed: HashSet<NodeId> = HashSet::new();
        for d in defs {
            let ed = &sd.elements[d];
            let bname = ed.base_name().to_string();
            let matching: Vec<NodeId> = kids
                .iter()
                .copied()
                .filter(|&k| self.tree.node(k).name == bname)
                .collect();
            claimed.extend(matching.iter().copied());
            // cardinality
            let count = matching.len() as u32;
            let label = sd_label(sd);
            if count < ed.min && self.once(node, format!("min|{}|{}", ed.path, ed.min)) {
                self.error(
                    node,
                    "structure",
                    "cardinality-min",
                    format!(
                        "{}: minimum required = {}, but only found {} (from {})",
                        ed.path, ed.min, count, label
                    ),
                );
            }
            if ed.max != crate::structure::UNBOUNDED
                && count > ed.max
                && self.once(node, format!("max|{}|{}", ed.path, ed.max))
            {
                let target = node;
                let msg = if ed.max == 0 {
                    format!(
                        "{}: max allowed = 0, but found {} (from {})",
                        ed.path, count, label
                    )
                } else {
                    format!(
                        "{}: max allowed = {}, but found {} (from {})",
                        ed.path, ed.max, count, label
                    )
                };
                self.error(target, "structure", "cardinality-max", msg);
            }
            if matching.is_empty()
                && (ed.slicing.is_none() || ed.slices.iter().all(|&sl| sd.elements[sl].min == 0))
            {
                continue;
            }
            if ed.slicing.is_some() && !ed.slices.is_empty() {
                self.process_slicing(node, sd, d, &matching);
            } else {
                for m in matching {
                    self.validate_child(m, sd, d);
                }
            }
        }
        let _ = claimed;
    }

    /// Validate one child instance against element definition `d`.
    pub fn validate_child(&mut self, m: NodeId, sd: &Arc<StructDef>, d: usize) {
        let ed = &sd.elements[d];
        let n = self.tree.node(m);
        let tc = n.type_code.clone();
        // type allowed here?
        if !ed.types.is_empty()
            && ed.content_reference.is_none()
            && (ed.is_choice() || ed.types.len() > 1)
        {
            let allowed = ed
                .types
                .iter()
                .any(|t| type_matches(self.ctx, &tc, &t.code));
            if !allowed {
                let list: Vec<&str> = ed.types.iter().map(|t| t.code.as_str()).collect();
                let parent = self.tree.node(m).parent.unwrap_or(m);
                let msg = if sd.type_ == "Extension" && ed.path == "Extension.value[x]" {
                    format!(
                        "The Extension '{}' definition allows for the types [{}] but found type {}",
                        sd.url,
                        list.join(", "),
                        tc
                    )
                } else {
                    format!("The type of element {} is not known - it could not be determined from the information available. Valid types at this point are {}", self.tree.node(m).src_name, list.join(", "))
                };
                self.error(parent, "structure", "type-not-allowed", msg);
                return;
            }
        }
        if n.kind == Kind::Resource {
            let rt = tc.clone();
            if let Some(rsd) = self.ctx.type_def(&rt) {
                self.validate_resource(m, &rsd);
            }
            // resource type restrictions + profiles from the holder definition
            let types: Vec<_> = ed.types.clone();
            if !types.is_empty()
                && !types.iter().any(|t| {
                    t.code == "Resource" || t.code == rt || is_subtype(self.ctx, &rt, &t.code)
                })
            {
                let list: Vec<&str> = types.iter().map(|t| t.code.as_str()).collect();
                self.error(
                    m,
                    "structure",
                    "resource-type-not-allowed",
                    format!(
                        "The type '{}' is not allowed at this point (must be one of {})",
                        rt,
                        list.join(", ")
                    ),
                );
            }
            for t in types {
                for p in &t.profiles {
                    match self.ctx.structure(p) {
                        Some(psd) => {
                            if (psd.type_ == rt || psd.type_ == "Resource")
                                && self.once(m, format!("resource|{}", psd.url))
                            {
                                self.validate_element(m, &psd, 0);
                            }
                        }
                        None => self.error(
                            m,
                            "not-found",
                            "profile-unknown",
                            format!("Unknown profile {p}"),
                        ),
                    }
                }
            }
            self.local_checks(m, sd, d);
            return;
        }
        self.validate_element(m, sd, d);
    }

    // ------------------------------------------------------------- slicing

    fn process_slicing(&mut self, node: NodeId, sd: &Arc<StructDef>, d: usize, items: &[NodeId]) {
        let base = &sd.elements[d];
        let slicing = base.slicing.clone().unwrap();
        let slices = base.slices.clone();
        let mut assigned: Vec<Option<usize>> = vec![None; items.len()];
        for (i, &it) in items.iter().enumerate() {
            for &s in &slices {
                if self.matches_slice(it, sd, d, s, &slicing.discriminators) {
                    assigned[i] = Some(s);
                    break;
                }
            }
        }
        // ordering
        if slicing.ordered {
            let mut last = 0usize;
            for (i, a) in assigned.iter().enumerate() {
                let pos = match a {
                    Some(s) => slices.iter().position(|x| x == s).unwrap(),
                    None => {
                        if slicing.rules == "openAtEnd" {
                            slices.len()
                        } else {
                            continue;
                        }
                    }
                };
                if pos < last {
                    self.error(items[i], "structure", "slice-order", format!("As specified by profile {}, Element '{}' is out of order in ordered slice", sd_label(sd), base.path));
                }
                last = pos;
            }
        }
        for &s in &slices {
            let se = &sd.elements[s];
            let count = assigned.iter().filter(|a| **a == Some(s)).count() as u32;
            let sname = se.slice_name.clone().unwrap_or_default();
            if count < se.min && self.once(node, format!("slicemin|{}|{}", se.id, se.min)) {
                self.error(
                    node,
                    "structure",
                    "slice-min",
                    format!("Slice '{}:{}': a matching slice is required, but not found (from {}). Note that other slices are allowed in addition to this required slice", base.path, sname, sd_label(sd)),
                );
            }
            if se.max != crate::structure::UNBOUNDED
                && count > se.max
                && self.once(node, format!("slicemax|{}|{}", se.id, se.max))
            {
                self.error(
                    node,
                    "structure",
                    "slice-max",
                    format!(
                        "{}:{}: max allowed = {}, but found {} (from {})",
                        base.path,
                        sname,
                        se.max,
                        count,
                        sd_label(sd)
                    ),
                );
            }
        }
        for (i, &it) in items.iter().enumerate() {
            match assigned[i] {
                Some(s) => {
                    // nested re-slicing on the slice itself is handled by its own children
                    self.validate_child(it, sd, s);
                }
                None => {
                    if slicing.rules == "closed" {
                        self.error(
                            it,
                            "structure",
                            "slice-closed",
                            format!("This element does not match any known slice defined in the profile {} and slicing is CLOSED", sd_label(sd)),
                        );
                    } else if self.tree.node(it).name != "extension"
                        && self.tree.node(it).name != "modifierExtension"
                    {
                        self.info(
                            it,
                            "informational",
                            "slice-none",
                            format!(
                                "This element does not match any known slice defined in the profile {} (this may not be a problem, but you should check that it's not intended to match a slice)",
                                sd_label(sd)
                            ),
                        );
                    }
                    self.validate_child(it, sd, d);
                }
            }
        }
    }

    fn matches_slice(
        &mut self,
        item: NodeId,
        sd: &Arc<StructDef>,
        base: usize,
        s: usize,
        discs: &[crate::structure::Discriminator],
    ) -> bool {
        if discs.is_empty() {
            // no discriminator: match if the item validates against the slice
            return self.probe(item, sd, s);
        }
        let _ = base;
        for disc in discs {
            let path = disc.path.trim();
            let targets = self.def_at_path(sd, s, path);
            let values = self.instance_at_path(item, path);
            let ok = match disc.kind.as_str() {
                "value" | "pattern" => {
                    let mut constraint_found = false;
                    let mut ok = true;
                    for (tsd, ti) in &targets {
                        let te = &tsd.elements[*ti];
                        if let Some((ty, fx)) = te.fixed.clone().or(te.pattern.clone()) {
                            constraint_found = true;
                            let exact = te.fixed.is_some();
                            if !values.iter().any(|v| match v {
                                Value::Node(n) => self.json_matches_node(&fx, &ty, n.id, exact),
                                other => match fhirpath::value::value_to_string(other) {
                                    Some(s) => json_prim_text(&fx).as_deref() == Some(s.as_str()),
                                    None => false,
                                },
                            }) {
                                ok = false;
                            }
                        } else if let Some(b) = te.binding.clone() {
                            if b.strength == "required" {
                                if let Some(vs) = &b.value_set {
                                    constraint_found = true;
                                    let exp = crate::terminology::expand(self.ctx, vs);
                                    let any =
                                        values.iter().any(|v| self.value_in_expansion(v, &exp));
                                    if !any {
                                        ok = false;
                                    }
                                }
                            }
                        } else if disc.kind == "value" && te.max == 0 {
                            constraint_found = true;
                            ok = values.is_empty();
                        }
                    }
                    if !constraint_found {
                        // the constraint sits below the discriminator path (nested slices / patterns):
                        // validate the item against the slice and look only at errors under the values
                        ok = self.probe_restricted(item, &values, sd, s, path);
                    }
                    ok
                }
                "exists" => {
                    let (min, max) = targets
                        .first()
                        .map(|(tsd, ti)| (tsd.elements[*ti].min, tsd.elements[*ti].max))
                        .unwrap_or((0, 1));
                    if min > 0 {
                        !values.is_empty()
                    } else if max == 0 {
                        values.is_empty()
                    } else {
                        true
                    }
                }
                "type" if path.ends_with("resolve()") => {
                    let ref_path = path.trim_end_matches("resolve()").trim_end_matches('.');
                    let ref_targets = if ref_path.is_empty() || ref_path == "$this" {
                        vec![(sd.clone(), s)]
                    } else {
                        self.def_at_path(sd, s, ref_path)
                    };
                    let want: Vec<String> = ref_targets
                        .iter()
                        .flat_map(|(tsd, ti)| {
                            tsd.elements[*ti]
                                .types
                                .iter()
                                .flat_map(|t| t.target_profiles.clone())
                                .collect::<Vec<_>>()
                        })
                        .map(|p| {
                            self.ctx
                                .structure(&p)
                                .map(|psd| psd.type_.clone())
                                .unwrap_or_else(|| p.rsplit('/').next().unwrap_or("").to_string())
                        })
                        .collect();
                    want.is_empty() || (!values.is_empty() && values.iter().all(|v| matches!(v, Value::Node(n) if want.iter().any(|w| type_matches(self.ctx, &n.node().type_code, w)))))
                }
                "type" => {
                    let want: Vec<String> = targets
                        .first()
                        .map(|(tsd, ti)| {
                            tsd.elements[*ti]
                                .types
                                .iter()
                                .map(|t| t.code.clone())
                                .collect()
                        })
                        .unwrap_or_default();
                    let want = if path.contains("ofType(") {
                        let t = path
                            .rsplit("ofType(")
                            .next()
                            .unwrap()
                            .trim_end_matches(')')
                            .to_string();
                        vec![t]
                    } else {
                        want
                    };
                    !values.is_empty()
                        && values.iter().all(|v| match v {
                            Value::Node(n) => want
                                .iter()
                                .any(|w| type_matches(self.ctx, &n.node().type_code, w)),
                            _ => false,
                        })
                }
                "profile" if path.ends_with("resolve()") => {
                    let ref_path = path.trim_end_matches("resolve()").trim_end_matches('.');
                    let ref_targets = if ref_path.is_empty() || ref_path == "$this" {
                        vec![(sd.clone(), s)]
                    } else {
                        self.def_at_path(sd, s, ref_path)
                    };
                    let profiles: Vec<String> = ref_targets
                        .iter()
                        .flat_map(|(tsd, ti)| {
                            tsd.elements[*ti]
                                .types
                                .iter()
                                .flat_map(|t| t.target_profiles.clone())
                                .collect::<Vec<_>>()
                        })
                        .collect();
                    if profiles.is_empty() {
                        true
                    } else {
                        values.iter().any(|v| match v {
                            Value::Node(n) => {
                                profiles.iter().any(|p| match self.ctx.structure(p) {
                                    Some(psd) => {
                                        if psd.type_ != n.node().type_code
                                            && psd.type_ != "Resource"
                                        {
                                            return false;
                                        }
                                        let mut sub = VCtx::new(self.v, n.tree.clone());
                                        sub.silent_depth = 1;
                                        sub.depth = self.depth + 5;
                                        sub.validate_element(n.id, &psd, 0);
                                        !sub.issues.iter().any(|i| i.severity.is_error())
                                    }
                                    None => false,
                                })
                            }
                            _ => false,
                        })
                    }
                }
                "profile" => {
                    let profiles: Vec<String> = targets
                        .first()
                        .map(|(tsd, ti)| {
                            tsd.elements[*ti]
                                .types
                                .iter()
                                .flat_map(|t| {
                                    if path.ends_with("resolve()") {
                                        t.target_profiles.clone()
                                    } else {
                                        t.profiles.clone()
                                    }
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                    let profiles = if profiles.is_empty() {
                        targets
                            .first()
                            .map(|(tsd, ti)| {
                                tsd.elements[*ti]
                                    .types
                                    .iter()
                                    .flat_map(|t| t.profiles.clone())
                                    .collect()
                            })
                            .unwrap_or_default()
                    } else {
                        profiles
                    };
                    if profiles.is_empty() {
                        true
                    } else {
                        values.iter().any(|v| match v {
                            Value::Node(n) => {
                                profiles.iter().any(|p| match self.ctx.structure(p) {
                                    Some(psd) => {
                                        let nt = &n.node().type_code;
                                        if psd.type_ != *nt
                                            && !(n.node().kind == Kind::Resource
                                                && matches!(
                                                    psd.type_.as_str(),
                                                    "Resource" | "DomainResource"
                                                ))
                                            && !is_subtype(self.ctx, nt, &psd.type_)
                                        {
                                            return false;
                                        }
                                        let mut sub = VCtx::new(self.v, n.tree.clone());
                                        sub.silent_depth = 1;
                                        sub.depth = self.depth + 5;
                                        sub.validate_element(n.id, &psd, 0);
                                        !sub.issues.iter().any(|i| i.severity.is_error())
                                    }
                                    None => false,
                                })
                            }
                            _ => false,
                        })
                    }
                }
                _ => true,
            };
            if !ok {
                return false;
            }
        }
        true
    }

    /// Validate `item` against slice `s` and report whether there are errors located at or
    /// below the discriminator values (or, with no values, whether the slice needs them).
    fn probe_restricted(
        &mut self,
        item: NodeId,
        values: &[Value],
        sd: &Arc<StructDef>,
        s: usize,
        path: &str,
    ) -> bool {
        if values.is_empty() {
            let t = self.def_at_path(sd, s, path);
            return t
                .first()
                .map(|(tsd, ti)| tsd.elements[*ti].min == 0)
                .unwrap_or(true);
        }
        let prefixes: Vec<String> = values
            .iter()
            .filter_map(|v| match v {
                Value::Node(n) if Arc::ptr_eq(&n.tree, &self.tree) => Some(jpath(&self.tree, n.id)),
                _ => None,
            })
            .collect();
        if prefixes.is_empty() {
            return true;
        }
        let mut sub = VCtx::new(self.v, self.tree.clone());
        sub.silent_depth = 1;
        sub.depth = self.depth + 3;
        sub.validate_element(item, sd, s);
        !sub.issues.iter().any(|i| {
            i.severity.is_error()
                && prefixes.iter().any(|p| {
                    i.path == *p
                        || i.path.starts_with(&format!("{p}."))
                        || i.path.starts_with(&format!("{p}["))
                })
        })
    }

    /// Does `node` validate (no errors) against element `ei` of `sd`?
    pub fn probe(&mut self, node: NodeId, sd: &Arc<StructDef>, ei: usize) -> bool {
        let mut sub = VCtx::new(self.v, self.tree.clone());
        sub.silent_depth = 1;
        sub.depth = self.depth + 3;
        sub.validate_element(node, sd, ei);
        if std::env::var("KILN_DEBUG_PROBE").is_ok() {
            for i in sub.issues.iter().filter(|i| i.severity.is_error()) {
                eprintln!("probe {}: {}", sd.url, i.display());
            }
        }
        !sub.issues.iter().any(|i| i.severity.is_error())
    }

    fn value_in_expansion(&self, v: &Value, exp: &crate::terminology::Expansion) -> bool {
        use crate::terminology::Membership;
        let Value::Node(n) = v else { return false };
        let t = &n.tree;
        let node = n.node();
        let codings: Vec<(Option<String>, String)> = match node.type_code.as_str() {
            "CodeableConcept" => t
                .children_named(n.id, "coding")
                .filter_map(|c| {
                    t.child_value(c, "code").map(|code| {
                        (
                            t.child_value(c, "system").map(String::from),
                            code.to_string(),
                        )
                    })
                })
                .collect(),
            "Coding" | "Quantity" => t
                .child_value(n.id, "code")
                .map(|c| {
                    vec![(
                        t.child_value(n.id, "system").map(String::from),
                        c.to_string(),
                    )]
                })
                .unwrap_or_default(),
            _ => node
                .value
                .clone()
                .map(|c| vec![(None, c)])
                .unwrap_or_default(),
        };
        codings.iter().any(|(sys, code)| match sys {
            Some(s) => matches!(exp.contains(s, code, self.ctx), Membership::Yes),
            None => exp.codes.keys().any(|(_, c)| c == code),
        })
    }

    /// Evaluate a discriminator path on an instance element.
    fn instance_at_path(&mut self, item: NodeId, path: &str) -> Vec<Value> {
        let start = vec![Value::Node(NodeRef {
            tree: self.tree.clone(),
            id: item,
        })];
        if path == "$this" {
            return start;
        }
        let Ok(expr) = self.v.exprs.get(path) else {
            return vec![];
        };
        let hooks = VHooks {
            v: self.v,
            tree: self.tree.clone(),
        };
        let mut env = Env::new(Some(self.ctx), &hooks);
        env.set_var(
            "resource",
            vec![Value::Node(NodeRef {
                tree: self.tree.clone(),
                id: self.tree.resource_of(item),
            })],
        );
        fhirpath::evaluate(&expr, &start, &env).unwrap_or_default()
    }

    /// Find the element definition(s) reached by a discriminator path from element `ei`.
    pub fn def_at_path(
        &self,
        sd: &Arc<StructDef>,
        ei: usize,
        path: &str,
    ) -> Vec<(Arc<StructDef>, usize)> {
        let mut cur: Vec<(Arc<StructDef>, usize)> = vec![(sd.clone(), ei)];
        for seg in split_path(path) {
            let seg = seg.trim();
            if seg == "$this" || seg.is_empty() {
                continue;
            }
            let mut next = Vec::new();
            for (csd, ci) in &cur {
                if seg == "resolve()" {
                    let e = &csd.elements[*ci];
                    for t in &e.types {
                        for tp in &t.target_profiles {
                            if let Some(psd) = self.ctx.structure(tp) {
                                next.push((psd, 0));
                            }
                        }
                    }
                    continue;
                }
                if let Some(arg) = seg
                    .strip_prefix("ofType(")
                    .and_then(|s| s.strip_suffix(')'))
                {
                    // stay; for choice elements with type slices, pick the matching one
                    let e = &csd.elements[*ci];
                    if let Some(&ts) = e
                        .slices
                        .iter()
                        .find(|&&x| csd.elements[x].types.iter().any(|t| t.code == arg))
                    {
                        next.push((csd.clone(), ts));
                    } else {
                        next.push((csd.clone(), *ci));
                    }
                    continue;
                }
                if let Some(arg) = seg
                    .strip_prefix("extension(")
                    .and_then(|s| s.strip_suffix(')'))
                {
                    let url = arg.trim_matches(|c| c == '\'' || c == '"');
                    let Some((xsd, xi)) = self.child_def(csd, *ci, "extension") else {
                        continue;
                    };
                    let ext = &xsd.elements[xi];
                    let mut found = false;
                    for &sl in &ext.slices {
                        let se = &xsd.elements[sl];
                        if se.types.iter().any(|t| t.profiles.iter().any(|p| p == url)) {
                            found = true;
                            if !se.children.is_empty() {
                                next.push((xsd.clone(), sl));
                            } else if let Some(esd) = self.ctx.structure(url) {
                                next.push((esd, 0));
                            }
                        }
                    }
                    if !found {
                        if let Some(esd) = self.ctx.structure(url) {
                            next.push((esd, 0));
                        }
                    }
                    continue;
                }
                if let Some(c) = self.child_def(csd, *ci, seg) {
                    next.push(c);
                }
            }
            cur = next;
            if cur.is_empty() {
                break;
            }
        }
        cur
    }

    /// Child definition by name, descending into the type definition (or type profile) if needed.
    pub fn child_def(
        &self,
        sd: &Arc<StructDef>,
        ei: usize,
        name: &str,
    ) -> Option<(Arc<StructDef>, usize)> {
        let e = &sd.elements[ei];
        let (csd, cei) = if !e.children.is_empty() {
            (sd.clone(), ei)
        } else if let Some(t) = sd.content_ref_target(ei) {
            (sd.clone(), t)
        } else {
            let t = e.types.first()?;
            let mut found = None;
            for (pi, p) in t.profiles.iter().enumerate() {
                if let Some(psd) = self.ctx.structure(p) {
                    let ix = t
                        .profile_elements
                        .get(pi)
                        .cloned()
                        .flatten()
                        .and_then(|el| psd.find_by_id(&el))
                        .unwrap_or(0);
                    found = Some((psd, ix));
                    break;
                }
            }
            match found {
                Some(f) => f,
                None => (self.ctx.type_def(&t.code)?, 0),
            }
        };
        let kids = csd.children_of(cei)?;
        for &k in kids {
            let ke = &csd.elements[k];
            if ke.base_name() == name || ke.name == name {
                return Some((csd.clone(), k));
            }
        }
        // valueQuantity style name
        for &k in kids {
            let ke = &csd.elements[k];
            if ke.is_choice() {
                if let Some(rest) = name.strip_prefix(ke.base_name()) {
                    if ke
                        .types
                        .iter()
                        .any(|t| crate::structure::type_suffix_matches(&t.code, rest))
                    {
                        if let Some(&ts) = ke.slices.iter().find(|&&x| {
                            csd.elements[x]
                                .types
                                .iter()
                                .any(|t| crate::structure::type_suffix_matches(&t.code, rest))
                        }) {
                            return Some((csd.clone(), ts));
                        }
                        return Some((csd.clone(), k));
                    }
                }
            }
        }
        None
    }

    // ------------------------------------------------------------- local checks

    fn local_checks(&mut self, node: NodeId, sd: &Arc<StructDef>, ei: usize) {
        let ed = &sd.elements[ei];
        let n = self.tree.node(node);
        if n.kind == Kind::Primitive {
            if self.once(node, "primitive".into()) {
                primitive::check(self, node);
            }
            primitive::check_def_limits(self, node, ed);
        } else if (ed.min_value.is_some() || ed.max_value.is_some())
            && matches!(
                n.type_code.as_str(),
                "Quantity" | "Age" | "Duration" | "SimpleQuantity" | "Distance" | "Count"
            )
        {
            primitive::check_quantity_limits(self, node, ed);
        }
        // fixed / pattern
        if let Some((ty, fx)) = &ed.fixed {
            if self.once(node, format!("fixed|{}|{}", sd.url, ed.id))
                && !self.json_matches_node(fx, ty, node, true)
            {
                let desc = json_prim_text(fx).unwrap_or_else(|| fx.to_string_compact());
                let actual = self.tree.node(node).value.clone();
                match actual {
                    Some(a) if self.tree.node(node).kind == Kind::Primitive => self.error(
                        node,
                        "value",
                        "fixed-value",
                        format!(
                            "Value is '{a}' but is fixed to '{desc}' in the profile {}#{}",
                            sd_label(sd),
                            ed.id
                        ),
                    ),
                    _ => {
                        let extras = self.fixed_extras(fx, node);
                        if extras.is_empty() {
                            self.error(node, "value", "fixed-value", format!("The element does not match the fixed value {desc} required by the profile {}#{}", sd_label(sd), ed.id));
                        } else {
                            for (c, name) in extras {
                                self.error(c, "value", "fixed-value", format!("The element {name} is present in the instance but not allowed in the applicable fixed value specified in profile"));
                            }
                        }
                    }
                }
            }
        }
        if let Some((ty, pt)) = &ed.pattern {
            if self.once(node, format!("pattern|{}|{}", sd.url, ed.id))
                && !self.json_matches_node(pt, ty, node, false)
            {
                let desc = json_prim_text(pt).unwrap_or_else(|| pt.to_string_compact());
                self.error(node, "value", "pattern-value", format!("The element does not match the pattern {desc} required by the profile {}#{}", sd_label(sd), ed.id));
            }
        }
        if ed.binding.is_some() {
            binding::check(self, node, sd, ei);
        }
        self.check_invariants(node, sd, ei);
        let tc = self.tree.node(node).type_code.clone();
        if tc == "canonical" {
            let targets: Vec<String> = ed
                .types
                .iter()
                .filter(|t| t.code == "canonical")
                .flat_map(|t| t.target_profiles.clone())
                .collect();
            if !targets.is_empty() {
                if let Some(url) = self.tree.node(node).value.clone() {
                    if let Some(e) = self.ctx.fetch(&url) {
                        let names: Vec<String> = targets
                            .iter()
                            .map(|t| t.rsplit('/').next().unwrap_or("").to_string())
                            .collect();
                        if !names.iter().any(|n| *n == e.rtype || n == "Resource")
                            && self.once(node, "canonical-type".into())
                        {
                            self.error(
                                node,
                                "structure",
                                "canonical-type",
                                format!("Canonical URL '{url}' refers to a resource that has the wrong type. Found {} expecting one of [{}]", e.rtype, names.join(", ")),
                            );
                        }
                    }
                }
            }
        }
        match tc.as_str() {
            "Reference" => {
                if self.once(node, format!("ref|{}|{}", sd.url, ed.id)) {
                    bundle::check_reference(self, node, ed);
                }
            }
            "Coding" | "CodeableConcept" | "Quantity" | "Identifier" | "Attachment"
            | "Narrative" | "Period" | "Range" | "Ratio"
                if self.once(node, "dtcheck".into()) =>
            {
                resources::check_datatype(self, node);
            }
            _ => {}
        }
    }

    fn check_invariants(&mut self, node: NodeId, sd: &Arc<StructDef>, ei: usize) {
        let ed: &ElemDef = &sd.elements[ei];
        if ed.constraints.is_empty() {
            return;
        }
        let constraints = ed.constraints.clone();
        for c in constraints {
            let Some(expr) = c.expression.clone() else {
                continue;
            };
            if !self.once(node, format!("inv|{}|{}", c.key, expr)) {
                continue;
            }
            let sev = if c.best_practice || c.key == "dom-6" {
                match self.v.opts.best_practice {
                    Some(s) => s,
                    None => continue,
                }
            } else if c.severity == "error" {
                Severity::Error
            } else {
                Severity::Warning
            };
            if skip_invariant(&c.key, &expr) {
                continue;
            }
            let expr = invariant_erratum(&c.key, &expr).unwrap_or(expr);
            match self.eval_bool(node, &expr) {
                Ok(Some(true)) | Ok(None) => {}
                Ok(Some(false)) => {
                    let src = c.source.clone().unwrap_or_else(|| sd.url.clone());
                    let mut msg = format!(
                        "Constraint failed: {}: '{}' (defined in {})",
                        c.key, c.human, src
                    );
                    if c.best_practice || c.key == "dom-6" {
                        msg.push_str(" (Best Practice Recommendation)");
                    }
                    self.issue(node, sev, "invariant", "invariant", msg);
                }
                Err(e) => {
                    if self.silent_depth == 0 && std::env::var("KILN_DEBUG").is_ok() {
                        eprintln!("invariant {} failed to evaluate: {} ({})", c.key, e, expr);
                    }
                }
            }
        }
    }

    /// Evaluate an expression against a node as a boolean.
    pub fn eval_bool(&self, node: NodeId, expr: &str) -> Result<Option<bool>, String> {
        let e = self.v.exprs.get(expr)?;
        let hooks = VHooks {
            v: self.v,
            tree: self.tree.clone(),
        };
        let mut env = Env::new(Some(self.ctx), &hooks);
        let res = self.tree.resource_of(node);
        let mut root = res;
        while self.tree.node(root).name == "contained" {
            match self.tree.node(root).parent {
                Some(p) => root = self.tree.resource_of(p),
                None => break,
            }
        }
        let tr = &self.tree;
        env.set_var(
            "resource",
            vec![Value::Node(NodeRef {
                tree: tr.clone(),
                id: res,
            })],
        );
        env.set_var(
            "rootResource",
            vec![Value::Node(NodeRef {
                tree: tr.clone(),
                id: root,
            })],
        );
        env.set_var(
            "context",
            vec![Value::Node(NodeRef {
                tree: tr.clone(),
                id: node,
            })],
        );
        let r = fhirpath::evaluate(
            &e,
            &vec![Value::Node(NodeRef {
                tree: tr.clone(),
                id: node,
            })],
            &env,
        )
        .map_err(|e| e.0)?;
        fhirpath::to_bool(&r).map_err(|e| e.0)
    }

    /// Children present in the instance that a fixed complex value does not allow.
    fn fixed_extras(&self, j: &Json, node: NodeId) -> Vec<(NodeId, String)> {
        let Some(props) = j.as_object() else {
            return vec![];
        };
        let mut out = Vec::new();
        for &c in &self.tree.node(node).children {
            let cn = self.tree.node(c);
            if !props.iter().any(|(k, _, _)| {
                k == &cn.name
                    || k.strip_prefix('_') == Some(cn.name.as_str())
                    || (cn.is_choice && k.starts_with(cn.name.as_str()))
            }) {
                out.push((c, cn.name.clone()));
            }
        }
        out
    }

    /// Does the instance node match a fixed (exact) or pattern value?
    pub fn json_matches_node(&self, j: &Json, _ty: &str, node: NodeId, exact: bool) -> bool {
        let n = self.tree.node(node);
        match &j.kind {
            JsonKind::Object(props) => {
                if n.kind == Kind::Primitive {
                    // pattern on a primitive with extensions (rare)
                    return props.iter().all(|(k, _, _)| k == "extension" || k == "id");
                }
                for (k, _, v) in props {
                    let (name, und) = match k.strip_prefix('_') {
                        Some(b) => (b, true),
                        None => (k.as_str(), false),
                    };
                    let kids: Vec<NodeId> = self.tree.children_named(node, name).collect();
                    let want: Vec<&Json> = match &v.kind {
                        JsonKind::Array(a) => a.iter().collect(),
                        _ => vec![v],
                    };
                    if und {
                        continue;
                    }
                    if exact && kids.len() != want.len() {
                        return false;
                    }
                    let mut used = vec![false; kids.len()];
                    for w in want {
                        let mut found = false;
                        for (i, &kid) in kids.iter().enumerate() {
                            if !used[i] && self.json_matches_node(w, "", kid, exact) {
                                used[i] = true;
                                found = true;
                                break;
                            }
                        }
                        if !found {
                            return false;
                        }
                    }
                }
                if exact {
                    // no extra children
                    for &c in &n.children {
                        let cn = &self.tree.node(c).name;
                        if !props.iter().any(|(k, _, _)| {
                            k == cn
                                || k.strip_prefix('_') == Some(cn.as_str())
                                || (self.tree.node(c).is_choice && k.starts_with(cn.as_str()))
                        }) {
                            return false;
                        }
                    }
                }
                true
            }
            _ => {
                let Some(want) = json_prim_text(j) else {
                    return false;
                };
                match &n.value {
                    Some(v) => {
                        if v == &want {
                            return true;
                        }
                        // numeric equivalence for decimals
                        if let (Ok(a), Ok(b)) = (v.parse::<f64>(), want.parse::<f64>()) {
                            if matches!(j.kind, JsonKind::Number(_)) && a == b && !exact {
                                return true;
                            }
                        }
                        false
                    }
                    None => false,
                }
            }
        }
    }
}

/// Corrected expressions for invariants that are known to be wrong in published definitions.
fn invariant_erratum(key: &str, expr: &str) -> Option<String> {
    match (key, expr) {
        ("que-12", "enableWhen.count() > 2 implies enableBehavior.exists()") => {
            Some("enableWhen.count() > 1 implies enableBehavior.exists()".into())
        }
        _ => None,
    }
}

fn skip_invariant(key: &str, _expr: &str) -> bool {
    // narrative checks are done natively (xhtml module)
    matches!(key, "txt-1" | "txt-2" | "dom-3")
}

pub(crate) fn json_prim_text(j: &Json) -> Option<String> {
    match &j.kind {
        JsonKind::String(s) | JsonKind::Number(s) => Some(s.clone()),
        JsonKind::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

pub(crate) fn is_subtype(ctx: &Context, t: &str, ancestor: &str) -> bool {
    if t == ancestor {
        return true;
    }
    let mut cur = t.to_string();
    for _ in 0..10 {
        let Some(sd) = ctx.type_def(&cur) else {
            return false;
        };
        let Some(b) = &sd.base_definition else {
            return false;
        };
        let bn = b.rsplit('/').next().unwrap_or("").to_string();
        if bn == ancestor {
            return true;
        }
        cur = bn;
    }
    false
}

pub(crate) fn type_matches(ctx: &Context, actual: &str, allowed: &str) -> bool {
    actual == allowed
        || allowed == "*"
        || (allowed.contains('/') && allowed.rsplit('/').next() == Some(actual))
        || (allowed == "Resource" && ctx.is_resource_type(actual))
}

fn split_path(p: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut depth = 0;
    let mut quote = false;
    for c in p.chars() {
        match c {
            '\'' => quote = !quote,
            '(' if !quote => depth += 1,
            ')' if !quote => depth -= 1,
            '.' if depth == 0 && !quote => {
                out.push(std::mem::take(&mut cur));
                continue;
            }
            _ => {}
        }
        cur.push(c);
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Definition-style path of a node (no indexes): Patient.name, Observation.component.code
pub(crate) fn def_path(tree: &Tree, id: NodeId) -> String {
    let mut parts = Vec::new();
    let mut cur = Some(id);
    while let Some(c) = cur {
        let n = tree.node(c);
        if n.kind == Kind::Resource {
            parts.push(n.type_code.clone());
            break;
        }
        parts.push(n.name.clone());
        cur = n.parent;
    }
    if parts.len() == 1 {
        // a datatype root (e.g. from a standalone tree)
        return parts[0].clone();
    }
    parts.reverse();
    // if the path starts at a datatype (extension of a complex type), use the type name
    parts.join(".")
}

/// Java-validator-compatible location: choice elements as name.ofType(Type),
/// embedded resources annotated /*Type/id*/.
pub fn jpath(tree: &Tree, id: NodeId) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut cur = Some(id);
    while let Some(c) = cur {
        let n = tree.node(c);
        let mut s = n.name.clone();
        if let Some(i) = n.index {
            s.push_str(&format!("[{i}]"));
        }
        if n.is_choice {
            s.push_str(&format!(".ofType({})", n.type_code));
        }
        if n.kind == Kind::Resource && n.parent.is_some() {
            let rid = tree.child_value(c, "id").unwrap_or("null");
            s.push_str(&format!("/*{}/{}*/", n.type_code, rid));
        }
        parts.push(s);
        cur = n.parent;
    }
    parts.reverse();
    parts.join(".")
}

/// FHIRPath hooks backed by the validator.
pub(crate) struct VHooks<'a> {
    pub v: &'a Validator,
    pub tree: Arc<Tree>,
}

impl Hooks for VHooks<'_> {
    fn resolve(&self, reference: &str, from: &NodeRef) -> Option<Value> {
        let _ = (reference, from, &self.tree);
        None
    }
    fn member_of(&self, value: &Value, vs: &str) -> Option<bool> {
        use crate::terminology::Membership;
        let exp = crate::terminology::expand(&self.v.ctx, vs);
        let (sys, code) = match value {
            Value::Node(n) => {
                let t = &n.tree;
                match n.node().type_code.as_str() {
                    "Coding" => (
                        t.child_value(n.id, "system").map(String::from),
                        t.child_value(n.id, "code")?.to_string(),
                    ),
                    "CodeableConcept" => {
                        let mut any_unknown = false;
                        for c in t.children_named(n.id, "coding") {
                            if let (Some(s), Some(code)) =
                                (t.child_value(c, "system"), t.child_value(c, "code"))
                            {
                                match exp.contains(s, code, &self.v.ctx) {
                                    Membership::Yes => return Some(true),
                                    Membership::Unknown(_) => any_unknown = true,
                                    Membership::No => {}
                                }
                            }
                        }
                        return if any_unknown { None } else { Some(false) };
                    }
                    _ => (None, n.node().value.clone()?),
                }
            }
            other => (None, other.as_str()?),
        };
        match sys {
            Some(s) => match exp.contains(&s, &code, &self.v.ctx) {
                Membership::Yes => Some(true),
                Membership::No => Some(false),
                Membership::Unknown(_) => None,
            },
            None => Some(exp.codes.keys().any(|(_, c)| *c == code)),
        }
    }
    fn conforms_to(&self, value: &Value, profile: &str) -> Option<bool> {
        match value {
            Value::Node(n) => self.v.conforms(&n.tree, n.id, profile),
            _ => None,
        }
    }
    fn html_checks(&self, value: &Value) -> Option<bool> {
        match value {
            Value::Node(_) => Some(true),
            _ => None,
        }
    }
    fn subsumes(&self, system: &str, a: &str, b: &str) -> Option<bool> {
        let cs = crate::terminology::code_system(&self.v.ctx, system)?;
        Some(cs.is_a(b, a))
    }
}
