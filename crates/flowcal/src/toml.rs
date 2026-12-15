//! A TOML reader for what `shopify.app.toml` and `shopify.extension.toml` use: tables, arrays of tables, strings,
//! numbers, booleans, arrays, inline tables; a date or another form is refused with its line.

use crate::{error, Result};
use serde_json::{Map, Value};

pub fn parse(text: &str) -> Result<Value> {
    let mut root = Map::new();
    let mut path: Vec<String> = vec![];
    let mut p = P { s: text.as_bytes(), i: 0, line: 1 };
    loop {
        p.skip_ws_comments_newlines();
        if p.i >= p.s.len() {
            break;
        }
        if p.peek() == Some(b'[') {
            let array = p.s.get(p.i + 1) == Some(&b'[');
            p.i += if array { 2 } else { 1 };
            p.skip_ws();
            let keys = p.key()?;
            p.skip_ws();
            p.expect(b']')?;
            if array {
                p.expect(b']')?;
            }
            let table = walk(&mut root, &keys[..keys.len() - 1], p.line)?;
            let last = keys.last().expect("a key").clone();
            if array {
                let list = table.entry(last).or_insert_with(|| Value::Array(vec![]));
                let Value::Array(l) = list else { return error(format!("toml line {}: {} is not an array of tables", p.line, keys.join("."))) };
                l.push(Value::Object(Map::new()));
            } else if !table.entry(last).or_insert_with(|| Value::Object(Map::new())).is_object() {
                return error(format!("toml line {}: [{}] is already a value or an array of tables", p.line, keys.join(".")));
            }
            path = keys;
        } else {
            let keys = p.key()?;
            p.skip_ws();
            p.expect(b'=')?;
            p.skip_ws();
            let v = p.value()?;
            let full: Vec<String> = path.iter().chain(keys.iter()).cloned().collect();
            let table = walk(&mut root, &full[..full.len() - 1], p.line)?;
            table.insert(full.last().expect("a key").clone(), v);
        }
        p.skip_ws();
        p.comment();
        match p.peek() {
            None | Some(b'\n') | Some(b'\r') => {}
            Some(c) => return error(format!("toml line {}: unexpected '{}'", p.line, c as char)),
        }
    }
    Ok(Value::Object(root))
}

/// The table at `keys`, made as needed; an array of tables gives its last element.
fn walk<'a>(root: &'a mut Map<String, Value>, keys: &[String], line: usize) -> Result<&'a mut Map<String, Value>> {
    let mut t = root;
    for k in keys {
        let v = t.entry(k.clone()).or_insert_with(|| Value::Object(Map::new()));
        let v = match v {
            Value::Array(l) => l.last_mut().ok_or_else(|| crate::FlowError::Error(format!("toml line {line}: {k} is empty")))?,
            v => v,
        };
        let Value::Object(m) = v else { return error(format!("toml line {line}: {k} is not a table")) };
        t = m;
    }
    Ok(t)
}

struct P<'a> {
    s: &'a [u8],
    i: usize,
    line: usize,
}

impl P<'_> {
    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }
    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t')) {
            self.i += 1;
        }
    }
    fn comment(&mut self) {
        if self.peek() == Some(b'#') {
            while !matches!(self.peek(), None | Some(b'\n')) {
                self.i += 1;
            }
        }
    }
    fn skip_ws_comments_newlines(&mut self) {
        loop {
            self.skip_ws();
            self.comment();
            match self.peek() {
                Some(b'\n') => {
                    self.line += 1;
                    self.i += 1;
                }
                Some(b'\r') => self.i += 1,
                _ => return,
            }
        }
    }
    fn expect(&mut self, c: u8) -> Result<()> {
        if self.peek() == Some(c) {
            self.i += 1;
            Ok(())
        } else {
            error(format!("toml line {}: expected '{}'", self.line, c as char))
        }
    }
    fn key(&mut self) -> Result<Vec<String>> {
        let mut keys = vec![];
        loop {
            self.skip_ws();
            let k = match self.peek() {
                Some(b'"') => self.basic()?,
                Some(b'\'') => self.literal()?,
                _ => {
                    let start = self.i;
                    while self.peek().is_some_and(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-') {
                        self.i += 1;
                    }
                    if start == self.i {
                        return error(format!("toml line {}: a key expected", self.line));
                    }
                    String::from_utf8_lossy(&self.s[start..self.i]).into_owned()
                }
            };
            keys.push(k);
            self.skip_ws();
            if self.peek() == Some(b'.') {
                self.i += 1;
            } else {
                return Ok(keys);
            }
        }
    }
    fn value(&mut self) -> Result<Value> {
        match self.peek() {
            Some(b'"') => Ok(Value::String(self.basic()?)),
            Some(b'\'') => Ok(Value::String(self.literal()?)),
            Some(b'[') => {
                self.i += 1;
                let mut out = vec![];
                loop {
                    self.skip_ws_comments_newlines();
                    if self.peek() == Some(b']') {
                        self.i += 1;
                        return Ok(Value::Array(out));
                    }
                    out.push(self.value()?);
                    self.skip_ws_comments_newlines();
                    match self.peek() {
                        Some(b',') => self.i += 1,
                        Some(b']') => {}
                        _ => return error(format!("toml line {}: ',' or ']' expected in an array", self.line)),
                    }
                }
            }
            Some(b'{') => {
                self.i += 1;
                let mut m = Map::new();
                loop {
                    self.skip_ws();
                    if self.peek() == Some(b'}') {
                        self.i += 1;
                        return Ok(Value::Object(m));
                    }
                    let keys = self.key()?;
                    self.skip_ws();
                    self.expect(b'=')?;
                    self.skip_ws();
                    let v = self.value()?;
                    let t = walk(&mut m, &keys[..keys.len() - 1], self.line)?;
                    t.insert(keys.last().expect("a key").clone(), v);
                    self.skip_ws();
                    if self.peek() == Some(b',') {
                        self.i += 1;
                    }
                }
            }
            _ => {
                let start = self.i;
                while self.peek().is_some_and(|c| !matches!(c, b',' | b']' | b'}' | b'\n' | b'\r' | b'#' | b' ' | b'\t')) {
                    self.i += 1;
                }
                let raw = std::str::from_utf8(&self.s[start..self.i]).unwrap_or("");
                match raw {
                    "true" => Ok(Value::Bool(true)),
                    "false" => Ok(Value::Bool(false)),
                    _ => {
                        let n = raw.replace('_', "");
                        if let Ok(i) = n.parse::<i64>() {
                            Ok(Value::from(i))
                        } else if let Some(f) = n.parse::<f64>().ok().and_then(serde_json::Number::from_f64) {
                            Ok(Value::Number(f))
                        } else {
                            error(format!("toml line {}: a value Flowcal does not read: {raw}", self.line))
                        }
                    }
                }
            }
        }
    }
    fn basic(&mut self) -> Result<String> {
        let multi = self.s[self.i..].starts_with(b"\"\"\"");
        self.i += if multi { 3 } else { 1 };
        if multi && self.s[self.i..].starts_with(b"\r\n") {
            self.i += 1;
        }
        if multi && self.peek() == Some(b'\n') {
            self.i += 1;
            self.line += 1;
        }
        let mut out: Vec<u8> = vec![];
        loop {
            let Some(c) = self.peek() else { return error(format!("toml line {}: a string not closed", self.line)) };
            if multi && self.s[self.i..].starts_with(b"\"\"\"") {
                self.i += 3;
                break;
            }
            if !multi && c == b'"' {
                self.i += 1;
                break;
            }
            if !multi && c == b'\n' {
                return error(format!("toml line {}: a string not closed", self.line));
            }
            if c == b'\n' {
                self.line += 1;
            }
            self.i += 1;
            if c != b'\\' {
                out.push(c);
                continue;
            }
            let Some(e) = self.peek() else { continue };
            self.i += 1;
            match e {
                b'n' => out.push(b'\n'),
                b't' => out.push(b'\t'),
                b'r' => out.push(b'\r'),
                b'"' => out.push(b'"'),
                b'\\' => out.push(b'\\'),
                b'u' | b'U' => {
                    let n = if e == b'u' { 4 } else { 8 };
                    let hex = std::str::from_utf8(self.s.get(self.i..self.i + n).unwrap_or(b"")).unwrap_or("");
                    let ch = u32::from_str_radix(hex, 16).ok().and_then(char::from_u32).ok_or_else(|| crate::FlowError::Error(format!("toml line {}: a bad \\u escape", self.line)))?;
                    out.extend(ch.to_string().as_bytes());
                    self.i += n;
                }
                b' ' | b'\t' | b'\r' | b'\n' if multi => {
                    if e == b'\n' {
                        self.line += 1;
                    }
                    while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
                        if self.peek() == Some(b'\n') {
                            self.line += 1;
                        }
                        self.i += 1;
                    }
                }
                _ => return error(format!("toml line {}: an escape Flowcal does not read: \\{}", self.line, e as char)),
            }
        }
        Ok(String::from_utf8_lossy(&out).into_owned())
    }
    fn literal(&mut self) -> Result<String> {
        let multi = self.s[self.i..].starts_with(b"'''");
        self.i += if multi { 3 } else { 1 };
        let close: &[u8] = if multi { b"'''" } else { b"'" };
        let start = self.i;
        while !self.s[self.i..].starts_with(close) {
            match self.peek() {
                None => return error(format!("toml line {}: a string not closed", self.line)),
                Some(b'\n') if !multi => return error(format!("toml line {}: a string not closed", self.line)),
                Some(b'\n') => self.line += 1,
                _ => {}
            }
            self.i += 1;
        }
        let s = String::from_utf8_lossy(&self.s[start..self.i]).into_owned();
        self.i += close.len();
        Ok(s.strip_prefix("\r\n").or_else(|| s.strip_prefix('\n')).map(str::to_string).unwrap_or(s))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reads_an_extension_file() {
        let t = r#"
api_version = "2024-07" # a comment
[[extensions]]
name = "Place Auction Bid"
type = "flow_action"
handle = "place-bid"
description = """
Place a bid \
  on an auction"""
runtime_url = '/api/flow/actions/place-bid'

  [settings]
  [[settings.fields]]
  type = "customer_reference"
  required = true

  [[settings.fields]]
  type = "number_decimal"
  key = "amount"
  name = "Bid Amount"
  required = true
[build]
include = ["a", "b",]
opts = { dev = false, "port.x" = 3_000, ratio = 1.5 }
"#;
        let v = parse(t).unwrap();
        assert_eq!(v["api_version"], "2024-07");
        assert_eq!(v["extensions"][0]["handle"], "place-bid");
        assert_eq!(v["extensions"][0]["description"], "Place a bid on an auction");
        assert_eq!(v["extensions"][0]["runtime_url"], "/api/flow/actions/place-bid");
        // An indented `[settings]` is still a top-level table: TOML has no nesting by indentation.
        assert_eq!(v["settings"]["fields"][1]["key"], "amount");
        assert_eq!(v["settings"]["fields"][0]["required"], true);
        let nested = parse("[[extensions]]\nhandle = \"a\"\n[extensions.settings]\n[[extensions.settings.fields]]\ntype = \"boolean\"\nkey = \"b\"\n").unwrap();
        assert_eq!(nested["extensions"][0]["settings"]["fields"][0]["key"], "b");
        assert_eq!(v["build"]["include"], json!(["a", "b"]));
        assert_eq!(v["build"]["opts"], json!({ "dev": false, "port.x": 3000, "ratio": 1.5 }));
        assert_eq!(parse("a = \"\"\"\r\nx \\  \r\n  y\"\"\"").unwrap()["a"], "x y");
        assert!(parse("[[extensions]]\nhandle = \"a\"\n[extensions]\nname = \"b\"").is_err());
        assert!(parse("a = 1979-05-27T07:32:00Z").is_err());
        assert!(parse("a = \"open").is_err());
    }
}
