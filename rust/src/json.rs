//! Minimal, hardened zero-dependency JSON parser and serializer.
//! Enforces RFC 8259 numbers (finite, no leading zeros), UTF-16 surrogate pairs,
//! strict \uXXXX hex validation, and recursion depth caps.
use std::collections::BTreeMap;

const MAX_DEPTH: usize = 64;

#[derive(Debug, Clone, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(BTreeMap<String, Json>),
}

impl Json {
    pub fn as_obj(&self) -> Option<&BTreeMap<String, Json>> {
        match self {
            Json::Obj(m) => Some(m),
            _ => None,
        }
    }
    pub fn as_arr(&self) -> Option<&[Json]> {
        match self {
            Json::Arr(a) => Some(a),
            _ => None,
        }
    }
    pub fn get(&self, key: &str) -> Option<&Json> {
        self.as_obj()?.get(key)
    }
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Json::Str(s) => Some(s),
            _ => None,
        }
    }
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Json::Bool(b) => Some(*b),
            _ => None,
        }
    }
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Json::Num(n) if n.is_finite() => Some(*n),
            _ => None,
        }
    }
    pub fn as_i64(&self) -> Option<i64> {
        self.as_f64().map(|n| n.round() as i64)
    }
}

pub fn escape_str(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let b = c as u32;
                out.push_str(&format!("\\u{b:04x}"));
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

pub fn format_f64(n: f64) -> String {
    if !n.is_finite() {
        return "null".to_string();
    }
    if n == 0.0 {
        return "0".to_string();
    }
    if n.fract() == 0.0 && n.abs() < 1e15 {
        format!("{}", n as i64)
    } else {
        let s = format!("{n:.4}");
        let s = s.trim_end_matches('0').trim_end_matches('.');
        if s.is_empty() || s == "-0" {
            "0".to_string()
        } else {
            s.to_string()
        }
    }
}

pub struct JsonBuilder {
    buf: String,
    first: bool,
}

impl Default for JsonBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl JsonBuilder {
    pub fn new() -> Self {
        Self {
            buf: String::with_capacity(512),
            first: true,
        }
    }
    fn sep(&mut self) {
        if self.first {
            self.buf.push('{');
            self.first = false;
        } else {
            self.buf.push(',');
        }
    }
    fn key(&mut self, k: &str) {
        self.sep();
        escape_str(k, &mut self.buf);
        self.buf.push(':');
    }
    pub fn str(&mut self, k: &str, v: &str) -> &mut Self {
        self.key(k);
        escape_str(v, &mut self.buf);
        self
    }
    pub fn opt_str(&mut self, k: &str, v: Option<&str>) -> &mut Self {
        match v {
            Some(s) => self.str(k, s),
            None => self.opt_i64(k, None),
        }
    }
    pub fn bool(&mut self, k: &str, v: bool) -> &mut Self {
        self.key(k);
        self.buf.push_str(if v { "true" } else { "false" });
        self
    }
    pub fn i64(&mut self, k: &str, v: i64) -> &mut Self {
        self.key(k);
        self.buf.push_str(&v.to_string());
        self
    }
    pub fn opt_i64(&mut self, k: &str, v: Option<i64>) -> &mut Self {
        self.key(k);
        match v {
            Some(n) => self.buf.push_str(&n.to_string()),
            None => self.buf.push_str("null"),
        }
        self
    }
    pub fn f64(&mut self, k: &str, v: f64) -> &mut Self {
        self.key(k);
        self.buf.push_str(&format_f64(v));
        self
    }
    pub fn opt_f64(&mut self, k: &str, v: Option<f64>) -> &mut Self {
        self.key(k);
        match v {
            Some(n) => self.buf.push_str(&format_f64(n)),
            None => self.buf.push_str("null"),
        }
        self
    }
    /// A list of values that are JSON already, like numbers and booleans.
    pub fn list<T: ToString>(&mut self, k: &str, v: impl IntoIterator<Item = T>) -> &mut Self {
        self.key(k);
        let all: Vec<String> = v.into_iter().map(|x| x.to_string()).collect();
        self.buf.push_str(&format!("[{}]", all.join(",")));
        self
    }
    pub fn finish(mut self) -> String {
        if self.first {
            self.buf.push('{');
        }
        self.buf.push('}');
        self.buf
    }
}

struct Parser<'a> {
    b: &'a [u8],
    i: usize,
    depth: usize,
}

impl<'a> Parser<'a> {
    fn skip_ws(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\n' | b'\r' | b'\t') {
            self.i += 1;
        }
    }
    fn peek(&mut self) -> Option<u8> {
        self.skip_ws();
        self.b.get(self.i).copied()
    }
    fn parse_val(&mut self) -> Option<Json> {
        if self.depth >= MAX_DEPTH {
            return None;
        }
        match self.peek()? {
            b'{' => self.parse_obj(),
            b'[' => self.parse_arr(),
            b'"' => self.parse_str().map(Json::Str),
            b't' => self.eat(b"true").then_some(Json::Bool(true)),
            b'f' => self.eat(b"false").then_some(Json::Bool(false)),
            b'n' => self.eat(b"null").then_some(Json::Null),
            b'-' | b'0'..=b'9' => self.parse_num().map(Json::Num),
            _ => None,
        }
    }
    fn eat(&mut self, lit: &[u8]) -> bool {
        if self.b[self.i..].starts_with(lit) {
            self.i += lit.len();
            true
        } else {
            false
        }
    }
    fn parse_hex4(&mut self) -> Option<u16> {
        let slice = self.b.get(self.i..self.i + 4)?;
        if !slice.iter().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let hex = std::str::from_utf8(slice).ok()?;
        self.i += 4;
        u16::from_str_radix(hex, 16).ok()
    }
    fn parse_str(&mut self) -> Option<String> {
        if self.b.get(self.i) != Some(&b'"') {
            return None;
        }
        self.i += 1;
        let mut s = String::new();
        while self.i < self.b.len() {
            let c = self.b[self.i];
            if c < 0x20 {
                return None; // Unescaped control chars forbidden by RFC 8259
            }
            self.i += 1;
            if c == b'"' {
                return Some(s);
            }
            if c == b'\\' {
                let esc = *self.b.get(self.i)?;
                self.i += 1;
                match esc {
                    b'"' => s.push('"'),
                    b'\\' => s.push('\\'),
                    b'/' => s.push('/'),
                    b'n' => s.push('\n'),
                    b'r' => s.push('\r'),
                    b't' => s.push('\t'),
                    b'b' => s.push('\x08'),
                    b'f' => s.push('\x0c'),
                    b'u' => {
                        let u1 = self.parse_hex4()?;
                        if (0xD800..=0xDBFF).contains(&u1) {
                            // High surrogate must be followed by \uXXXX low surrogate
                            if !self.eat(b"\\u") {
                                return None;
                            }
                            let u2 = self.parse_hex4()?;
                            if !(0xDC00..=0xDFFF).contains(&u2) {
                                return None;
                            }
                            let cp = 0x10000
                                + (((u1 as u32 - 0xD800) << 10) | (u2 as u32 - 0xDC00));
                            s.push(char::from_u32(cp)?);
                        } else if (0xDC00..=0xDFFF).contains(&u1) {
                            return None; // Lone low surrogate
                        } else {
                            s.push(char::from_u32(u1 as u32)?);
                        }
                    }
                    _ => return None,
                }
            } else if c < 0x80 {
                s.push(c as char);
            } else {
                let start = self.i - 1;
                let width = if c & 0xE0 == 0xC0 {
                    2
                } else if c & 0xF0 == 0xE0 {
                    3
                } else if c & 0xF8 == 0xF0 {
                    4
                } else {
                    return None;
                };
                if start + width > self.b.len() {
                    return None;
                }
                self.i = start + width;
                let part = std::str::from_utf8(&self.b[start..self.i]).ok()?;
                s.push_str(part);
            }
        }
        None
    }
    fn parse_num(&mut self) -> Option<f64> {
        let start = self.i;
        if self.b.get(self.i) == Some(&b'-') {
            self.i += 1;
        }
        // Integer part: either '0' or [1-9][0-9]*
        match self.b.get(self.i).copied()? {
            b'0' => {
                self.i += 1;
                if matches!(self.b.get(self.i), Some(b'0'..=b'9')) {
                    return None; // Leading zero forbidden
                }
            }
            b'1'..=b'9' => {
                while matches!(self.b.get(self.i), Some(b'0'..=b'9')) {
                    self.i += 1;
                }
            }
            _ => return None,
        }
        // Fraction part
        if self.b.get(self.i) == Some(&b'.') {
            self.i += 1;
            let frac_start = self.i;
            while matches!(self.b.get(self.i), Some(b'0'..=b'9')) {
                self.i += 1;
            }
            if self.i == frac_start {
                return None;
            }
        }
        // Exponent part
        if matches!(self.b.get(self.i), Some(b'e' | b'E')) {
            self.i += 1;
            if matches!(self.b.get(self.i), Some(b'+' | b'-')) {
                self.i += 1;
            }
            let exp_start = self.i;
            while matches!(self.b.get(self.i), Some(b'0'..=b'9')) {
                self.i += 1;
            }
            if self.i == exp_start {
                return None;
            }
        }
        let n: f64 = std::str::from_utf8(&self.b[start..self.i]).ok()?.parse().ok()?;
        n.is_finite().then_some(n)
    }
    fn parse_arr(&mut self) -> Option<Json> {
        self.depth += 1;
        self.i += 1;
        let mut out = Vec::new();
        if self.peek() == Some(b']') {
            self.i += 1;
            self.depth -= 1;
            return Some(Json::Arr(out));
        }
        loop {
            out.push(self.parse_val()?);
            match self.peek()? {
                b',' => self.i += 1,
                b']' => {
                    self.i += 1;
                    self.depth -= 1;
                    return Some(Json::Arr(out));
                }
                _ => return None,
            }
        }
    }
    fn parse_obj(&mut self) -> Option<Json> {
        self.depth += 1;
        self.i += 1;
        let mut map = BTreeMap::new();
        if self.peek() == Some(b'}') {
            self.i += 1;
            self.depth -= 1;
            return Some(Json::Obj(map));
        }
        loop {
            self.skip_ws();
            let k = self.parse_str()?;
            if self.peek()? != b':' {
                return None;
            }
            self.i += 1;
            let v = self.parse_val()?;
            map.insert(k, v);
            match self.peek()? {
                b',' => self.i += 1,
                b'}' => {
                    self.i += 1;
                    self.depth -= 1;
                    return Some(Json::Obj(map));
                }
                _ => return None,
            }
        }
    }
}

pub fn parse(input: &str) -> Option<Json> {
    let mut p = Parser {
        b: input.as_bytes(),
        i: 0,
        depth: 0,
    };
    let val = p.parse_val()?;
    p.skip_ws();
    (p.i == p.b.len()).then_some(val)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_and_escapes() {
        let mut b = JsonBuilder::new();
        b.str("name", "REDMI \"Pro\" \\16\n")
            .bool("ok", true)
            .i64("hz", 165)
            .opt_i64("none", None)
            .f64("db", -2.5)
            .opt_f64("lux", Some(41.4));
        let s = b.finish();
        let j = parse(&s).expect("valid json");
        assert_eq!(j.get("name").and_then(|v| v.as_str()), Some("REDMI \"Pro\" \\16\n"));
        assert_eq!(j.get("ok").and_then(|v| v.as_bool()), Some(true));
        assert_eq!(j.get("hz").and_then(|v| v.as_i64()), Some(165));
        assert_eq!(j.get("none"), Some(&Json::Null));
        assert_eq!(j.get("db").and_then(|v| v.as_f64()), Some(-2.5));
        assert_eq!(j.get("lux").and_then(|v| v.as_f64()), Some(41.4));
    }

    #[test]
    fn parses_surrogates_and_utf8() {
        let sample = r#"{"emoji":"\uD83D\uDE00","note":"Øyevern \u00e5"}"#;
        let j = parse(sample).expect("surrogate json");
        assert_eq!(j.get("emoji").and_then(|v| v.as_str()), Some("😀"));
        assert_eq!(j.get("note").and_then(|v| v.as_str()), Some("Øyevern å"));
    }

    #[test]
    fn rejects_invalid_numbers_escapes_and_deep_nesting() {
        assert!(parse("{bad}").is_none());
        assert!(parse("{\"a\":1} trailing").is_none());
        assert!(parse("\"unterminated").is_none());
        assert!(parse(r#"{"a":"\uZZZZ"}"#).is_none());
        assert!(parse(r#"{"a":"\uD800"}"#).is_none());
        assert!(parse("{\"a\":1e999}").is_none());
        assert!(parse("{\"a\":00}").is_none());
        assert!(parse("{\"a\":-.5}").is_none());
        let deep = "[".repeat(80) + &"]".repeat(80);
        assert!(parse(&deep).is_none());
        assert_eq!(format_f64(f64::NAN), "null");
        assert_eq!(format_f64(-0.0), "0");
    }
}
