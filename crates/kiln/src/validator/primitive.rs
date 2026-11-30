//! Primitive value checks: lexical form, JSON type, ranges, calendar validity,
//! lengths and the per-element limits (maxLength, minValue, maxValue).

use super::VCtx;
use crate::fhirpath::value::{days_in_month, parse_decimal, DT};
use crate::model::{Format, JsonPrim, NodeId};
use crate::structure::ElemDef;
use regex::Regex;
use std::collections::HashMap;
use std::sync::OnceLock;

fn regexes() -> &'static HashMap<&'static str, Regex> {
    static R: OnceLock<HashMap<&'static str, Regex>> = OnceLock::new();
    R.get_or_init(|| {
        let year = r"([0-9]([0-9]([0-9][1-9]|[1-9]0)|[1-9]00)|[1-9]000)";
        let tz = r"(Z|(\+|-)((0[0-9]|1[0-3]):[0-5][0-9]|14:00))";
        let pairs: Vec<(&str, String)> = vec![
            ("dateTime", format!(r"{year}(-(0[1-9]|1[0-2])(-(0[1-9]|[1-2][0-9]|3[0-1])(T([01][0-9]|2[0-3]):[0-5][0-9]:([0-5][0-9]|60)(\.[0-9]+)?{tz})?)?)?")),
            ("date", format!(r"{year}(-(0[1-9]|1[0-2])(-(0[1-9]|[1-2][0-9]|3[0-1]))?)?")),
            ("instant", format!(r"{year}-(0[1-9]|1[0-2])-(0[1-9]|[1-2][0-9]|3[0-1])T([01][0-9]|2[0-3]):[0-5][0-9]:([0-5][0-9]|60)(\.[0-9]+)?{tz}")),
            ("time", r"([01][0-9]|2[0-3]):[0-5][0-9]:([0-5][0-9]|60)(\.[0-9]+)?".into()),
            ("id", r"[A-Za-z0-9\-\.]{1,64}".into()),
            ("oid", r"urn:oid:[0-2](\.(0|[1-9][0-9]*))+".into()),
            ("uuid", r"urn:uuid:[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}".into()),
            ("uuid-ci", r"(?i)urn:uuid:[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}".into()),
            ("code", r"[^\s]+( [^\s]+)*".into()),
            ("decimal", r"-?(0|[1-9][0-9]*)(\.[0-9]+)?([eE][+-]?[0-9]+)?".into()),
            ("integer", r"-?([0]|([1-9][0-9]*))".into()),
            ("integer64", r"-?([0]|([1-9][0-9]*))".into()),
            ("positiveInt", r"\+?[1-9][0-9]*".into()),
            ("unsignedInt", r"[0]|([1-9][0-9]*)".into()),
            ("boolean", r"true|false".into()),
        ];
        pairs.into_iter().map(|(k, v)| (k, Regex::new(&format!("^(?:{v})$")).unwrap())).collect()
    })
}

fn expected_json(tc: &str) -> JsonPrim {
    match tc {
        "boolean" => JsonPrim::Bool,
        "integer" | "decimal" | "unsignedInt" | "positiveInt" => JsonPrim::Number,
        _ => JsonPrim::String,
    }
}

pub(crate) fn check(v: &mut VCtx, node: NodeId) {
    let n = v.tree.node(node).clone();
    let tc = n.type_code.as_str();
    let Some(val) = n.value.clone() else {
        // no value: must have extensions (ele-1 covers it, but report natively for clarity)
        if n.children.is_empty() {
            v.error(
                node,
                "invalid",
                "primitive-empty",
                "Primitive types must have a value or must have child extensions".into(),
            );
        }
        return;
    };
    if v.tree.format == Format::Json && n.json_prim != JsonPrim::None {
        let want = expected_json(tc);
        if want != n.json_prim {
            let w = match want {
                JsonPrim::Bool => "boolean",
                JsonPrim::Number => "number",
                _ => "string",
            };
            v.error(
                node,
                "invalid",
                "json-type",
                format!("Error parsing JSON: the primitive value must be a {w}"),
            );
            return;
        }
    }
    if val.is_empty() {
        v.error(
            node,
            "invalid",
            "primitive-empty-value",
            "@value cannot be empty".into(),
        );
        return;
    }
    if tc != "xhtml" && val.trim().is_empty() {
        v.error(
            node,
            "invalid",
            "primitive-whitespace",
            "Primitive values must not be only whitespace".into(),
        );
        return;
    }
    if let Some(re) = regexes().get(tc) {
        if !re.is_match(&val) {
            let msg = match tc {
                "dateTime" | "date" | "instant" | "time" => {
                    if tc == "dateTime"
                        && val.contains('T')
                        && !val.ends_with('Z')
                        && !has_tz(&val)
                        && regexes()["dateTime"].is_match(&format!("{val}Z"))
                    {
                        "if a date has a time, it must have a timezone".to_string()
                    } else {
                        format!("Not a valid {} ('{}')", tc_desc(tc), val)
                    }
                }
                "id" => format!("Invalid Resource id: Invalid Characters ('{val}')"),
                "code" => format!("The code '{val}' is not valid (whitespace rules)"),
                "boolean" => format!("The value '{val}' is not a legal boolean value"),
                _ => format!("The value '{val}' is not a valid {tc}"),
            };
            v.error(node, "invalid", "primitive-format", msg);
            return;
        }
    }
    match tc {
        "integer" | "unsignedInt" | "positiveInt" => {
            match val.trim_start_matches('+').parse::<i64>() {
                Ok(i) if i >= i32::MIN as i64 && i <= i32::MAX as i64 => {
                    if tc == "unsignedInt" && i < 0 || tc == "positiveInt" && i < 1 {
                        v.error(
                            node,
                            "invalid",
                            "primitive-range",
                            format!("The value '{val}' is outside the range of a {tc}"),
                        );
                    }
                }
                _ => v.error(
                    node,
                    "invalid",
                    "primitive-range",
                    format!("The value '{val}' is outside the range of reasonable integers"),
                ),
            }
            if tc == "positiveInt" && val.starts_with('+') {
                v.error(
                    node,
                    "invalid",
                    "primitive-format",
                    format!("The value '{val}' is not a valid positiveInt"),
                );
            }
        }
        "integer64" => {
            if val.parse::<i64>().is_err() {
                v.error(
                    node,
                    "invalid",
                    "primitive-range",
                    format!("The value '{val}' is not a valid integer64"),
                );
            }
        }
        "decimal" => {
            if parse_decimal(&val).is_none() && !val.contains(['e', 'E']) && val.len() < 30 {
                v.error(
                    node,
                    "invalid",
                    "primitive-format",
                    format!("The value '{val}' is not a valid decimal"),
                );
            }
        }
        "date" | "dateTime" | "instant" => {
            let dt = if tc == "date" {
                DT::parse_date(&val)
            } else {
                DT::parse_datetime(&val)
            };
            match dt {
                None => {
                    // regex passed but calendar invalid (e.g. Feb 30)
                    v.error(
                        node,
                        "invalid",
                        "primitive-format",
                        format!("Not a valid {} ('{}')", tc_desc(tc), val),
                    );
                }
                Some(d) => {
                    if let (Some(m), Some(day)) = (d.month, d.day) {
                        if day > days_in_month(d.year, m) {
                            v.error(
                                node,
                                "invalid",
                                "primitive-format",
                                format!("Not a valid {} ('{}')", tc_desc(tc), val),
                            );
                        }
                    }
                }
            }
        }
        "uri" | "url" | "canonical" | "oid" | "uuid" => check_uri(v, node, tc, &val),
        "base64Binary" => {
            let compact: String = val.chars().filter(|c| !c.is_whitespace()).collect();
            if compact.len() != val.len() {
                v.warning(
                    node,
                    "invalid",
                    "base64-whitespace",
                    "Base64 encoded values SHOULD not contain any whitespace (per RFC 4648). Note that non-validating readers are encouraged to accept whitespace anyway".into(),
                );
            }
            use base64::Engine as _;
            if base64::engine::general_purpose::STANDARD
                .decode(compact.as_bytes())
                .is_err()
            {
                v.error(
                    node,
                    "invalid",
                    "base64-invalid",
                    "The value is not a valid Base64 value".into(),
                );
            }
        }
        "string" | "markdown" => {
            if val.chars().count() > 1024 * 1024 {
                v.error(
                    node,
                    "too-long",
                    "string-too-long",
                    "value is longer than permitted maximum length of 1 MB (1048576 bytes)".into(),
                );
            }
            if val
                .chars()
                .any(|c| (c as u32) < 32 && !matches!(c, '\r' | '\n' | '\t'))
            {
                v.error(node, "invalid", "string-control-chars", "The string value contains text that looks like embedded control characters, which are not allowed".into());
            }
        }
        "code" => {}
        "xhtml" => super::xhtml::check(v, node, &val),
        _ => {}
    }
}

fn has_tz(v: &str) -> bool {
    match v.split_once('T') {
        Some((_, t)) => t.contains('+') || t.contains('-') || t.ends_with('Z'),
        None => true,
    }
}

fn tc_desc(tc: &str) -> &'static str {
    match tc {
        "date" => "date",
        "instant" => "instant",
        "time" => "time",
        _ => "date/time",
    }
}

fn is_example_url(u: &str) -> bool {
    let rest = u
        .strip_prefix("http://")
        .or_else(|| u.strip_prefix("https://"))
        .unwrap_or("");
    let host = rest.split(['/', ':', '?', '#']).next().unwrap_or("");
    matches!(
        host,
        "example.org" | "www.example.org" | "acme.com" | "www.acme.com"
    )
}

fn check_uri(v: &mut VCtx, node: NodeId, tc: &str, val: &str) {
    if !v.v.opts.examples_mode
        && is_example_url(val)
        && !matches!(v.tree.node(node).name.as_str(), "url" | "fullUrl")
    {
        v.error(
            node,
            "invalid",
            "example-url",
            format!("Example URLs are not allowed in this context ({val})"),
        );
    }
    if tc == "canonical" && !val.starts_with('#') && !val.contains(':') && !val.is_empty() {
        v.error(
            node,
            "invalid",
            "canonical-relative",
            format!(
                "Canonical URLs must be absolute URLs if they are not fragment references ({val})"
            ),
        );
    }
    if val.chars().any(|c| c.is_whitespace()) {
        v.error(
            node,
            "invalid",
            "uri-whitespace",
            format!("URI values cannot have whitespace('{val}')"),
        );
        return;
    }
    if tc == "url" && !val.contains(':') && !val.starts_with('#') && !val.starts_with('/') {
        // relative urls are allowed in some contexts; leave to the binding checks
    }
    if val.starts_with("urn:oid:") && tc != "oid" {
        let re = &regexes()["oid"];
        if !re.is_match(val) {
            v.error(
                node,
                "invalid",
                "uri-oid",
                format!(
                    "URI values cannot start with urn:oid: unless they are valid OIDs ('{val}')"
                ),
            );
        }
    }
    if val.starts_with("urn:uuid:") && tc != "uuid" {
        let re = &regexes()["uuid-ci"];
        if !re.is_match(val) {
            v.error(
                node,
                "invalid",
                "uri-uuid",
                format!(
                    "URI values cannot start with urn:uuid: unless they are valid UUIDs ('{val}')"
                ),
            );
        }
    }
}

/// maxLength / minValue / maxValue declared on the element definition.
pub(crate) fn check_def_limits(v: &mut VCtx, node: NodeId, ed: &ElemDef) {
    let must_have = crate::structure::ext_values(
        &ed.raw,
        "http://hl7.org/fhir/StructureDefinition/elementdefinition-mustHaveValue",
    )
    .iter()
    .any(|x| x.get("valueBoolean").and_then(|b| b.as_bool()) == Some(true));
    if must_have && v.tree.node(node).value.is_none() && v.once(node, format!("musthave|{}", ed.id))
    {
        v.error(
            node,
            "required",
            "must-have-value",
            format!(
                "The element definition ``{}`` requires that a value be present in this element",
                ed.path
            ),
        );
    }
    let Some(val) = v.tree.node(node).value.clone() else {
        return;
    };
    if let Some(ml) = ed.max_length {
        if ml > 0 && val.chars().count() > ml && v.once(node, format!("maxlen|{}", ed.id)) {
            v.error(
                node,
                "too-long",
                "max-length",
                format!("value is longer than permitted maximum length of {ml}"),
            );
        }
    }
    let tc = v.tree.node(node).type_code.clone();
    for (bound, is_min) in [(&ed.min_value, true), (&ed.max_value, false)] {
        let Some((_, bj)) = bound else { continue };
        let Some(b) = super::json_prim_text(bj) else {
            continue;
        };
        let ord = match tc.as_str() {
            "integer" | "decimal" | "unsignedInt" | "positiveInt" | "integer64" => {
                match (parse_decimal(&val), parse_decimal(&b)) {
                    (Some(x), Some(y)) => Some(x.cmp(&y)),
                    _ => None,
                }
            }
            "date" | "dateTime" | "instant" => {
                match (DT::parse_datetime(&val), DT::parse_datetime(&b)) {
                    (Some(x), Some(y)) => x.compare(&y),
                    _ => None,
                }
            }
            "time" => match (DT::parse_time(&val), DT::parse_time(&b)) {
                (Some(x), Some(y)) => x.compare(&y),
                _ => None,
            },
            _ => None,
        };
        if let Some(o) = ord {
            if is_min && o == std::cmp::Ordering::Less && v.once(node, format!("minval|{}", ed.id))
            {
                v.error(
                    node,
                    "invalid",
                    "min-value",
                    format!("value is less than permitted minimum value of {b}"),
                );
            }
            if !is_min
                && o == std::cmp::Ordering::Greater
                && v.once(node, format!("maxval|{}", ed.id))
            {
                v.error(
                    node,
                    "invalid",
                    "max-value",
                    format!("value is greater than permitted maximum value of {b}"),
                );
            }
        }
    }
}

/// minValueQuantity / maxValueQuantity on a Quantity element, compared after UCUM conversion.
pub(crate) fn check_quantity_limits(v: &mut VCtx, node: NodeId, ed: &ElemDef) {
    let t = v.tree.clone();
    let Some(value) = t.child_value(node, "value").and_then(parse_decimal) else {
        return;
    };
    let code = t.child_value(node, "code").map(String::from);
    for (bound, is_min) in [(&ed.min_value, true), (&ed.max_value, false)] {
        let Some((ty, bj)) = bound else { continue };
        if ty != "Quantity" {
            continue;
        }
        let Some(bv) = bj
            .get("value")
            .and_then(super::json_prim_text)
            .and_then(|s| parse_decimal(&s))
        else {
            continue;
        };
        let bcode = bj.str_at("code").map(String::from);
        let (a, b, converted) = match (&code, &bcode) {
            (Some(c1), Some(c2)) if c1 != c2 => {
                match (crate::ucum::canonical(c1), crate::ucum::canonical(c2)) {
                    (Some((k1, f1)), Some((k2, f2))) if k1 == k2 => (value * f1, bv * f2, true),
                    _ => continue,
                }
            }
            _ => (value, bv, false),
        };
        let shown = format!(
            "{} {}",
            t.child_value(node, "value").unwrap_or(""),
            code.clone().unwrap_or_default()
        );
        let bshown = format!(
            "{} {}",
            super::json_prim_text(bj.get("value").unwrap()).unwrap_or_default(),
            bcode.clone().unwrap_or_default()
        );
        let suffix = if converted {
            " after UCUM conversion"
        } else {
            ""
        };
        if is_min && a < b && v.once(node, format!("qmin|{}", ed.id)) {
            v.error(node, "invalid", "min-value", format!("The value in the instance ({shown}) is less than the specified minValue ({bshown}){suffix}"));
        }
        if !is_min && a > b && v.once(node, format!("qmax|{}", ed.id)) {
            v.error(node, "invalid", "max-value", format!("The value in the instance ({shown}) is greater than the specified maxValue ({bshown}){suffix}"));
        }
    }
}
