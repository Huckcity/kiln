//! Serialise an instance [`Tree`] as canonical FHIR JSON or FHIR XML.

use crate::json::{Json, JsonKind, Pos};
use crate::model::{Kind, NodeId, Tree};
use crate::structure::upper_first;

fn group_children(tree: &Tree, id: NodeId) -> Vec<(String, Vec<NodeId>)> {
    let mut groups: Vec<(String, Vec<NodeId>)> = Vec::new();
    for &c in &tree.node(id).children {
        let n = tree.node(c);
        let key = json_name(tree, c);
        let _ = n;
        if let Some(g) = groups.iter_mut().find(|(k, _)| *k == key) {
            g.1.push(c);
        } else {
            groups.push((key, vec![c]));
        }
    }
    groups
}

fn json_name(tree: &Tree, c: NodeId) -> String {
    let n = tree.node(c);
    if n.is_choice {
        format!(
            "{}{}",
            n.name,
            upper_first(n.type_code.rsplit('/').next().unwrap_or(&n.type_code))
        )
    } else {
        n.name.clone()
    }
}

fn is_repeating(tree: &Tree, c: NodeId) -> bool {
    let n = tree.node(c);
    if n.index.is_some() {
        return true;
    }
    if n.kind == Kind::Resource {
        return false;
    }
    n.def
        .as_ref()
        .map(|(sd, i)| sd.elements[*i].is_repeating())
        .unwrap_or(false)
}

fn prim_json(type_code: &str, v: &str) -> Json {
    let kind = match type_code {
        "boolean" => match v {
            "true" => JsonKind::Bool(true),
            "false" => JsonKind::Bool(false),
            _ => JsonKind::String(v.to_string()),
        },
        "integer" | "decimal" | "unsignedInt" | "positiveInt" => {
            if crate::json::parse(v)
                .map(|j| matches!(j.kind, JsonKind::Number(_)))
                .unwrap_or(false)
            {
                JsonKind::Number(v.to_string())
            } else {
                JsonKind::String(v.to_string())
            }
        }
        _ => JsonKind::String(v.to_string()),
    };
    Json {
        kind,
        pos: Pos::default(),
    }
}

pub fn to_json(tree: &Tree) -> Json {
    node_json(tree, tree.root())
}

fn node_json(tree: &Tree, id: NodeId) -> Json {
    let n = tree.node(id);
    let mut props: Vec<(String, Pos, Json)> = Vec::new();
    if n.kind == Kind::Resource {
        props.push((
            "resourceType".into(),
            Pos::default(),
            Json::new(JsonKind::String(n.type_code.clone())),
        ));
    }
    for (key, ids) in group_children(tree, id) {
        let first = tree.node(ids[0]);
        let rep = is_repeating(tree, ids[0]);
        if first.kind == Kind::Primitive {
            let vals: Vec<Json> = ids
                .iter()
                .map(|&c| {
                    tree.node(c)
                        .value
                        .as_deref()
                        .map(|v| prim_json(&tree.node(c).type_code, v))
                        .unwrap_or(Json::new(JsonKind::Null))
                })
                .collect();
            let unds: Vec<Json> = ids
                .iter()
                .map(|&c| {
                    if tree.node(c).children.is_empty() {
                        Json::new(JsonKind::Null)
                    } else {
                        node_json(tree, c)
                    }
                })
                .collect();
            let any_val = ids.iter().any(|&c| tree.node(c).value.is_some());
            let any_und = ids.iter().any(|&c| !tree.node(c).children.is_empty());
            if any_val {
                props.push((
                    key.clone(),
                    Pos::default(),
                    if rep {
                        Json::new(JsonKind::Array(vals))
                    } else {
                        vals.into_iter().next().unwrap()
                    },
                ));
            }
            if any_und {
                props.push((
                    format!("_{key}"),
                    Pos::default(),
                    if rep {
                        Json::new(JsonKind::Array(unds))
                    } else {
                        unds.into_iter().next().unwrap()
                    },
                ));
            }
        } else {
            let items: Vec<Json> = ids.iter().map(|&c| node_json(tree, c)).collect();
            props.push((
                key,
                Pos::default(),
                if rep {
                    Json::new(JsonKind::Array(items))
                } else {
                    items.into_iter().next().unwrap()
                },
            ));
        }
    }
    Json::new(JsonKind::Object(props))
}

fn xml_escape(s: &str, attr: bool) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' if attr => o.push_str("&quot;"),
            '\n' if attr => o.push_str("&#10;"),
            '\r' if attr => o.push_str("&#13;"),
            '\t' if attr => o.push_str("&#9;"),
            c => o.push(c),
        }
    }
    o
}

pub fn to_xml(tree: &Tree) -> String {
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n");
    xml_resource(tree, tree.root(), &mut out, 0, true);
    out
}

fn indent(out: &mut String, d: usize) {
    for _ in 0..d {
        out.push_str("  ");
    }
}

fn xml_resource(tree: &Tree, id: NodeId, out: &mut String, d: usize, root: bool) {
    let n = tree.node(id);
    indent(out, d);
    out.push('<');
    out.push_str(&n.type_code);
    if root {
        out.push_str(" xmlns=\"http://hl7.org/fhir\"");
    }
    out.push_str(">\n");
    xml_body(tree, id, out, d + 1);
    indent(out, d);
    out.push_str(&format!("</{}>\n", n.type_code));
}

fn xml_body(tree: &Tree, id: NodeId, out: &mut String, d: usize) {
    for &c in &tree.node(id).children {
        xml_single(tree, c, out, d);
    }
}

fn xml_single(tree: &Tree, c: NodeId, out: &mut String, d: usize) {
    let cn = tree.node(c);
    let name = json_name(tree, c);
    if cn.kind == Kind::Resource {
        indent(out, d);
        out.push_str(&format!("<{name}>\n"));
        xml_resource(tree, c, out, d + 1, false);
        indent(out, d);
        out.push_str(&format!("</{name}>\n"));
        return;
    }
    if cn.type_code == "xhtml" {
        if let Some(x) = &cn.xhtml {
            indent(out, d);
            let mut x = x.clone();
            if !x.contains("xmlns") {
                x = x.replacen("<div", "<div xmlns=\"http://www.w3.org/1999/xhtml\"", 1);
            }
            out.push_str(&x);
            out.push('\n');
        }
        return;
    }
    let mut attrs = String::new();
    let mut kids = Vec::new();
    for &g in &cn.children {
        let gn = tree.node(g);
        if gn.kind == Kind::Primitive
            && (gn.name == "id" || (gn.name == "url" && cn.type_code == "Extension"))
            && gn.children.is_empty()
        {
            attrs.push_str(&format!(
                " {}=\"{}\"",
                gn.name,
                xml_escape(gn.value.as_deref().unwrap_or(""), true)
            ));
        } else {
            kids.push(g);
        }
    }
    if cn.kind == Kind::Primitive {
        if let Some(v) = &cn.value {
            attrs = format!("{attrs} value=\"{}\"", xml_escape(v, true));
        }
    }
    indent(out, d);
    if kids.is_empty() {
        out.push_str(&format!("<{name}{attrs}/>\n"));
    } else {
        out.push_str(&format!("<{name}{attrs}>\n"));
        for &g in &kids {
            xml_single(tree, g, out, d + 1);
        }
        indent(out, d);
        out.push_str(&format!("</{name}>\n"));
    }
}
