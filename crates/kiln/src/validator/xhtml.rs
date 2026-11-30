//! Narrative XHTML checks: well-formedness, namespace, the allowed element and
//! attribute subset, non-empty content, and internal hyperlinks.

use super::VCtx;
use crate::model::NodeId;

const ELEMENTS: &[&str] = &[
    "a",
    "abbr",
    "acronym",
    "address",
    "b",
    "bdi",
    "bdo",
    "big",
    "blockquote",
    "br",
    "caption",
    "cite",
    "code",
    "col",
    "colgroup",
    "dd",
    "del",
    "dfn",
    "div",
    "dl",
    "dt",
    "em",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "hr",
    "i",
    "img",
    "ins",
    "kbd",
    "li",
    "ol",
    "p",
    "pre",
    "q",
    "rp",
    "rt",
    "ruby",
    "s",
    "samp",
    "small",
    "span",
    "strong",
    "sub",
    "sup",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "tr",
    "tt",
    "u",
    "ul",
    "var",
    "strike",
    "center",
    "font",
    "wbr",
    "figure",
    "figcaption",
    "section",
    "header",
    "footer",
    "article",
    "aside",
    "nav",
    "main",
    "mark",
    "time",
    "details",
    "summary",
    "label",
];

const ATTRS: &[&str] = &[
    "title",
    "style",
    "class",
    "id",
    "lang",
    "dir",
    "accesskey",
    "tabindex",
    "href",
    "name",
    "xmlns",
    "src",
    "alt",
    "span",
    "colspan",
    "rowspan",
    "align",
    "valign",
    "width",
    "height",
    "border",
    "cellpadding",
    "cellspacing",
    "summary",
    "cite",
    "datetime",
    "abbr",
    "axis",
    "headers",
    "scope",
    "char",
    "charoff",
    "frame",
    "rules",
    "start",
    "type",
    "value",
    "compact",
    "noshade",
    "size",
    "nowrap",
    "bgcolor",
    "color",
    "face",
    "hspace",
    "vspace",
    "clear",
    "longdesc",
    "hreflang",
    "rel",
    "rev",
    "shape",
    "coords",
    "target",
    "reversed",
    "open",
    "for",
    "role",
    "translate",
    "hidden",
];

fn parse(text: &str) -> Result<roxmltree::Document<'_>, String> {
    let opts = roxmltree::ParsingOptions {
        allow_dtd: false,
        ..Default::default()
    };
    roxmltree::Document::parse_with_options(text, opts).map_err(|e| e.to_string())
}

pub(crate) fn check(v: &mut VCtx, node: NodeId, text: &str) {
    let owned;
    let src = if v.tree.format == crate::model::Format::Xml && !text.contains("xmlns") {
        owned = text.replacen("<div", "<div xmlns=\"http://www.w3.org/1999/xhtml\"", 1);
        owned.as_str()
    } else {
        text
    };
    let doc = match parse(src) {
        Ok(d) => d,
        Err(e) => {
            v.error(
                node,
                "invalid",
                "xhtml-malformed",
                format!("The XHTML is not well formed: {e}"),
            );
            return;
        }
    };
    let root = doc.root_element();
    if root.tag_name().name() != "div" {
        v.error(
            node,
            "invalid",
            "xhtml-root",
            format!(
                "Wrong name on the XHTML ('{}') - must start with div",
                root.tag_name().name()
            ),
        );
        return;
    }
    if root.tag_name().namespace() != Some("http://www.w3.org/1999/xhtml") {
        v.error(
            node,
            "invalid",
            "xhtml-namespace",
            format!(
                "Wrong namespace on the XHTML ('{}', should be 'http://www.w3.org/1999/xhtml')",
                root.tag_name().namespace().unwrap_or("")
            ),
        );
        return;
    }
    let mut ids: Vec<String> = Vec::new();
    let mut illegal = false;
    for n in doc.descendants().filter(|n| n.is_element()) {
        let name = n.tag_name().name();
        if !ELEMENTS.contains(&name) {
            illegal = true;
            v.error(
                node,
                "invalid",
                "xhtml-element",
                format!("Invalid element name in the XHTML ('{name}')"),
            );
        }
        for a in n.attributes() {
            let an = a.name();
            if a.namespace() == Some("http://www.w3.org/XML/1998/namespace") {
                continue;
            }
            if !ATTRS.contains(&an) {
                illegal = true;
                v.error(
                    node,
                    "invalid",
                    "xhtml-attribute",
                    format!("Invalid attribute name in the XHTML ('{an}' on '{name}')"),
                );
            }
            if (an == "href" || an == "src")
                && a.value()
                    .trim_start()
                    .to_lowercase()
                    .starts_with("javascript:")
            {
                v.error(
                    node,
                    "invalid",
                    "xhtml-script",
                    "Javascript URLs are not allowed in the XHTML".into(),
                );
            }
        }
        if let Some(id) = n.attribute("id").or(n.attribute("name")) {
            ids.push(id.to_string());
        }
    }
    if illegal {
        v.error(
            node,
            "invariant",
            "invariant",
            "Constraint failed: txt-1: 'The narrative SHALL contain only the basic html formatting elements and attributes described in chapters 7-11 (except section 4 of chapter 9) and 15 of the HTML 4.0 standard, <a> elements (either name or href), images and internally contained style attributes' (defined in http://hl7.org/fhir/StructureDefinition/Narrative)".into(),
        );
    }
    let text_content: String = doc
        .descendants()
        .filter(|n| n.is_text())
        .map(|n| n.text().unwrap_or(""))
        .collect();
    let has_img = doc
        .descendants()
        .any(|n| n.is_element() && n.tag_name().name() == "img");
    if text_content.trim().is_empty() && !has_img {
        v.error(
            node,
            "invalid",
            "xhtml-empty",
            "The narrative SHALL have some non-whitespace content".into(),
        );
    }
    // hyperlinks
    let res = v.tree.resource_of(node);
    let contained: Vec<String> = v
        .tree
        .children_named(res, "contained")
        .filter_map(|c| v.tree.child_value(c, "id").map(String::from))
        .collect();
    for a in doc
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name() == "a")
    {
        let Some(href) = a.attribute("href") else {
            continue;
        };
        let href = href.trim();
        if let Some(frag) = href.strip_prefix('#') {
            if frag.is_empty() {
                continue;
            }
            let target = frag.split('/').next().unwrap_or(frag);
            if !ids.iter().any(|i| i == frag || i == target)
                && !contained.iter().any(|c| c == target)
            {
                let text: String = a
                    .descendants()
                    .filter(|n| n.is_text())
                    .map(|n| n.text().unwrap_or(""))
                    .collect();
                v.error(
                    node,
                    "invalid",
                    "xhtml-link",
                    format!(
                        "Hyperlink '{href}' at '{}' for '{}' does not resolve",
                        elem_path(a),
                        text.trim()
                    ),
                );
            }
        } else if let Some((scheme, _)) = href.split_once(':') {
            let s = scheme.to_lowercase();
            if !s.contains('/')
                && !matches!(
                    s.as_str(),
                    "http" | "https" | "mailto" | "tel" | "ftp" | "data" | "sms" | "fax"
                )
                && s.chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '-' || c == '.')
            {
                let text: String = a
                    .descendants()
                    .filter(|n| n.is_text())
                    .map(|n| n.text().unwrap_or(""))
                    .collect();
                v.error(node, "invalid", "xhtml-link-scheme", format!("Hyperlink scheme '{scheme}' in '{href}' at '{}' for '{}' is not a valid hyperlinkable scheme", elem_path(a), text.trim()));
            }
        }
    }
}

fn elem_path(n: roxmltree::Node) -> String {
    let mut parts: Vec<&str> = n
        .ancestors()
        .filter(|a| a.is_element())
        .map(|a| a.tag_name().name())
        .collect();
    parts.reverse();
    parts.join("/")
}
