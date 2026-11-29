// SPDX-License-Identifier: GPL-3.0-only
//! Just enough JSON for the OpenAI wire format and Vegavis's chat files: a value tree
//! that keeps object keys in order, a strict parser and a compact writer.
use alloc::{string::String, vec::Vec};
use core::fmt::Write;

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Number(f64),
    String(String),
    Array(Vec<Value>),
    Object(Vec<(String, Value)>),
}

impl Value {
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self { Value::Object(o) => o.iter().find(|(k, _)| k == key).map(|(_, v)| v), _ => None }
    }
    pub fn at(&self, i: usize) -> Option<&Value> {
        match self { Value::Array(a) => a.get(i), _ => None }
    }
    pub fn as_str(&self) -> Option<&str> { if let Value::String(s) = self { Some(s) } else { None } }
    pub fn as_f64(&self) -> Option<f64> { if let Value::Number(n) = self { Some(*n) } else { None } }
    pub fn as_u64(&self) -> Option<u64> { self.as_f64().filter(|n| *n >= 0.0).map(|n| n as u64) }
    pub fn as_bool(&self) -> Option<bool> { if let Value::Bool(b) = self { Some(*b) } else { None } }
    pub fn as_array(&self) -> Option<&[Value]> { if let Value::Array(a) = self { Some(a) } else { None } }
    pub fn is_null(&self) -> bool { matches!(self, Value::Null) }
    /// A string field, or "" when absent or not a string.
    pub fn str_of(&self, key: &str) -> &str { self.get(key).and_then(Value::as_str).unwrap_or("") }

    /// The compact JSON text of this value.
    pub fn to_json(&self) -> String { let mut s = String::new(); self.write(&mut s); s }

    pub fn write(&self, out: &mut String) {
        match self {
            Value::Null => out.push_str("null"),
            Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Value::Number(n) => write_number(*n, out),
            Value::String(s) => write_string(s, out),
            Value::Array(a) => {
                out.push('[');
                for (i, v) in a.iter().enumerate() { if i > 0 { out.push(','); } v.write(out); }
                out.push(']');
            }
            Value::Object(o) => {
                out.push('{');
                for (i, (k, v)) in o.iter().enumerate() {
                    if i > 0 { out.push(','); }
                    write_string(k, out);
                    out.push(':');
                    v.write(out);
                }
                out.push('}');
            }
        }
    }
}

/// Builds an object from pairs: `obj([("a", 1.into())])`.
pub fn obj<const N: usize>(pairs: [(&str, Value); N]) -> Value {
    Value::Object(pairs.into_iter().map(|(k, v)| (String::from(k), v)).collect())
}

impl From<&str> for Value { fn from(s: &str) -> Self { Value::String(s.into()) } }
impl From<String> for Value { fn from(s: String) -> Self { Value::String(s) } }
impl From<bool> for Value { fn from(b: bool) -> Self { Value::Bool(b) } }
impl From<f64> for Value { fn from(n: f64) -> Self { Value::Number(n) } }
// An f32 setting (0.7) is kept as the decimal it was written as, not as 0.699999988.
impl From<f32> for Value {
    fn from(n: f32) -> Self {
        let mut s = String::new();
        let _ = write!(s, "{n}");
        Value::Number(s.parse().unwrap_or(n as f64))
    }
}
impl From<u32> for Value { fn from(n: u32) -> Self { Value::Number(n as f64) } }
impl From<u64> for Value { fn from(n: u64) -> Self { Value::Number(n as f64) } }
impl From<Vec<Value>> for Value { fn from(a: Vec<Value>) -> Self { Value::Array(a) } }

fn write_number(n: f64, out: &mut String) {
    if !n.is_finite() { out.push_str("null"); return; }
    if n == (n as i64) as f64 && n.abs() < 9.0e15 { let _ = write!(out, "{}", n as i64); return; }
    // The shortest text that reads back as the same f64 (never an exponent, so always JSON).
    let _ = write!(out, "{}", n);
}

pub fn write_string(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => { let _ = write!(out, "\\u{:04x}", c as u32); }
            c => out.push(c),
        }
    }
    out.push('"');
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error { pub at: usize, pub what: &'static str }

/// Deepest nesting the parser follows (a hostile server can't exhaust the stack).
const MAX_DEPTH: usize = 128;

pub fn parse(text: &str) -> Result<Value, Error> {
    let mut p = Parser { b: text.as_bytes(), i: 0, depth: 0 };
    p.ws();
    let v = p.value()?;
    p.ws();
    if p.i != p.b.len() { return Err(p.err("trailing text")); }
    Ok(v)
}

struct Parser<'a> { b: &'a [u8], i: usize, depth: usize }

impl Parser<'_> {
    fn err(&self, what: &'static str) -> Error { Error { at: self.i, what } }
    fn ws(&mut self) { while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\t' | b'\n' | b'\r') { self.i += 1; } }
    fn eat(&mut self, c: u8) -> Result<(), Error> {
        if self.b.get(self.i) == Some(&c) { self.i += 1; Ok(()) } else { Err(self.err("unexpected character")) }
    }
    fn lit(&mut self, word: &[u8], v: Value) -> Result<Value, Error> {
        if self.b[self.i..].starts_with(word) { self.i += word.len(); Ok(v) } else { Err(self.err("bad literal")) }
    }
    fn value(&mut self) -> Result<Value, Error> {
        match self.b.get(self.i) {
            None => Err(self.err("unexpected end")),
            Some(b'n') => self.lit(b"null", Value::Null),
            Some(b't') => self.lit(b"true", Value::Bool(true)),
            Some(b'f') => self.lit(b"false", Value::Bool(false)),
            Some(b'"') => self.string().map(Value::String),
            Some(b'[') => {
                self.nest()?;
                self.i += 1;
                let mut a = Vec::new();
                self.ws();
                if self.b.get(self.i) == Some(&b']') { self.i += 1; self.depth -= 1; return Ok(Value::Array(a)); }
                loop {
                    self.ws();
                    a.push(self.value()?);
                    self.ws();
                    match self.b.get(self.i) {
                        Some(b',') => self.i += 1,
                        Some(b']') => { self.i += 1; break; }
                        _ => return Err(self.err("expected , or ]")),
                    }
                }
                self.depth -= 1;
                Ok(Value::Array(a))
            }
            Some(b'{') => {
                self.nest()?;
                self.i += 1;
                let mut o = Vec::new();
                self.ws();
                if self.b.get(self.i) == Some(&b'}') { self.i += 1; self.depth -= 1; return Ok(Value::Object(o)); }
                loop {
                    self.ws();
                    if self.b.get(self.i) != Some(&b'"') { return Err(self.err("expected key")); }
                    let k = self.string()?;
                    self.ws();
                    self.eat(b':')?;
                    self.ws();
                    let v = self.value()?;
                    o.push((k, v));
                    self.ws();
                    match self.b.get(self.i) {
                        Some(b',') => self.i += 1,
                        Some(b'}') => { self.i += 1; break; }
                        _ => return Err(self.err("expected , or }")),
                    }
                }
                self.depth -= 1;
                Ok(Value::Object(o))
            }
            Some(c) if *c == b'-' || c.is_ascii_digit() => self.number(),
            _ => Err(self.err("unexpected character")),
        }
    }
    fn nest(&mut self) -> Result<(), Error> {
        self.depth += 1;
        if self.depth > MAX_DEPTH { Err(self.err("nested too deep")) } else { Ok(()) }
    }
    fn number(&mut self) -> Result<Value, Error> {
        let start = self.i;
        while self.i < self.b.len() && matches!(self.b[self.i], b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9') { self.i += 1; }
        let s = core::str::from_utf8(&self.b[start..self.i]).map_err(|_| self.err("bad number"))?;
        s.parse::<f64>().map(Value::Number).map_err(|_| Error { at: start, what: "bad number" })
    }
    fn hex4(&mut self) -> Result<u32, Error> {
        let h = self.b.get(self.i..self.i + 4).ok_or(self.err("short \\u escape"))?;
        let s = core::str::from_utf8(h).map_err(|_| self.err("bad \\u escape"))?;
        let v = u32::from_str_radix(s, 16).map_err(|_| self.err("bad \\u escape"))?;
        self.i += 4;
        Ok(v)
    }
    fn string(&mut self) -> Result<String, Error> {
        self.eat(b'"')?;
        let mut out: Vec<u8> = Vec::new();
        loop {
            let c = *self.b.get(self.i).ok_or(self.err("unterminated string"))?;
            self.i += 1;
            match c {
                b'"' => break,
                b'\\' => {
                    let e = *self.b.get(self.i).ok_or(self.err("unterminated string"))?;
                    self.i += 1;
                    let ch = match e {
                        b'"' => '"', b'\\' => '\\', b'/' => '/', b'b' => '\u{8}', b'f' => '\u{c}',
                        b'n' => '\n', b'r' => '\r', b't' => '\t',
                        b'u' => {
                            let hi = self.hex4()?;
                            let code = if (0xD800..0xDC00).contains(&hi) && self.b[self.i..].starts_with(b"\\u") {
                                self.i += 2;
                                let lo = self.hex4()?;
                                if (0xDC00..0xE000).contains(&lo) { 0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00) } else { 0xFFFD }
                            } else { hi };
                            char::from_u32(code).unwrap_or('\u{FFFD}')
                        }
                        _ => return Err(self.err("bad escape")),
                    };
                    let mut buf = [0u8; 4];
                    out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                }
                c => out.push(c),
            }
        }
        String::from_utf8(out).map_err(|_| self.err("string is not UTF-8"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn round_trip() {
        let t = r#"{"a":[1,2.5,-3e2,true,false,null],"b":{"c":"x\"y\\z\n\u00e9\ud83d\ude00"}}"#;
        let v = parse(t).unwrap();
        assert_eq!(v.get("a").unwrap().at(1).unwrap().as_f64(), Some(2.5));
        assert_eq!(v.get("a").unwrap().at(2).unwrap().as_f64(), Some(-300.0));
        assert_eq!(v.get("b").unwrap().str_of("c"), "x\"y\\z\né😀");
        let again = parse(&v.to_json()).unwrap();
        assert_eq!(v, again);
    }

    #[test]
    fn writer_escapes_and_orders() {
        let v = obj([("z", 1u32.into()), ("a", "t\u{1}".into()), ("f", 0.7f32.into()), ("l", vec![Value::Null].into())]);
        assert_eq!(v.to_json(), r#"{"z":1,"a":"t\u0001","f":0.7,"l":[null]}"#);
        // Seeds and other big integers stay exact; huge and tiny values stay valid JSON.
        assert_eq!(Value::from(9_007_199_254_740_991u64).to_json(), "9007199254740991");
        for n in [1e300, -2.5e-300, 0.1 + 0.2, 1e20 + 0.5] {
            let t = Value::Number(n).to_json();
            assert_eq!(parse(&t).unwrap().as_f64(), Some(n), "{t}");
        }
    }

    #[test]
    fn rejects_bad_input() {
        for bad in ["", "{", "[1,]", "{\"a\" 1}", "tru", "\"\\q\"", "1 2", "{\"a\":1,}"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        let deep = "[".repeat(1000);
        assert_eq!(parse(&deep).unwrap_err().what, "nested too deep");
    }
}
