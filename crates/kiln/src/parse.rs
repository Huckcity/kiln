//! Parse FHIR JSON and FHIR XML into the typed instance [`Tree`], reporting
//! structural problems (unknown properties, wrong JSON types, arrays vs single
//! values, element order in XML, ...) as validation issues.

use crate::context::{is_primitive, Context};
use crate::json::{Json, JsonKind, JsonOptions, JsonParser, Pos};
use crate::model::{Format, JsonPrim, Kind, Node, NodeId, Tree};
use crate::outcome::{Issue, Severity};
use crate::structure::{lower_first, StructDef};
use std::sync::Arc;

pub const FHIR_NS: &str = "http://hl7.org/fhir";
pub const XHTML_NS: &str = "http://www.w3.org/1999/xhtml";

#[derive(Debug, Clone, Default)]
pub struct ParseOptions {
    pub allow_comments: bool,
}

pub struct Parser<'c> {
    ctx: &'c Context,
    line_starts: Vec<usize>,
    pub tree: Tree,
    pub issues: Vec<Issue>,
}

fn issue(
    sev: Severity,
    code: &'static str,
    rule: &'static str,
    msg: String,
    path: &str,
    pos: Pos,
) -> Issue {
    Issue {
        severity: sev,
        code,
        message: msg,
        path: path.to_string(),
        line: pos.line,
        col: pos.col,
        rule,
        source: None,
    }
}

/// Resolve which definition supplies the children of an element of type `type_code`
/// defined at (sd, elem).
pub fn child_def_context(
    ctx: &Context,
    sd: &Arc<StructDef>,
    elem: usize,
    type_code: &str,
) -> Option<(Arc<StructDef>, usize)> {
    if sd.children_of(elem).is_some() {
        if let Some(t) = sd.content_ref_target(elem) {
            if sd.elements[elem].children.is_empty() {
                return Some((sd.clone(), t));
            }
        }
        return Some((sd.clone(), elem));
    }
    if let Some(t) = sd.content_ref_target(elem) {
        return Some((sd.clone(), t));
    }
    let tsd = ctx.type_def(type_code)?;
    Some((tsd, 0))
}

impl<'c> Parser<'c> {
    pub fn new(ctx: &'c Context, format: Format) -> Self {
        Parser {
            ctx,
            line_starts: Vec::new(),
            tree: Tree::new(format),
            issues: Vec::new(),
        }
    }

    fn xpos(&self, doc: &roxmltree::Document, n: roxmltree::Node) -> Pos {
        xpos_at(&self.line_starts, doc.input_text(), n.range().start)
    }

    fn err(&mut self, rule: &'static str, msg: String, path: &str, pos: Pos) {
        self.issues
            .push(issue(Severity::Error, "structure", rule, msg, path, pos));
    }

    fn path_of(&self, parent: Option<NodeId>, name: &str, index: Option<usize>) -> String {
        let mut p = match parent {
            Some(pid) => format!("{}.{}", self.tree.path(pid), name),
            None => name.to_string(),
        };
        if let Some(i) = index {
            p.push_str(&format!("[{i}]"));
        }
        p
    }

    // ---------------------------------------------------------------- JSON

    pub fn parse_json_text(
        mut self,
        text: &str,
        opts: &ParseOptions,
    ) -> (Option<Tree>, Vec<Issue>) {
        let parsed = JsonParser::new(
            text,
            JsonOptions {
                allow_comments: opts.allow_comments,
                lenient: true,
            },
        )
        .parse_recovering();
        match parsed {
            Err(e) => {
                self.issues.push(issue(
                    Severity::Fatal,
                    "invalid",
                    "json-syntax",
                    format!("Error parsing JSON: {}", e.msg),
                    "",
                    e.pos,
                ));
                (None, self.issues)
            }
            Ok((j, recovered)) => {
                let root = j.str_at("resourceType").unwrap_or("$").to_string();
                for r in recovered {
                    let mut p = root.clone();
                    for seg in &r.path {
                        match seg {
                            crate::json::PathSeg::Key(k) => {
                                p.push('.');
                                p.push_str(k);
                            }
                            crate::json::PathSeg::Index(i) => p.push_str(&format!("[{i}]")),
                        }
                    }
                    self.issues.push(issue(
                        Severity::Error,
                        "invalid",
                        "json-syntax-recovered",
                        r.msg,
                        &p,
                        r.pos,
                    ));
                }
                if j.as_object().is_none() {
                    self.issues.push(issue(
                        Severity::Fatal,
                        "invalid",
                        "json-root",
                        "The JSON root must be an object".into(),
                        "",
                        j.pos,
                    ));
                    return (None, self.issues);
                }
                let ok = self.json_resource(&j, None, None, None);
                if ok.is_none() {
                    return (None, self.issues);
                }
                (Some(self.tree), self.issues)
            }
        }
    }

    pub fn parse_json_value(mut self, j: &Json) -> (Option<Tree>, Vec<Issue>) {
        let ok = self.json_resource(j, None, None, None);
        if ok.is_none() {
            return (None, self.issues);
        }
        (Some(self.tree), self.issues)
    }

    /// Parse a resource object (root, contained, entry.resource...).
    fn json_resource(
        &mut self,
        j: &Json,
        parent: Option<NodeId>,
        name: Option<&str>,
        index: Option<usize>,
    ) -> Option<NodeId> {
        let here = self.path_of(parent, name.unwrap_or(""), index);
        let rt = match j.get("resourceType") {
            Some(v) => match v.as_str() {
                Some(s) => s.to_string(),
                None => {
                    self.issues.push(issue(
                        Severity::Fatal,
                        "structure",
                        "json-resourcetype",
                        "resourceType must be a string".into(),
                        &here,
                        v.pos,
                    ));
                    return None;
                }
            },
            None => {
                let sev = if parent.is_none() {
                    Severity::Fatal
                } else {
                    Severity::Error
                };
                self.issues.push(issue(
                    sev,
                    "structure",
                    "json-no-resourcetype",
                    "Unable to find resourceType property".into(),
                    &here,
                    j.pos,
                ));
                return None;
            }
        };
        let sd = match self.ctx.type_def(&rt) {
            Some(sd) if sd.kind == "resource" || sd.kind == "logical" => sd,
            _ => {
                let sev = if parent.is_none() {
                    Severity::Fatal
                } else {
                    Severity::Error
                };
                self.issues.push(issue(
                    sev,
                    "structure",
                    "unknown-resource-type",
                    format!("Unknown resource type '{rt}'"),
                    &here,
                    j.get("resourceType").unwrap().pos,
                ));
                return None;
            }
        };
        let node = self.tree.add(Node {
            name: name.unwrap_or(&rt).to_string(),
            type_code: rt.clone(),
            kind: Kind::Resource,
            value: None,
            children: vec![],
            parent,
            index,
            pos: j.pos,
            def: Some((sd.clone(), 0)),
            src_name: name.unwrap_or(&rt).to_string(),
            json_prim: JsonPrim::None,
            xhtml: None,
            is_choice: false,
        });
        self.json_children(node, &sd, 0, j, &["resourceType"]);
        Some(node)
    }

    fn json_children(
        &mut self,
        node: NodeId,
        sd: &Arc<StructDef>,
        elem: usize,
        j: &Json,
        skip: &[&str],
    ) {
        let Some(props) = j.as_object() else { return };
        // group underscore props with their partners
        let mut seen: Vec<&str> = Vec::new();
        for (k, kpos, v) in props.iter() {
            if skip.contains(&k.as_str()) {
                continue;
            }
            if seen.contains(&k.as_str()) {
                let p = self.tree.path(node);
                self.err(
                    "json-duplicate",
                    format!("Duplicated property name: {k}"),
                    &p,
                    *kpos,
                );
                continue;
            }
            seen.push(k);
            let (base, underscore) = match k.strip_prefix('_') {
                Some(b) => (b, true),
                None => (k.as_str(), false),
            };
            if underscore && props.iter().any(|(kk, _, _)| kk == base) {
                continue; // handled with the partner
            }
            let partner = if underscore {
                None
            } else {
                props
                    .iter()
                    .find(|(kk, _, _)| kk.strip_prefix('_') == Some(base))
                    .map(|(_, _, v)| v)
            };
            match sd.match_child(elem, base) {
                None => {
                    let p = self.tree.path(node);
                    self.err(
                        "unknown-property",
                        format!("Unrecognized property '{k}'"),
                        &p,
                        *kpos,
                    );
                }
                Some((ci, choice_type)) => {
                    let (val, und) = if underscore {
                        (None, Some(v))
                    } else {
                        (Some(v), partner)
                    };
                    self.json_property(node, sd, ci, base, choice_type, val, und, *kpos);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn json_property(
        &mut self,
        node: NodeId,
        sd: &Arc<StructDef>,
        ci: usize,
        src_name: &str,
        choice_type: Option<String>,
        val: Option<&Json>,
        und: Option<&Json>,
        kpos: Pos,
    ) {
        let ed = &sd.elements[ci];
        let name = ed.base_name().to_string();
        let is_choice = ed.is_choice();
        let type_code = match &choice_type {
            Some(t) => t.clone(),
            None => {
                if ed.content_reference.is_some()
                    || (sd.children_of(ci).is_some() && !ed.children.is_empty())
                {
                    ed.single_type().unwrap_or("BackboneElement").to_string()
                } else {
                    match ed.single_type() {
                        Some(t) => t.to_string(),
                        None => {
                            if ed.types.is_empty() {
                                "BackboneElement".to_string()
                            } else {
                                ed.types[0].code.clone()
                            }
                        }
                    }
                }
            }
        };
        let repeating = ed.is_repeating();
        let primitive = is_primitive(&type_code);
        let parent_path = self.tree.path(node);
        let ppath = format!("{parent_path}.{name}");

        if primitive {
            // collect values and underscore objects in parallel
            let vals: Vec<Option<&Json>> = match val {
                Some(Json {
                    kind: JsonKind::Array(a),
                    pos,
                }) => {
                    if !repeating {
                        self.err(
                            "json-array-not-allowed",
                            format!(
                                "This property must be a simple value, not an array (at {name})"
                            ),
                            &ppath,
                            *pos,
                        );
                    }
                    if a.is_empty() {
                        self.err("json-array-empty", "Array cannot be empty - the property should not be present if it has no values".into(), &ppath, *pos);
                    }
                    a.iter()
                        .map(|x| {
                            if matches!(x.kind, JsonKind::Null) {
                                None
                            } else {
                                Some(x)
                            }
                        })
                        .collect()
                }
                Some(v) => {
                    if repeating {
                        self.err(
                            "json-array-required",
                            format!(
                                "This property must be an Array, not a {}",
                                json_kind_desc(v)
                            ),
                            &ppath,
                            v.pos,
                        );
                    }
                    vec![Some(v)]
                }
                None => vec![],
            };
            let unds: Vec<Option<&Json>> = match und {
                Some(Json {
                    kind: JsonKind::Array(a),
                    pos,
                }) => {
                    if !repeating {
                        self.err(
                            "json-array-not-allowed",
                            format!(
                                "This property must be a simple value, not an array (at _{name})"
                            ),
                            &ppath,
                            *pos,
                        );
                    }
                    if a.is_empty() {
                        self.err("json-array-empty", "Array cannot be empty - the property should not be present if it has no values".into(), &ppath, *pos);
                    }
                    a.iter()
                        .map(|x| {
                            if matches!(x.kind, JsonKind::Null) {
                                None
                            } else {
                                Some(x)
                            }
                        })
                        .collect()
                }
                Some(v) => {
                    if repeating
                        && val
                            .map(|x| matches!(x.kind, JsonKind::Array(_)))
                            .unwrap_or(true)
                    {
                        self.err(
                            "json-array-required",
                            format!(
                                "This property must be an Array, not a {}",
                                json_kind_desc(v)
                            ),
                            &ppath,
                            v.pos,
                        );
                    }
                    vec![Some(v)]
                }
                None => vec![],
            };
            if !vals.is_empty() && !unds.is_empty() && vals.len() != unds.len() {
                self.err(
                    "json-array-mismatch",
                    format!(
                        "The arrays for {name} and _{name} have different lengths ({} vs {})",
                        vals.len(),
                        unds.len()
                    ),
                    &ppath,
                    kpos,
                );
            }
            let n = vals.len().max(unds.len());
            for i in 0..n {
                let v = vals.get(i).copied().flatten();
                let u = unds.get(i).copied().flatten();
                let index = if repeating { Some(i) } else { None };
                if v.is_none() && u.is_none() {
                    self.err("json-null", "Null values are only allowed in an array alongside a matching value in the parallel array".into(), &ppath, kpos);
                    continue;
                }
                let pos = v.map(|x| x.pos).or(u.map(|x| x.pos)).unwrap_or(kpos);
                let mut jp = JsonPrim::None;
                let mut value = None;
                let mut xhtml = None;
                if let Some(v) = v {
                    match &v.kind {
                        JsonKind::String(s) => {
                            jp = JsonPrim::String;
                            if type_code == "xhtml" {
                                xhtml = Some(s.clone());
                            }
                            value = Some(s.clone());
                        }
                        JsonKind::Number(s) => {
                            jp = JsonPrim::Number;
                            value = Some(s.clone());
                        }
                        JsonKind::Bool(b) => {
                            jp = JsonPrim::Bool;
                            value = Some(b.to_string());
                        }
                        JsonKind::Null => {}
                        _ => {
                            let mut p = self.path_of(Some(node), &name, index);
                            if is_choice {
                                p.push_str(&format!(".ofType({type_code})"));
                            }
                            self.err("json-primitive-object", format!("The property '{name}' is invalid (a primitive value is required, not a {})", json_kind_desc(v)), &p, v.pos);
                            continue;
                        }
                    }
                }
                let id = self.tree.add(Node {
                    name: name.clone(),
                    type_code: type_code.clone(),
                    kind: Kind::Primitive,
                    value,
                    children: vec![],
                    parent: Some(node),
                    index,
                    pos,
                    def: Some((sd.clone(), ci)),
                    src_name: src_name.to_string(),
                    json_prim: jp,
                    xhtml,
                    is_choice,
                });
                if let Some(u) = u {
                    if u.as_object().is_none() {
                        let p = self.tree.path(id);
                        self.err(
                            "json-underscore-object",
                            format!(
                                "The property _{name} must be an object, not a {}",
                                json_kind_desc(u)
                            ),
                            &p,
                            u.pos,
                        );
                    } else if let Some(psd) = self.ctx.type_def(&type_code) {
                        self.json_children(id, &psd, 0, u, &["value"]);
                        if u.get("value").is_some() {
                            let p = self.tree.path(id);
                            self.err(
                                "unknown-property",
                                "Unrecognized property 'value'".into(),
                                &p,
                                u.get("value").unwrap().pos,
                            );
                        }
                    }
                }
            }
            return;
        }

        if let Some(u) = und {
            let p = ppath.clone();
            self.err(
                "unknown-property",
                format!("Unrecognized property '_{name}'"),
                &p,
                u.pos,
            );
        }
        let Some(val) = val else { return };
        let items: Vec<&Json> = match &val.kind {
            JsonKind::Array(a) => {
                if !repeating {
                    self.err(
                        "json-array-not-allowed",
                        format!("This property must be an Object, not an array (at {name})"),
                        &ppath,
                        val.pos,
                    );
                }
                if a.is_empty() {
                    self.err("json-array-empty", "Array cannot be empty - the property should not be present if it has no values".into(), &ppath, val.pos);
                }
                a.iter().collect()
            }
            _ => {
                if repeating {
                    self.err(
                        "json-array-required",
                        format!(
                            "This property must be an Array, not a {}",
                            json_kind_desc(val)
                        ),
                        &ppath,
                        val.pos,
                    );
                }
                vec![val]
            }
        };
        let is_resource_holder = type_code == "Resource"
            || (self.ctx.is_resource_type(&type_code) && ed.content_reference.is_none());
        for (i, item) in items.into_iter().enumerate() {
            let index = if repeating { Some(i) } else { None };
            if item.as_object().is_none() {
                let p = self.path_of(Some(node), &name, index);
                self.err(
                    "json-object-required",
                    format!(
                        "This property must be an Object, not a {}",
                        json_kind_desc(item)
                    ),
                    &p,
                    item.pos,
                );
                continue;
            }
            if is_resource_holder {
                self.json_resource(item, Some(node), Some(&name), index);
                continue;
            }
            if item.as_object().map(|o| o.is_empty()).unwrap_or(false) {
                let p = self.path_of(Some(node), &name, index);
                self.err(
                    "json-empty-object",
                    "Object must have some content".into(),
                    &p,
                    item.pos,
                );
            }
            let Some((csd, cel)) = child_def_context(self.ctx, sd, ci, &type_code) else {
                let p = self.path_of(Some(node), &name, index);
                self.err(
                    "unknown-type",
                    format!("Unknown type '{type_code}'"),
                    &p,
                    item.pos,
                );
                continue;
            };
            let id = self.tree.add(Node {
                name: name.clone(),
                type_code: type_code.clone(),
                kind: Kind::Complex,
                value: None,
                children: vec![],
                parent: Some(node),
                index,
                pos: item.pos,
                def: Some((sd.clone(), ci)),
                src_name: src_name.to_string(),
                json_prim: JsonPrim::None,
                xhtml: None,
                is_choice,
            });
            self.json_children(id, &csd, cel, item, &[]);
        }
    }

    // ---------------------------------------------------------------- XML

    pub fn parse_xml_text(mut self, text: &str) -> (Option<Tree>, Vec<Issue>) {
        let opts = roxmltree::ParsingOptions {
            allow_dtd: false,
            ..Default::default()
        };
        let doc = match roxmltree::Document::parse_with_options(text, opts) {
            Ok(d) => d,
            Err(e) => {
                let p = e.pos();
                self.issues.push(issue(
                    Severity::Fatal,
                    "invalid",
                    "xml-syntax",
                    format!("Error parsing XML: {e}"),
                    "",
                    Pos {
                        line: p.row,
                        col: p.col,
                    },
                ));
                return (None, self.issues);
            }
        };
        self.line_starts = std::iter::once(0)
            .chain(text.match_indices('\n').map(|(i, _)| i + 1))
            .collect();
        let root = doc.root_element();
        if root.tag_name().namespace() != Some(FHIR_NS) {
            let pos = self.xpos(&doc, root);
            self.issues.push(issue(
                Severity::Fatal,
                "invalid",
                "xml-namespace",
                format!(
                    "This does not appear to be a FHIR resource (wrong namespace '{}')",
                    root.tag_name().namespace().unwrap_or("")
                ),
                "",
                pos,
            ));
            return (None, self.issues);
        }
        if self.xml_resource(&doc, root, None, None, None).is_none() {
            return (None, self.issues);
        }
        (Some(self.tree), self.issues)
    }

    fn xml_resource(
        &mut self,
        doc: &roxmltree::Document,
        el: roxmltree::Node,
        parent: Option<NodeId>,
        name: Option<&str>,
        index: Option<usize>,
    ) -> Option<NodeId> {
        let rt = el.tag_name().name().to_string();
        let here = self.path_of(parent, name.unwrap_or(&rt), index);
        let pos = self.xpos(doc, el);
        let sd = match self.ctx.type_def(&rt) {
            Some(sd) if sd.kind == "resource" || sd.kind == "logical" => sd,
            _ => {
                let sev = if parent.is_none() {
                    Severity::Fatal
                } else {
                    Severity::Error
                };
                self.issues.push(issue(
                    sev,
                    "structure",
                    "unknown-resource-type",
                    format!("Unknown resource type '{rt}'"),
                    &here,
                    pos,
                ));
                return None;
            }
        };
        let node = self.tree.add(Node {
            name: name.unwrap_or(&rt).to_string(),
            type_code: rt.clone(),
            kind: Kind::Resource,
            value: None,
            children: vec![],
            parent,
            index,
            pos,
            def: Some((sd.clone(), 0)),
            src_name: name.unwrap_or(&rt).to_string(),
            json_prim: JsonPrim::None,
            xhtml: None,
            is_choice: false,
        });
        self.xml_attrs_check(doc, el, node, &[]);
        self.xml_children(doc, el, node, &sd, 0);
        Some(node)
    }

    fn xml_attrs_check(
        &mut self,
        doc: &roxmltree::Document,
        el: roxmltree::Node,
        node: NodeId,
        allowed: &[&str],
    ) {
        for a in el.attributes() {
            let n = a.name();
            if a.namespace() == Some("http://www.w3.org/2000/xmlns/") {
                continue;
            }
            if a.namespace() == Some("http://www.w3.org/2001/XMLSchema-instance") {
                let p = self.tree.path(node);
                self.err(
                    "xml-unknown-attribute",
                    format!(
                        "Undefined attribute '@xsi:{n}' on {} for type {}",
                        el.tag_name().name(),
                        self.tree.node(node).type_code
                    ),
                    &p,
                    self.xpos(doc, el),
                );
                continue;
            }
            if a.namespace().is_none() && allowed.contains(&n) {
                continue;
            }
            let p = self.tree.path(node);
            self.err(
                "xml-unknown-attribute",
                format!(
                    "Undefined attribute '@{n}' on {} for type {}",
                    el.tag_name().name(),
                    self.tree.node(node).type_code
                ),
                &p,
                self.xpos(doc, el),
            );
        }
    }

    fn xml_children(
        &mut self,
        doc: &roxmltree::Document,
        el: roxmltree::Node,
        node: NodeId,
        sd: &Arc<StructDef>,
        elem: usize,
    ) {
        // counts per child-def for indexes; order checking
        let kids: Vec<usize> = sd.children_of(elem).map(|k| k.to_vec()).unwrap_or_default();
        let mut last_order: usize = 0;
        let mut counts: std::collections::HashMap<usize, usize> = std::collections::HashMap::new();
        // first pass to know totals for repeating index
        for c in el.children() {
            if c.is_text() {
                let txt = c.text().unwrap_or("").trim();
                if !txt.is_empty() {
                    let p = self.tree.path(node);
                    self.err(
                        "xml-text",
                        format!("Text should not be present ('{txt}')"),
                        &p,
                        self.xpos(doc, el),
                    );
                }
                continue;
            }
            if c.is_comment() || c.is_pi() {
                continue;
            }
            if !c.is_element() {
                continue;
            }
            let cname = c.tag_name().name();
            let is_div = c.tag_name().namespace() == Some(XHTML_NS) && cname == "div";
            if c.tag_name().namespace() != Some(FHIR_NS) && !is_div {
                let p = self.tree.path(node);
                self.err(
                    "xml-namespace",
                    format!(
                        "Element '{cname}' is in the wrong namespace '{}'",
                        c.tag_name().namespace().unwrap_or("")
                    ),
                    &p,
                    self.xpos(doc, c),
                );
                continue;
            }
            let prim_value = self.tree.node(node).kind == Kind::Primitive && cname == "value";
            let Some((ci, choice_type)) = sd.match_child(elem, cname).filter(|_| !prim_value)
            else {
                let p = self.tree.path(node);
                self.err(
                    "unknown-property",
                    format!("Undefined element '{cname}'"),
                    &p,
                    self.xpos(doc, c),
                );
                continue;
            };
            let order = kids.iter().position(|&k| k == ci).unwrap_or(0);
            if order < last_order {
                let p = self.tree.path(node);
                let prof = sd.url.clone();
                self.err(
                    "xml-order",
                    format!("As specified by profile {prof}, Element '{cname}' is out of order"),
                    &p,
                    self.xpos(doc, c),
                );
            }
            last_order = order;
            let cnt = counts.entry(ci).or_insert(0);
            let i = *cnt;
            *cnt += 1;
            self.xml_element(doc, c, node, sd, ci, cname, choice_type, i);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn xml_element(
        &mut self,
        doc: &roxmltree::Document,
        c: roxmltree::Node,
        node: NodeId,
        sd: &Arc<StructDef>,
        ci: usize,
        src_name: &str,
        choice_type: Option<String>,
        i: usize,
    ) {
        let ed = &sd.elements[ci];
        let name = ed.base_name().to_string();
        let is_choice = ed.is_choice();
        let type_code = match &choice_type {
            Some(t) => t.clone(),
            None => {
                if ed.content_reference.is_some() || !ed.children.is_empty() {
                    ed.single_type().unwrap_or("BackboneElement").to_string()
                } else {
                    ed.single_type().map(String::from).unwrap_or_else(|| {
                        ed.types
                            .first()
                            .map(|t| t.code.clone())
                            .unwrap_or_else(|| "BackboneElement".into())
                    })
                }
            }
        };
        let repeating = ed.is_repeating();
        let index = if repeating { Some(i) } else { None };
        if !repeating && i > 0 {
            let p = self.path_of(Some(node), &name, None);
            self.err(
                "xml-repeat",
                format!("Element {name} can only occur once"),
                &p,
                self.xpos(doc, c),
            );
        }
        let pos = self.xpos(doc, c);
        if is_primitive(&type_code) {
            let mut xhtml = None;
            let mut value = c.attribute("value").map(String::from);
            if type_code == "xhtml" {
                // the div element itself is in the xhtml namespace; handled by caller via match_child on "div"
                let range = c.range();
                xhtml = Some(doc.input_text()[range].to_string());
                value = xhtml.clone();
            }
            let id = self.tree.add(Node {
                name: name.clone(),
                type_code: type_code.clone(),
                kind: Kind::Primitive,
                value,
                children: vec![],
                parent: Some(node),
                index,
                pos,
                def: Some((sd.clone(), ci)),
                src_name: src_name.to_string(),
                json_prim: JsonPrim::None,
                xhtml,
                is_choice,
            });
            if type_code == "xhtml" {
                return;
            }
            if let Some(idv) = c.attribute("id") {
                let psd = self.ctx.type_def("string");
                self.tree.add(Node {
                    name: "id".into(),
                    type_code: "string".into(),
                    kind: Kind::Primitive,
                    value: Some(idv.to_string()),
                    children: vec![],
                    parent: Some(id),
                    index: None,
                    pos,
                    def: psd.map(|s| {
                        let ix = s.find_by_path(&format!("{}.id", s.type_)).unwrap_or(0);
                        (s, ix)
                    }),
                    src_name: "id".into(),
                    json_prim: JsonPrim::String,
                    xhtml: None,
                    is_choice: false,
                });
            }
            self.xml_attrs_check(doc, c, id, &["value", "id"]);
            if let Some(psd) = self.ctx.type_def(&type_code) {
                self.xml_children(doc, c, id, &psd, 0);
            }
            return;
        }
        let is_resource_holder = type_code == "Resource"
            || (self.ctx.is_resource_type(&type_code) && ed.content_reference.is_none());
        if is_resource_holder {
            let inner: Vec<_> = c.children().filter(|x| x.is_element()).collect();
            if inner.len() != 1 {
                let p = self.path_of(Some(node), &name, index);
                self.err(
                    "xml-resource-holder",
                    format!("Element {name} must contain exactly one resource"),
                    &p,
                    pos,
                );
                return;
            }
            self.xml_resource(doc, inner[0], Some(node), Some(&name), index);
            return;
        }
        let Some((csd, cel)) = child_def_context(self.ctx, sd, ci, &type_code) else {
            let p = self.path_of(Some(node), &name, index);
            self.err(
                "unknown-type",
                format!("Unknown type '{type_code}'"),
                &p,
                pos,
            );
            return;
        };
        let id = self.tree.add(Node {
            name: name.clone(),
            type_code: type_code.clone(),
            kind: Kind::Complex,
            value: None,
            children: vec![],
            parent: Some(node),
            index,
            pos,
            def: Some((sd.clone(), ci)),
            src_name: src_name.to_string(),
            json_prim: JsonPrim::None,
            xhtml: None,
            is_choice,
        });
        // id attribute and url attribute (Extension.url)
        let mut allowed = vec!["id"];
        if let Some(idv) = c.attribute("id") {
            self.add_attr_child(id, &csd, cel, "id", idv, pos);
        }
        if type_code == "Extension"
            || csd.match_child(cel, "url").is_some() && csd.type_ == "Extension"
        {
            allowed.push("url");
            if let Some(u) = c.attribute("url") {
                self.add_attr_child(id, &csd, cel, "url", u, pos);
            }
        }
        self.xml_attrs_check(doc, c, id, &allowed);
        // Narrative.div is in the xhtml namespace
        self.xml_children(doc, c, id, &csd, cel);
    }

    fn add_attr_child(
        &mut self,
        parent: NodeId,
        sd: &Arc<StructDef>,
        elem: usize,
        name: &str,
        value: &str,
        pos: Pos,
    ) {
        let (ci, tc) = match sd.match_child(elem, name) {
            Some((ci, _)) => (
                Some(ci),
                sd.elements[ci]
                    .single_type()
                    .unwrap_or("string")
                    .to_string(),
            ),
            None => (None, "string".to_string()),
        };
        self.tree.add(Node {
            name: name.into(),
            type_code: tc,
            kind: Kind::Primitive,
            value: Some(value.to_string()),
            children: vec![],
            parent: Some(parent),
            index: None,
            pos,
            def: ci.map(|c| (sd.clone(), c)),
            src_name: name.into(),
            json_prim: JsonPrim::String,
            xhtml: None,
            is_choice: false,
        });
    }
}

fn xpos_at(line_starts: &[usize], text: &str, off: usize) -> Pos {
    let line = match line_starts.binary_search(&off) {
        Ok(i) => i,
        Err(i) => i - 1,
    };
    let col = text[line_starts[line]..off].chars().count() + 1;
    Pos {
        line: line as u32 + 1,
        col: col as u32,
    }
}

fn json_kind_desc(j: &Json) -> &'static str {
    match j.kind {
        JsonKind::Null => "null",
        JsonKind::Bool(_) => "boolean",
        JsonKind::Number(_) => "number",
        JsonKind::String(_) => "string",
        JsonKind::Array(_) => "array",
        JsonKind::Object(_) => "object",
    }
}

/// Detect the format of a document by its first non-space character.
pub fn sniff_format(text: &str) -> Format {
    let t = text.trim_start_matches('\u{feff}').trim_start();
    if t.starts_with('<') {
        Format::Xml
    } else {
        Format::Json
    }
}

/// Parse a document (JSON or XML) into a tree.
pub fn parse(ctx: &Context, text: &str, opts: &ParseOptions) -> (Option<Tree>, Vec<Issue>) {
    match sniff_format(text) {
        Format::Xml => Parser::new(ctx, Format::Xml).parse_xml_text(text),
        Format::Json => Parser::new(ctx, Format::Json).parse_json_text(text, opts),
    }
}

pub fn parse_json_value(ctx: &Context, j: &Json) -> (Option<Tree>, Vec<Issue>) {
    Parser::new(ctx, Format::Json).parse_json_value(j)
}

#[allow(dead_code)]
fn _unused(_: &str) -> String {
    lower_first("")
}
