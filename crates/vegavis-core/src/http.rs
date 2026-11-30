// SPDX-License-Identifier: GPL-3.0-only
//! HTTP/1.1 for talking to a model server: where it is ([`Endpoint`]), the request
//! bytes, and an incremental response reader that takes bytes as they arrive (status,
//! headers, then a body framed by Content-Length, chunked encoding or the close) and
//! hands back body bytes as soon as they are whole. Transport is the caller's: SexOS's
//! TCP (or TLS) stream on the x17, `std::net` on the host.
use alloc::{format, string::String, vec::Vec};

/// A server base address such as `http://127.0.0.1:8080/v1`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Endpoint {
    pub tls: bool,
    pub host: String,
    pub port: u16,
    /// The path prefix the API lives under, without a trailing slash (`/v1`).
    pub base: String,
}

impl Endpoint {
    /// Reads `http://host:port/path` or `https://...`; a bare `host:port` means http and
    /// `/v1`. IPv6 literals go in brackets.
    pub fn parse(url: &str) -> Option<Endpoint> {
        let url = url.trim();
        let (tls, rest) = if let Some(r) = url.strip_prefix("https://") { (true, r) } else if let Some(r) = url.strip_prefix("http://") { (false, r) } else { (false, url) };
        let (authority, path) = match rest.find('/') { Some(i) => (&rest[..i], &rest[i..]), None => (rest, "") };
        if authority.is_empty() || authority.contains('@') { return None; }
        let (host, port) = if let Some(inner) = authority.strip_prefix('[') {
            let end = inner.find(']')?;
            let after = &inner[end + 1..];
            (&inner[..end], if after.is_empty() { None } else { Some(after.strip_prefix(':')?) })
        } else {
            match authority.rsplit_once(':') { Some((h, p)) => (h, Some(p)), None => (authority, None) }
        };
        if host.is_empty() { return None; }
        let port = match port { Some(p) => p.parse().ok().filter(|p| *p != 0)?, None => if tls { 443 } else { 80 } };
        let mut base: String = path.trim_end_matches('/').into();
        if base.is_empty() && !url.contains("://") { base = "/v1".into(); }
        Some(Endpoint { tls, host: host.into(), port, base })
    }

    pub fn url(&self) -> String {
        let scheme = if self.tls { "https" } else { "http" };
        let host = if self.host.contains(':') { format!("[{}]", self.host) } else { self.host.clone() };
        let default = if self.tls { 443 } else { 80 };
        if self.port == default { format!("{scheme}://{host}{}", self.base) } else { format!("{scheme}://{host}:{}{}", self.port, self.base) }
    }

    /// The Host header's value.
    fn host_header(&self) -> String {
        let host = if self.host.contains(':') { format!("[{}]", self.host) } else { self.host.clone() };
        let default = if self.tls { 443 } else { 80 };
        if self.port == default { host } else { format!("{host}:{}", self.port) }
    }

    /// A whole request: `method` on `base + path`, with a JSON body when given and a
    /// bearer key when the server wants one.
    pub fn request(&self, method: &str, path: &str, body: Option<&str>, key: Option<&str>, stream: bool) -> Vec<u8> {
        self.request_with(method, path, body, key, if stream { "text/event-stream" } else { "application/json" }, &[])
    }

    /// A request with its own Accept and extra headers (MCP's `Mcp-Session-Id`).
    pub fn request_with(&self, method: &str, path: &str, body: Option<&str>, key: Option<&str>, accept: &str, extra: &[(&str, &str)]) -> Vec<u8> {
        self.request_bytes(method, path, body.map(str::as_bytes), key, accept, extra)
    }

    /// The same with a body of any bytes (an upload); JSON unless `extra` names a
    /// Content-Type.
    pub fn request_bytes(&self, method: &str, path: &str, body: Option<&[u8]>, key: Option<&str>, accept: &str, extra: &[(&str, &str)]) -> Vec<u8> {
        let mut h = format!("{method} {}{path} HTTP/1.1\r\nHost: {}\r\nUser-Agent: Vegavis/0.1 (SexOS)\r\nConnection: close\r\nAccept: {accept}\r\n", self.base, self.host_header());
        for (k, v) in extra { if !v.contains(['\r', '\n']) { h.push_str(&format!("{k}: {v}\r\n")); } }
        if let Some(k) = key.filter(|k| !k.is_empty()) { h.push_str(&format!("Authorization: Bearer {k}\r\n")); }
        let mut out;
        match body {
            Some(b) => {
                if !extra.iter().any(|(k, _)| k.eq_ignore_ascii_case("content-type")) { h.push_str("Content-Type: application/json\r\n"); }
                h.push_str(&format!("Content-Length: {}\r\n\r\n", b.len()));
                out = h.into_bytes();
                out.extend_from_slice(b);
            }
            None => { h.push_str("\r\n"); out = h.into_bytes(); }
        }
        out
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Framing { Length(usize), Chunked, Close }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Chunk { Size, Data(usize), DataEnd, Trailer, Done }

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HttpError { BadStatus, HeadersTooLong, BadChunk }

/// Takes a response's bytes as they come; [`Response::feed`] returns the body bytes
/// that are now whole.
#[derive(Debug)]
pub struct Response {
    head: Vec<u8>,
    pub status: u16,
    pub headers: Vec<(String, String)>,
    framing: Option<Framing>,
    chunk: Chunk,
    pending: Vec<u8>,
    done: bool,
}

const MAX_HEAD: usize = 64 * 1024;

impl Default for Response { fn default() -> Self { Response::new() } }

impl Response {
    pub fn new() -> Response { Response { head: Vec::new(), status: 0, headers: Vec::new(), framing: None, chunk: Chunk::Size, pending: Vec::new(), done: false } }

    /// Whether the status line and headers are in.
    pub fn has_head(&self) -> bool { self.framing.is_some() }
    /// Whether the body is complete (for a close-framed body, only [`Response::end`] knows).
    pub fn is_done(&self) -> bool { self.done }
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    /// Feeds bytes read from the connection; appends whatever body bytes they complete.
    pub fn feed(&mut self, mut bytes: &[u8], body: &mut Vec<u8>) -> Result<(), HttpError> {
        if self.framing.is_none() {
            self.head.extend_from_slice(bytes);
            let Some(end) = find(&self.head, b"\r\n\r\n") else {
                if self.head.len() > MAX_HEAD { return Err(HttpError::HeadersTooLong); }
                return Ok(());
            };
            let rest = self.head.split_off(end + 4);
            self.parse_head()?;
            // Informational answers (100 Continue) come before the real one.
            if (100..200).contains(&self.status) {
                self.framing = None;
                self.head.clear();
                self.headers.clear();
                return self.feed(&rest, body);
            }
            self.pending = rest;
            let p = core::mem::take(&mut self.pending);
            return self.body_bytes(&p, body);
        }
        if self.done { return Ok(()); }
        if !self.pending.is_empty() {
            self.pending.extend_from_slice(bytes);
            let p = core::mem::take(&mut self.pending);
            return self.body_bytes(&p, body);
        }
        self.body_bytes(core::mem::take(&mut bytes), body)
    }

    /// The connection closed: a close-framed body ends here.
    pub fn end(&mut self) -> bool {
        if self.framing == Some(Framing::Close) { self.done = true; }
        self.done
    }

    fn parse_head(&mut self) -> Result<(), HttpError> {
        let text = core::str::from_utf8(&self.head).map_err(|_| HttpError::BadStatus)?;
        let mut lines = text.split("\r\n");
        let status = lines.next().unwrap_or("");
        let mut parts = status.splitn(3, ' ');
        if !parts.next().unwrap_or("").starts_with("HTTP/1.") { return Err(HttpError::BadStatus); }
        self.status = parts.next().and_then(|s| s.parse().ok()).ok_or(HttpError::BadStatus)?;
        for line in lines {
            if let Some((k, v)) = line.split_once(':') { self.headers.push((k.trim().into(), v.trim().into())); }
        }
        let chunked = self.header("transfer-encoding").is_some_and(|v| v.to_ascii_lowercase().contains("chunked"));
        self.framing = Some(if chunked {
            Framing::Chunked
        } else if let Some(n) = self.header("content-length").and_then(|v| v.parse().ok()) {
            Framing::Length(n)
        } else if self.status == 204 || self.status == 304 {
            Framing::Length(0)
        } else {
            Framing::Close
        });
        if self.framing == Some(Framing::Length(0)) { self.done = true; }
        Ok(())
    }

    fn body_bytes(&mut self, mut b: &[u8], body: &mut Vec<u8>) -> Result<(), HttpError> {
        match self.framing {
            Some(Framing::Close) => body.extend_from_slice(b),
            Some(Framing::Length(left)) => {
                let n = b.len().min(left);
                body.extend_from_slice(&b[..n]);
                self.framing = Some(Framing::Length(left - n));
                if left - n == 0 { self.done = true; }
            }
            Some(Framing::Chunked) => {
                while !b.is_empty() && !self.done {
                    match self.chunk {
                        Chunk::Size | Chunk::Trailer => {
                            let Some(eol) = find(b, b"\r\n") else { self.pending.extend_from_slice(b); return Ok(()); };
                            let line = &b[..eol];
                            b = &b[eol + 2..];
                            if self.chunk == Chunk::Trailer {
                                if line.is_empty() { self.chunk = Chunk::Done; self.done = true; }
                                continue;
                            }
                            let size_text = core::str::from_utf8(line).map_err(|_| HttpError::BadChunk)?;
                            let size_text = size_text.split(';').next().unwrap_or("").trim();
                            let size = usize::from_str_radix(size_text, 16).map_err(|_| HttpError::BadChunk)?;
                            self.chunk = if size == 0 { Chunk::Trailer } else { Chunk::Data(size) };
                        }
                        Chunk::Data(left) => {
                            let n = b.len().min(left);
                            body.extend_from_slice(&b[..n]);
                            b = &b[n..];
                            self.chunk = if left == n { Chunk::DataEnd } else { Chunk::Data(left - n) };
                        }
                        Chunk::DataEnd => {
                            if b.len() < 2 { self.pending.extend_from_slice(b); return Ok(()); }
                            if &b[..2] != b"\r\n" { return Err(HttpError::BadChunk); }
                            b = &b[2..];
                            self.chunk = Chunk::Size;
                        }
                        Chunk::Done => break,
                    }
                }
            }
            None => {}
        }
        Ok(())
    }
}

pub fn find(hay: &[u8], needle: &[u8]) -> Option<usize> { hay.windows(needle.len()).position(|w| w == needle) }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoints() {
        let e = Endpoint::parse("http://127.0.0.1:8080/v1/").unwrap();
        assert_eq!((e.tls, e.host.as_str(), e.port, e.base.as_str()), (false, "127.0.0.1", 8080, "/v1"));
        assert_eq!(e.url(), "http://127.0.0.1:8080/v1");
        let e = Endpoint::parse("192.168.1.177:11434").unwrap();
        assert_eq!((e.port, e.base.as_str()), (11434, "/v1"));
        let e = Endpoint::parse("https://api.example.org/openai/v1").unwrap();
        assert_eq!((e.tls, e.port, e.base.as_str()), (true, 443, "/openai/v1"));
        let e = Endpoint::parse("http://[::1]:8080/v1").unwrap();
        assert_eq!(e.host, "::1");
        assert_eq!(e.url(), "http://[::1]:8080/v1");
        assert!(Endpoint::parse("http://:80").is_none());
        assert!(Endpoint::parse("http://u:p@host/v1").is_none());
        assert!(Endpoint::parse("http://host:0").is_none());
    }

    #[test]
    fn request_bytes() {
        let e = Endpoint::parse("http://h:8080/v1").unwrap();
        let r = String::from_utf8(e.request("POST", "/chat/completions", Some("{}"), Some("k"), true)).unwrap();
        assert!(r.starts_with("POST /v1/chat/completions HTTP/1.1\r\nHost: h:8080\r\n"));
        assert!(r.contains("Authorization: Bearer k\r\n"));
        assert!(r.contains("Accept: text/event-stream\r\n"));
        assert!(r.ends_with("Content-Length: 2\r\n\r\n{}"));
    }

    fn feed_all(wire: &[u8], step: usize) -> (Response, Vec<u8>) {
        let mut r = Response::new();
        let mut body = Vec::new();
        for c in wire.chunks(step) { r.feed(c, &mut body).unwrap(); }
        r.end();
        (r, body)
    }

    #[test]
    fn framings_any_split() {
        let chunked = b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Type: text/event-stream\r\n\r\n5;x=y\r\nhello\r\n7\r\n, world\r\n0\r\nX-T: 1\r\n\r\n";
        for step in 1..chunked.len() {
            let (r, body) = feed_all(chunked, step);
            assert_eq!(r.status, 200);
            assert!(r.is_done(), "step {step}");
            assert_eq!(body, b"hello, world", "step {step}");
            assert_eq!(r.header("content-type"), Some("text/event-stream"));
        }
        let length = b"HTTP/1.1 404 Not Found\r\nContent-Length: 3\r\n\r\nabcdef";
        let (r, body) = feed_all(length, 4);
        assert_eq!((r.status, body.as_slice(), r.is_done()), (404, &b"abc"[..], true));
        let close = b"HTTP/1.0 200 OK\r\n\r\nstream until close";
        let (r, body) = feed_all(close, 3);
        assert_eq!((body.as_slice(), r.is_done()), (&b"stream until close"[..], true));
    }

    #[test]
    fn bad_responses() {
        let mut body = Vec::new();
        assert_eq!(Response::new().feed(b"SSH-2.0-x\r\n\r\n", &mut body), Err(HttpError::BadStatus));
        assert_eq!(Response::new().feed(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\n", &mut body), Err(HttpError::BadChunk));
    }
}
