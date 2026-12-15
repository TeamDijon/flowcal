//! A minimal HTTP/1.1 client on the standard library, for lsf on this machine (`http://host:port`): one request per
//! connection, a JSON body, the answer read to the end (Content-Length, chunked, or until close). No TLS, no
//! redirects, no compression asked for. It exists so that LsfStore needs no new dependency (the engagement page: a
//! crate needs the brief's yes by name).

use crate::{error, Result};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

pub struct Answer {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl Answer {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

/// `http://host[:port][/base]` into (host:port, base path without a trailing slash).
pub fn split_url(url: &str) -> Result<(String, String)> {
    let Some(rest) = url.strip_prefix("http://") else {
        return error(format!("lsf url {url}: only http:// is served by lsf on this machine"));
    };
    let (authority, path) = rest.split_once('/').map_or((rest, String::new()), |(a, p)| (a, format!("/{}", p.trim_end_matches('/'))));
    let authority = if authority.contains(':') { authority.to_string() } else { format!("{authority}:80") };
    Ok((authority, if path == "/" { String::new() } else { path }))
}

pub fn request(authority: &str, method: &str, path: &str, headers: &[(&str, &str)], body: Option<&str>) -> Result<Answer> {
    let fail = |e: std::io::Error| crate::FlowError::Error(format!("lsf at {authority}: {e}"));
    let mut s = TcpStream::connect(authority).map_err(fail)?;
    s.set_read_timeout(Some(Duration::from_secs(60))).map_err(fail)?;
    let host = authority.trim_end_matches(":80");
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\nAccept: application/json\r\nAccept-Encoding: identity\r\nUser-Agent: flowcal\r\n");
    for (k, v) in headers {
        req += &format!("{k}: {v}\r\n");
    }
    let body = body.unwrap_or("");
    if !body.is_empty() || matches!(method, "POST" | "PUT") {
        req += &format!("Content-Type: application/json\r\nContent-Length: {}\r\n", body.len());
    }
    req += "\r\n";
    req += body;
    s.write_all(req.as_bytes()).map_err(fail)?;
    let mut raw = vec![];
    s.read_to_end(&mut raw).map_err(fail)?;
    parse_answer(&raw).map_or_else(|| error(format!("lsf at {authority}: an answer that is not HTTP")), Ok)
}

/// Why a call got no answer: `Timeout` when none came within the time given.
#[derive(Debug, PartialEq)]
pub enum CallError {
    Timeout,
    Failed(String),
}

/// One POST of `body` to `url` (`http://host[:port]/path`), the answer awaited at most `timeout`.
pub fn post(url: &str, headers: &[(&str, &str)], body: &str, timeout: Duration) -> std::result::Result<Answer, CallError> {
    use std::net::ToSocketAddrs;
    let Some(rest) = url.strip_prefix("http://") else {
        return Err(CallError::Failed(format!("{url}: only http:// is called (Flowcal has no TLS): give the app's local http address")));
    };
    let (authority, path) = rest.split_once('/').map_or((rest.to_string(), "/".to_string()), |(a, p)| (a.to_string(), format!("/{p}")));
    let authority = if authority.contains(':') { authority } else { format!("{authority}:80") };
    let failed = |e: std::io::Error| match e.kind() {
        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock => CallError::Timeout,
        _ => CallError::Failed(format!("{url}: {e}")),
    };
    let addr = authority.to_socket_addrs().map_err(failed)?.next().ok_or_else(|| CallError::Failed(format!("{url}: no address")))?;
    let started = std::time::Instant::now();
    let mut s = TcpStream::connect_timeout(&addr, timeout).map_err(failed)?;
    s.set_read_timeout(Some(timeout)).map_err(failed)?;
    s.set_write_timeout(Some(timeout)).map_err(failed)?;
    let host = authority.trim_end_matches(":80");
    let mut req = format!("POST {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\nAccept: application/json\r\nAccept-Encoding: identity\r\nUser-Agent: flowcal\r\nContent-Type: application/json\r\nContent-Length: {}\r\n", body.len());
    for (k, v) in headers {
        req += &format!("{k}: {v}\r\n");
    }
    req += "\r\n";
    req += body;
    s.write_all(req.as_bytes()).map_err(failed)?;
    let mut raw = vec![];
    let mut buf = [0u8; 8192];
    loop {
        let left = timeout.saturating_sub(started.elapsed());
        if left.is_zero() {
            return Err(CallError::Timeout);
        }
        s.set_read_timeout(Some(left)).map_err(failed)?;
        match s.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => raw.extend_from_slice(&buf[..n]),
            Err(e) => return Err(failed(e)),
        }
    }
    parse_answer(&raw).ok_or_else(|| CallError::Failed(format!("{url}: an answer that is not HTTP")))
}

fn parse_answer(raw: &[u8]) -> Option<Answer> {
    let end = raw.windows(4).position(|w| w == b"\r\n\r\n")?;
    let head = std::str::from_utf8(&raw[..end]).ok()?;
    let mut lines = head.split("\r\n");
    let status = lines.next()?.split_whitespace().nth(1)?.parse().ok()?;
    let headers: Vec<(String, String)> = lines.filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_string(), v.trim().to_string())).collect();
    let mut body = raw[end + 4..].to_vec();
    let chunked = headers.iter().any(|(k, v)| k.eq_ignore_ascii_case("transfer-encoding") && v.to_ascii_lowercase().contains("chunked"));
    if chunked {
        body = dechunk(&body)?;
    } else if let Some(n) = headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("content-length")).and_then(|(_, v)| v.parse::<usize>().ok()) {
        body.truncate(n);
    }
    Some(Answer { status, headers, body: String::from_utf8_lossy(&body).into_owned() })
}

fn dechunk(mut b: &[u8]) -> Option<Vec<u8>> {
    let mut out = vec![];
    loop {
        let eol = b.windows(2).position(|w| w == b"\r\n")?;
        let size_s = std::str::from_utf8(&b[..eol]).ok()?;
        let size = usize::from_str_radix(size_s.split(';').next()?.trim(), 16).ok()?;
        b = &b[eol + 2..];
        if size == 0 {
            return Some(out);
        }
        out.extend_from_slice(b.get(..size)?);
        b = b.get(size + 2..)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_both_framings() {
        let a = parse_answer(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\n{}junk").unwrap();
        assert_eq!((a.status, a.body.as_str()), (200, "{}"));
        let c = parse_answer(b"HTTP/1.1 201 Created\r\nTransfer-Encoding: chunked\r\n\r\n3\r\n{\"a\r\n4\r\n\":1}\r\n0\r\n\r\n").unwrap();
        assert_eq!((c.status, c.body.as_str()), (201, "{\"a\":1}"));
        assert_eq!(split_url("http://127.0.0.1:9292/").unwrap(), ("127.0.0.1:9292".to_string(), String::new()));
        assert!(split_url("https://x").is_err());
    }
}
