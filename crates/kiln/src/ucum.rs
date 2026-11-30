//! UCUM unit parsing, validation and canonicalisation (for Quantity checks and
//! FHIRPath quantity comparison). The unit table is derived from ucum-essence.xml.

use rust_decimal::prelude::*;
use rust_decimal::Decimal;
use std::collections::{BTreeMap, HashMap};
use std::sync::OnceLock;

struct UnitDef {
    metric: bool,
    value: Decimal,
    expr: String,
    special: String,
}

struct Table {
    prefixes: HashMap<String, Decimal>,
    bases: Vec<String>,
    units: HashMap<String, UnitDef>,
}

fn dec(s: &str) -> Decimal {
    Decimal::from_str(s)
        .ok()
        .or_else(|| Decimal::from_scientific(s).ok())
        .unwrap_or(Decimal::ONE)
}

fn table() -> &'static Table {
    static T: OnceLock<Table> = OnceLock::new();
    T.get_or_init(|| {
        let mut t = Table {
            prefixes: HashMap::new(),
            bases: Vec::new(),
            units: HashMap::new(),
        };
        for line in include_str!("../data/ucum.tsv").lines() {
            if line.starts_with('#') {
                continue;
            }
            let f: Vec<&str> = line.split('\t').collect();
            if f.len() < 6 {
                continue;
            }
            match f[0] {
                "P" => {
                    t.prefixes.insert(f[1].to_string(), dec(f[3]));
                }
                "B" => t.bases.push(f[1].to_string()),
                _ => {
                    t.units.insert(
                        f[1].to_string(),
                        UnitDef {
                            metric: f[2] == "1",
                            value: dec(f[3]),
                            expr: f[4].to_string(),
                            special: if f[5] == "0" {
                                String::new()
                            } else {
                                f[5].to_string()
                            },
                        },
                    );
                }
            }
        }
        t
    })
}

/// Canonical form: factor and base-unit exponents.
#[derive(Debug, Clone, PartialEq)]
pub struct Canon {
    pub factor: Decimal,
    pub dims: BTreeMap<String, i32>,
    pub special: bool,
}

impl Canon {
    fn one() -> Canon {
        Canon {
            factor: Decimal::ONE,
            dims: BTreeMap::new(),
            special: false,
        }
    }
    fn mul(mut self, o: &Canon, sign: i32) -> Option<Canon> {
        self.factor = if sign > 0 {
            self.factor.checked_mul(o.factor)?
        } else {
            self.factor.checked_div(o.factor)?
        };
        for (k, v) in &o.dims {
            *self.dims.entry(k.clone()).or_insert(0) += v * sign;
        }
        self.dims.retain(|_, v| *v != 0);
        self.special |= o.special;
        Some(self)
    }
    fn pow(mut self, e: i32) -> Option<Canon> {
        let base = self.factor;
        let mut f = Decimal::ONE;
        for _ in 0..e.unsigned_abs() {
            f = f.checked_mul(base)?;
        }
        self.factor = if e < 0 {
            Decimal::ONE.checked_div(f)?
        } else {
            f
        };
        for v in self.dims.values_mut() {
            *v *= e;
        }
        Some(self)
    }
    pub fn key(&self) -> String {
        self.dims
            .iter()
            .map(|(k, v)| {
                if *v == 1 {
                    k.clone()
                } else {
                    format!("{k}{v}")
                }
            })
            .collect::<Vec<_>>()
            .join(".")
    }
}

fn atom_canon(code: &str, depth: usize) -> Option<Canon> {
    let t = table();
    if depth > 30 {
        return None;
    }
    if t.bases.iter().any(|b| b == code) {
        let mut c = Canon::one();
        c.dims.insert(code.to_string(), 1);
        return Some(c);
    }
    let u = t.units.get(code)?;
    if u.special == "arbitrary" {
        let mut c = Canon::one();
        c.dims.insert(code.to_string(), 1);
        return Some(c);
    }
    let mut c = if u.expr.is_empty() || u.expr == "1" {
        Canon::one()
    } else {
        parse_term(&u.expr, depth + 1)?
    };
    if !u.special.is_empty() {
        c.special = true;
    }
    c.factor = c.factor.checked_mul(u.value)?;
    Some(c)
}

/// Resolve a simple unit (atom with optional prefix).
fn simple_unit(s: &str, depth: usize) -> Option<Canon> {
    let t = table();
    if t.units.contains_key(s) || t.bases.iter().any(|b| b == s) {
        return atom_canon(s, depth);
    }
    // prefix + metric atom (prefixes are 1 or 2 chars: "da")
    for plen in [2usize, 1] {
        if s.len() > plen && s.is_char_boundary(plen) {
            let (p, a) = s.split_at(plen);
            if let Some(pf) = t.prefixes.get(p) {
                let metric = t.bases.iter().any(|b| b == a)
                    || t.units.get(a).map(|u| u.metric).unwrap_or(false);
                if metric {
                    let mut c = atom_canon(a, depth)?;
                    c.factor = c.factor.checked_mul(*pf)?;
                    return Some(c);
                }
            }
        }
    }
    None
}

fn component(s: &str, depth: usize) -> Option<Canon> {
    let mut s = s;
    // strip annotation
    if let Some(i) = s.find('{') {
        if !s.ends_with('}') {
            return None;
        }
        let ann = &s[i..];
        if ann[1..ann.len() - 1].contains(['{', '}']) || !ann.is_ascii() {
            return None;
        }
        s = &s[..i];
        if s.is_empty() {
            return Some(Canon::one());
        }
    }
    if s.is_empty() {
        return None;
    }
    if s.starts_with('(') && s.ends_with(')') {
        return parse_term(&s[1..s.len() - 1], depth);
    }
    if s.bytes().all(|b| b.is_ascii_digit()) {
        let mut c = Canon::one();
        c.factor = Decimal::from_str(s).ok()?;
        return Some(c);
    }
    if let Some(c) = simple_unit(s, depth) {
        return Some(c);
    }
    // trailing exponent
    let bytes = s.as_bytes();
    let mut i = bytes.len();
    while i > 0 && bytes[i - 1].is_ascii_digit() {
        i -= 1;
    }
    if i == bytes.len() || i == 0 {
        return None;
    }
    let mut j = i;
    if j > 0 && (bytes[j - 1] == b'+' || bytes[j - 1] == b'-') {
        j -= 1;
    }
    if j == 0 {
        return None;
    }
    let e: i32 = s[j..].parse().ok()?;
    let base = &s[..j];
    if base.ends_with(']')
        || base
            .chars()
            .last()
            .map(|c| c.is_ascii_alphabetic() || c == '*' || c == '^' || c == '\'' || c == '%')
            .unwrap_or(false)
    {
        let c = simple_unit(base, depth)?;
        if c.special && e != 1 {
            return None;
        }
        return c.pow(e);
    }
    None
}

/// Split a term at top-level '.' and '/' operators.
fn parse_term(s: &str, depth: usize) -> Option<Canon> {
    if s.is_empty() {
        return None;
    }
    let mut result = Canon::one();
    let mut sign = 1;
    let mut cur = String::new();
    let mut paren = 0i32;
    let mut bracket = false;
    let mut brace = false;
    let chars: Vec<char> = s.chars().collect();
    let mut start = 0;
    if chars[0] == '/' {
        sign = -1;
        start = 1;
    }
    let mut parts: Vec<(i32, String)> = Vec::new();
    for &c in &chars[start..] {
        match c {
            '[' if !brace => bracket = true,
            ']' if !brace => bracket = false,
            '{' => brace = true,
            '}' => brace = false,
            '(' if !bracket && !brace => paren += 1,
            ')' if !bracket && !brace => paren -= 1,
            _ => {}
        }
        if (c == '.' || c == '/') && paren == 0 && !bracket && !brace {
            parts.push((sign, std::mem::take(&mut cur)));
            sign = if c == '/' { -1 } else { 1 };
            continue;
        }
        if c.is_whitespace() || paren < 0 {
            return None;
        }
        cur.push(c);
    }
    if paren != 0 || bracket || brace {
        return None;
    }
    parts.push((sign, cur));
    for (sg, p) in parts {
        let c = component(&p, depth)?;
        result = result.mul(&c, sg)?;
    }
    Some(result)
}

/// Is `code` a valid UCUM unit expression?
pub fn validate(code: &str) -> Result<(), String> {
    if code.is_empty() {
        return Err("empty unit".into());
    }
    if code.chars().any(|c| c.is_whitespace()) {
        return Err(format!("The unit '{code}' contains whitespace"));
    }
    parse_term(code, 0)
        .map(|_| ())
        .ok_or_else(|| format!("'{code}' is not a valid UCUM unit"))
}

/// Canonical dimension key and multiplication factor to canonical units.
/// None for invalid or special (non-linear) units.
pub fn canonical(code: &str) -> Option<(String, Decimal)> {
    let c = parse_term(code, 0)?;
    if c.special {
        return None;
    }
    Some((c.key(), c.factor))
}

pub fn canon(code: &str) -> Option<Canon> {
    parse_term(code, 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn units() {
        for u in [
            "mg",
            "mg/dL",
            "mm[Hg]",
            "kg/m2",
            "/min",
            "10*3/uL",
            "%",
            "{beats}/min",
            "[in_i]",
            "Cel",
            "[IU]/L",
            "m.s-2",
            "1",
            "ug/(24.h)",
        ] {
            assert!(validate(u).is_ok(), "{u}");
        }
        for u in ["foo", "mg/", "kgg", "[in_i", "m s"] {
            assert!(validate(u).is_err(), "{u}");
        }
        let (k1, f1) = canonical("cm").unwrap();
        let (k2, f2) = canonical("m").unwrap();
        assert_eq!(k1, k2);
        assert_eq!(f1 * Decimal::from(100), f2);
        assert_eq!(
            canonical("wk").unwrap().1,
            canonical("d").unwrap().1 * Decimal::from(7)
        );
    }
}
