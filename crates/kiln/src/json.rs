//! A small JSON parser that keeps what a FHIR validator needs and generic
//! parsers throw away: line/column of every value, the exact source text of
//! numbers (FHIR decimals carry precision), property order and duplicate keys.

use std::fmt::Write as _;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Pos {
    pub line: u32,
    pub col: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub enum JsonKind {
    Null,
    Bool(bool),
    /// Number with its exact source text.
    Number(String),
    String(String),
    Array(Vec<Json>),
    Object(Vec<(String, Pos, Json)>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Json {
    pub kind: JsonKind,
    pub pos: Pos,
}

#[derive(Debug, Clone)]
pub struct JsonError {
    pub msg: String,
    pub pos: Pos,
}

impl std::fmt::Display for JsonError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} at line {}, column {}", self.msg, self.pos.line, self.pos.col)
    }
}

#[derive(Debug, Clone, Default)]
pub struct JsonOptions {
    pub allow_comments: bool,
}

pub struct JsonParser<'a> {
    src: &'a [u8],
    i: usize,
    line: u32,
    col: u32,
    opts: JsonOptions,
    pub comments_seen: bool,
}

impl Json {
    pub fn get(&self, key: &str) -> Option<&Json> {
        match &self.kind {
            JsonKind::Object(props) => props.iter().find(|(k, _, _)| k == key).map(|(_, _, v)| v),
            _ => None,
        }
    }
    pub fn as_str(&self) -> Option<&str> {
        match &self.kind {
            JsonKind::String(s) => Some(s),
            _ => None,
        }
    }
    pub fn as_array(&self) -> Option<&[Json]> {
        match &self.kind {
            JsonKind::Array(a) => Some(a),
            _ => None,
        }
    }
    pub fn as_object(&self) -> Option<&[(String, Pos, Json)]> {
        match &self.kind {
            JsonKind::Object(o) => Some(o),
            _ => None,
        }
    }
    pub fn as_bool(&self) -> Option<bool> {
        match &self.kind {
            JsonKind::Bool(b) => Some(*b),
            _ => None,
        }
    }
    pub fn str_at(&self, key: &str) -> Option<&str> {
        self.get(key).and_then(|v| v.as_str())
    }
    pub fn type_name(&self) -> &'static str {
        match self.kind {
            JsonKind::Null => "null",
            JsonKind::Bool(_) => "boolean",
            JsonKind::Number(_) => "number",
            JsonKind::String(_) => "string",
            JsonKind::Array(_) => "array",
            JsonKind::Object(_) => "object",
        }
    }
    pub fn new(kind: JsonKind) -> Json {
        Json { kind, pos: Pos::default() }
    }

    /// Serialise compactly.
    pub fn to_string_compact(&self) -> String {
        let mut s = String::new();
        self.write(&mut s, None, 0);
        s
    }
    pub fn to_string_pretty(&self) -> String {
        let mut s = String::new();
        self.write(&mut s, Some(2), 0);
        s
    }
    fn write(&self, out: &mut String, indent: Option<usize>, depth: usize) {
        match &self.kind {
            JsonKind::Null => out.push_str("null"),
            JsonKind::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            JsonKind::Number(n) => out.push_str(n),
            JsonKind::String(s) => write_json_string(out, s),
            JsonKind::Array(a) => {
                if a.is_empty() {
                    out.push_str("[]");
                    return;
                }
                out.push('[');
                for (i, v) in a.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    newline(out, indent, depth + 1);
                    v.write(out, indent, depth + 1);
                }
                newline(out, indent, depth);
                out.push(']');
            }
            JsonKind::Object(o) => {
                if o.is_empty() {
                    out.push_str("{}");
                    return;
                }
                out.push('{');
                for (i, (k, _, v)) in o.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    newline(out, indent, depth + 1);
                    write_json_string(out, k);
                    out.push(':');
                    if indent.is_some() {
                        out.push(' ');
                    }
                    v.write(out, indent, depth + 1);
                }
                newline(out, indent, depth);
                out.push('}');
            }
        }
    }
}

fn newline(out: &mut String, indent: Option<usize>, depth: usize) {
    if let Some(n) = indent {
        out.push('\n');
        for _ in 0..n * depth {
            out.push(' ');
        }
    }
}

pub fn write_json_string(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Builder helpers for constructing JSON output.
pub fn obj(props: Vec<(&str, Json)>) -> Json {
    Json::new(JsonKind::Object(props.into_iter().map(|(k, v)| (k.to_string(), Pos::default(), v)).collect()))
}
pub fn s(v: &str) -> Json {
    Json::new(JsonKind::String(v.to_string()))
}
pub fn arr(v: Vec<Json>) -> Json {
    Json::new(JsonKind::Array(v))
}

impl<'a> JsonParser<'a> {
    pub fn new(src: &'a str, opts: JsonOptions) -> Self {
        let mut p = JsonParser { src: src.as_bytes(), i: 0, line: 1, col: 1, opts, comments_seen: false };
        // skip BOM
        if p.src.starts_with(&[0xEF, 0xBB, 0xBF]) {
            p.i = 3;
        }
        p
    }

    pub fn parse(mut self) -> Result<(Json, bool), JsonError> {
        self.ws()?;
        let v = self.value(0)?;
        self.ws()?;
        if self.i < self.src.len() {
            return Err(self.err("Unexpected content after end of JSON"));
        }
        Ok((v, self.comments_seen))
    }

    fn pos(&self) -> Pos {
        Pos { line: self.line, col: self.col }
    }
    fn err(&self, msg: &str) -> JsonError {
        JsonError { msg: msg.to_string(), pos: self.pos() }
    }
    fn peek(&self) -> Option<u8> {
        self.src.get(self.i).copied()
    }
    fn bump(&mut self) -> Option<u8> {
        let c = self.src.get(self.i).copied()?;
        self.i += 1;
        if c == b'\n' {
            self.line += 1;
            self.col = 1;
        } else if (c & 0xC0) != 0x80 {
            self.col += 1;
        }
        Some(c)
    }
    fn ws(&mut self) -> Result<(), JsonError> {
        loop {
            match self.peek() {
                Some(b' ' | b'\t' | b'\n' | b'\r') => {
                    self.bump();
                }
                Some(b'/') if self.src.get(self.i + 1) == Some(&b'/') => {
                    if !self.opts.allow_comments {
                        return Err(self.err("Comments are not allowed in JSON"));
                    }
                    self.comments_seen = true;
                    while let Some(c) = self.peek() {
                        if c == b'\n' {
                            break;
                        }
                        self.bump();
                    }
                }
                Some(b'/') if self.src.get(self.i + 1) == Some(&b'*') => {
                    if !self.opts.allow_comments {
                        return Err(self.err("Comments are not allowed in JSON"));
                    }
                    self.comments_seen = true;
                    self.bump();
                    self.bump();
                    loop {
                        match self.bump() {
                            None => return Err(self.err("Unterminated comment")),
                            Some(b'*') if self.peek() == Some(b'/') => {
                                self.bump();
                                break;
                            }
                            _ => {}
                        }
                    }
                }
                _ => return Ok(()),
            }
        }
    }

    fn value(&mut self, depth: usize) -> Result<Json, JsonError> {
        if depth > 500 {
            return Err(self.err("JSON nested too deeply"));
        }
        let pos = self.pos();
        let kind = match self.peek() {
            None => return Err(self.err("Unexpected end of JSON")),
            Some(b'{') => {
                self.bump();
                let mut props: Vec<(String, Pos, Json)> = Vec::new();
                self.ws()?;
                if self.peek() == Some(b'}') {
                    self.bump();
                } else {
                    loop {
                        self.ws()?;
                        let kpos = self.pos();
                        if self.peek() != Some(b'"') {
                            if self.peek() == Some(b'}') && self.opts.allow_comments {
                                self.bump();
                                break;
                            }
                            return Err(self.err("Expected a property name in double quotes"));
                        }
                        let k = self.string()?;
                        self.ws()?;
                        if self.bump() != Some(b':') {
                            return Err(self.err("Expected ':' after property name"));
                        }
                        self.ws()?;
                        let v = self.value(depth + 1)?;
                        props.push((k, kpos, v));
                        self.ws()?;
                        match self.bump() {
                            Some(b',') => continue,
                            Some(b'}') => break,
                            _ => return Err(self.err("Expected ',' or '}' in object")),
                        }
                    }
                }
                JsonKind::Object(props)
            }
            Some(b'[') => {
                self.bump();
                let mut items = Vec::new();
                self.ws()?;
                if self.peek() == Some(b']') {
                    self.bump();
                } else {
                    loop {
                        self.ws()?;
                        if self.peek() == Some(b']') && self.opts.allow_comments {
                            self.bump();
                            break;
                        }
                        items.push(self.value(depth + 1)?);
                        self.ws()?;
                        match self.bump() {
                            Some(b',') => continue,
                            Some(b']') => break,
                            _ => return Err(self.err("Expected ',' or ']' in array")),
                        }
                    }
                }
                JsonKind::Array(items)
            }
            Some(b'"') => JsonKind::String(self.string()?),
            Some(b't') => {
                self.lit("true")?;
                JsonKind::Bool(true)
            }
            Some(b'f') => {
                self.lit("false")?;
                JsonKind::Bool(false)
            }
            Some(b'n') => {
                self.lit("null")?;
                JsonKind::Null
            }
            Some(b'-' | b'0'..=b'9') => JsonKind::Number(self.number()?),
            Some(_) => return Err(self.err("Unexpected character in JSON")),
        };
        Ok(Json { kind, pos })
    }

    fn lit(&mut self, w: &str) -> Result<(), JsonError> {
        if self.src[self.i..].starts_with(w.as_bytes()) {
            for _ in 0..w.len() {
                self.bump();
            }
            Ok(())
        } else {
            Err(self.err("Invalid literal"))
        }
    }

    fn number(&mut self) -> Result<String, JsonError> {
        let start = self.i;
        if self.peek() == Some(b'-') {
            self.bump();
        }
        let digits_start = self.i;
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.bump();
        }
        if self.i == digits_start {
            return Err(self.err("Invalid number"));
        }
        if self.peek() == Some(b'.') {
            self.bump();
            let f = self.i;
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.bump();
            }
            if self.i == f {
                return Err(self.err("Invalid number"));
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.bump();
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.bump();
            }
            let f = self.i;
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.bump();
            }
            if self.i == f {
                return Err(self.err("Invalid number"));
            }
        }
        Ok(String::from_utf8_lossy(&self.src[start..self.i]).into_owned())
    }

    fn string(&mut self) -> Result<String, JsonError> {
        self.bump(); // opening quote
        let mut out = String::new();
        loop {
            let start = self.i;
            // fast path: copy run of plain bytes
            while let Some(c) = self.peek() {
                if c == b'"' || c == b'\\' || c < 0x20 {
                    break;
                }
                self.bump();
            }
            if self.i > start {
                out.push_str(std::str::from_utf8(&self.src[start..self.i]).map_err(|_| self.err("Invalid UTF-8 in string"))?);
            }
            match self.bump() {
                None => return Err(self.err("Unterminated string")),
                Some(b'"') => return Ok(out),
                Some(b'\\') => match self.bump() {
                    Some(b'"') => out.push('"'),
                    Some(b'\\') => out.push('\\'),
                    Some(b'/') => out.push('/'),
                    Some(b'b') => out.push('\u{8}'),
                    Some(b'f') => out.push('\u{c}'),
                    Some(b'n') => out.push('\n'),
                    Some(b'r') => out.push('\r'),
                    Some(b't') => out.push('\t'),
                    Some(b'u') => {
                        let cp = self.hex4()?;
                        if (0xD800..0xDC00).contains(&cp) {
                            if self.peek() == Some(b'\\') && self.src.get(self.i + 1) == Some(&b'u') {
                                self.bump();
                                self.bump();
                                let lo = self.hex4()?;
                                let c = 0x10000 + ((cp - 0xD800) << 10) + (lo.wrapping_sub(0xDC00) & 0x3FF);
                                out.push(char::from_u32(c).unwrap_or('\u{FFFD}'));
                            } else {
                                out.push('\u{FFFD}');
                            }
                        } else {
                            out.push(char::from_u32(cp).unwrap_or('\u{FFFD}'));
                        }
                    }
                    _ => return Err(self.err("Invalid escape in string")),
                },
                Some(_) => {
                    // raw control character: tolerated (validator reports later)
                    out.push(self.src[self.i - 1] as char);
                }
            }
        }
    }

    fn hex4(&mut self) -> Result<u32, JsonError> {
        let mut v = 0u32;
        for _ in 0..4 {
            let c = self.bump().ok_or_else(|| self.err("Bad unicode escape"))?;
            let d = (c as char).to_digit(16).ok_or_else(|| self.err("Bad unicode escape"))?;
            v = v * 16 + d;
        }
        Ok(v)
    }
}

pub fn parse(src: &str) -> Result<Json, JsonError> {
    JsonParser::new(src, JsonOptions::default()).parse().map(|(j, _)| j)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn basics() {
        let j = parse(r#"{"a": [1, 2.50, -3e2], "b": "xé\n", "c": null, "d": true}"#).unwrap();
        assert_eq!(j.get("a").unwrap().as_array().unwrap()[1].kind, JsonKind::Number("2.50".into()));
        assert_eq!(j.str_at("b"), Some("xé\n"));
        assert_eq!(j.get("d").unwrap().as_bool(), Some(true));
        let j2 = parse(&j.to_string_compact()).unwrap();
        assert_eq!(j2.to_string_compact(), j.to_string_compact());
    }
    #[test]
    fn positions() {
        let j = parse("{\n  \"a\": 1\n}").unwrap();
        assert_eq!(j.get("a").unwrap().pos, Pos { line: 2, col: 8 });
    }
    #[test]
    fn errors() {
        assert!(parse("{\"a\":}").is_err());
        assert!(parse("[1,]").is_err());
        assert!(parse("{} x").is_err());
    }
}
