// SPDX-License-Identifier: GPL-3.0-only
//! Reading the web: fetch a page (following redirects), turn its HTML into readable
//! text with numbered links, and read a search engine's results page. Pure apart from
//! the [`Connector`] the program passes (SexOS TCP + TLS, or the host's).
use crate::backend::Connector;
use crate::http::{Endpoint, Response};
use alloc::{format, string::String, vec::Vec};

/// A fetched page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Page { pub url: String, pub status: u16, pub content_type: String, pub body: Vec<u8> }

/// Most of a page Vegavis reads.
pub const MAX_BYTES: usize = 2 * 1024 * 1024;

/// GETs `url`, following up to five redirects.
pub fn fetch<C: Connector>(connector: &mut C, url: &str) -> Result<Page, String> {
    request(connector, "GET", url, &[("Accept", "text/html,application/xhtml+xml,text/plain;q=0.9,*/*;q=0.5"), ("Accept-Language", "en")], None)
}

/// Any request (`http_request`): GETs and HEADs follow redirects; other methods don't.
pub fn request<C: Connector>(connector: &mut C, method: &str, url: &str, headers: &[(&str, &str)], body: Option<&str>) -> Result<Page, String> {
    send(connector, method, url, headers, body.map(str::as_bytes))
}

/// [`request`] with a body of any bytes (an audio upload).
pub fn send<C: Connector>(connector: &mut C, method: &str, url: &str, headers: &[(&str, &str)], body: Option<&[u8]>) -> Result<Page, String> {
    let method = if method.trim().is_empty() { String::from("GET") } else { method.trim().to_ascii_uppercase() };
    if !method.bytes().all(|b| b.is_ascii_uppercase()) { return Err(format!("{method} isn't an HTTP method.")); }
    let follow = method == "GET" || method == "HEAD";
    let accept = headers.iter().find(|(k, _)| k.eq_ignore_ascii_case("accept")).map_or("*/*", |(_, v)| *v);
    let extra: Vec<(&str, &str)> = headers.iter().filter(|(k, _)| !k.eq_ignore_ascii_case("accept") && !k.eq_ignore_ascii_case("host") && !k.eq_ignore_ascii_case("content-length")).copied().collect();
    let mut url = String::from(url.trim());
    if !url.contains("://") { url = format!("https://{url}"); }
    for _ in 0..6 {
        let e = Endpoint::parse(&url).filter(|_| url.starts_with("http")).ok_or_else(|| format!("{url} isn't a web address."))?;
        let mut t = connector.connect(&e)?;
        let mut e2 = e.clone();
        if e2.base.is_empty() { e2.base = "/".into(); }
        t.write_all(&e2.request_bytes(&method, "", body, None, accept, &extra))?;
        let mut r = Response::new();
        let (mut buf, mut body) = (alloc::vec![0u8; 16 * 1024], Vec::new());
        loop {
            let n = t.read(&mut buf)?;
            if n == 0 { break; }
            r.feed(&buf[..n], &mut body).map_err(|e| format!("The answer from {url} is malformed ({e:?})."))?;
            if r.is_done() || body.len() > MAX_BYTES { break; }
        }
        if !r.has_head() { return Err(format!("{url} closed the connection without answering.")); }
        if follow && (300..400).contains(&r.status) {
            if let Some(loc) = r.header("location") { url = join(&url, loc); continue; }
        }
        body.truncate(MAX_BYTES);
        return Ok(Page { url, status: r.status, content_type: r.header("content-type").unwrap_or("").into(), body });
    }
    Err("Too many redirects.".into())
}

/// What a download's sink is told: the bytes that arrived, and how far along it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress { pub done: u64, pub total: Option<u64> }

/// Streams `url` to `sink` without holding it in memory, following redirects (Hugging
/// Face sends downloads on to its file servers). With `from > 0` it asks for the rest
/// only (`Range`); the answer says where the bytes start: `from` when the server
/// resumed, 0 when it sent the whole file again (the program then starts the file over).
/// The sink can stop it ([`Flow::Stop`](crate::backend::Flow)).
pub fn download<C: Connector>(connector: &mut C, url: &str, from: u64, sink: &mut dyn FnMut(&[u8], Progress) -> crate::backend::Flow) -> Result<u64, String> {
    use crate::backend::Flow;
    let mut url = String::from(url.trim());
    let range = format!("bytes={from}-");
    for _ in 0..8 {
        let e = Endpoint::parse(&url).filter(|_| url.starts_with("http")).ok_or_else(|| format!("{url} isn't a web address."))?;
        let mut t = connector.connect(&e)?;
        let mut e2 = e.clone();
        if e2.base.is_empty() { e2.base = "/".into(); }
        let extra: Vec<(&str, &str)> = if from > 0 { alloc::vec![("Range", range.as_str())] } else { Vec::new() };
        t.write_all(&e2.request_with("GET", "", None, None, "*/*", &extra))?;
        let mut r = Response::new();
        let (mut buf, mut body) = (alloc::vec![0u8; 64 * 1024], Vec::new());
        let mut start = None;
        let mut progress = Progress { done: 0, total: None };
        loop {
            let n = t.read(&mut buf)?;
            if n == 0 { break; }
            r.feed(&buf[..n], &mut body).map_err(|e| format!("The answer from {url} is malformed ({e:?})."))?;
            if !r.has_head() { continue; }
            if (300..400).contains(&r.status) && r.header("location").is_some() { break; }
            if r.status != 200 && r.status != 206 { return Err(format!("{url} answered {}.", r.status)); }
            if start.is_none() {
                let s = if r.status == 206 { from } else { 0 };
                let len = r.header("content-length").and_then(|l| l.trim().parse::<u64>().ok());
                progress = Progress { done: s, total: len.map(|l| l + s) };
                start = Some(s);
            }
            if !body.is_empty() {
                progress.done += body.len() as u64;
                if sink(&body, progress) == Flow::Stop { return Err("Download stopped.".into()); }
                body.clear();
            }
            if r.is_done() { break; }
        }
        if !r.has_head() { return Err(format!("{url} closed the connection without answering.")); }
        if (300..400).contains(&r.status) {
            if let Some(loc) = r.header("location") { url = join(&url, loc); continue; }
        }
        if let Some(total) = progress.total {
            if progress.done < total { return Err(format!("The download was cut off at {} of {} bytes; try again to resume.", progress.done, total)); }
        }
        return Ok(start.unwrap_or(0));
    }
    Err("Too many redirects.".into())
}

/// `href` against the page at `base`.
pub fn join(base: &str, href: &str) -> String {
    let href = href.trim();
    if href.contains("://") { return href.into(); }
    let scheme_end = base.find("://").map_or(0, |i| i + 3);
    let origin_end = base[scheme_end..].find('/').map_or(base.len(), |i| scheme_end + i);
    if let Some(rest) = href.strip_prefix("//") { return format!("{}{rest}", &base[..scheme_end]); }
    if href.starts_with('/') { return format!("{}{href}", &base[..origin_end]); }
    if href.starts_with('#') || href.starts_with('?') {
        let cut = base.find(if href.starts_with('#') { '#' } else { '?' }).unwrap_or(base.len());
        return format!("{}{href}", &base[..cut]);
    }
    let path = &base[origin_end..];
    let path = &path[..path.find(['?', '#']).unwrap_or(path.len())];
    let dir = &path[..path.rfind('/').map_or(0, |i| i + 1)];
    let dir = if dir.is_empty() { "/" } else { dir };
    format!("{}{dir}{href}", &base[..origin_end])
}

/// Decodes the common HTML entities.
pub fn entities(s: &str) -> String {
    if !s.contains('&') { return s.into(); }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let end = rest[..rest.len().min(12)].find(';');
        let decoded = end.and_then(|e| {
            let name = &rest[1..e];
            let c = match name {
                "amp" => Some('&'), "lt" => Some('<'), "gt" => Some('>'), "quot" => Some('"'), "apos" | "#39" => Some('\''),
                "nbsp" => Some(' '), "mdash" => Some('\u{2014}'), "ndash" => Some('\u{2013}'), "hellip" => Some('\u{2026}'),
                "rsquo" => Some('\u{2019}'), "lsquo" => Some('\u{2018}'), "rdquo" => Some('\u{201D}'), "ldquo" => Some('\u{201C}'), "copy" => Some('\u{a9}'),
                n if n.starts_with("#x") || n.starts_with("#X") => u32::from_str_radix(&n[2..], 16).ok().and_then(char::from_u32),
                n if n.starts_with('#') => n[1..].parse().ok().and_then(char::from_u32),
                _ => None,
            };
            c.map(|c| (c, e))
        });
        match decoded { Some((c, e)) => { out.push(c); rest = &rest[e + 1..]; } None => { out.push('&'); rest = &rest[1..]; } }
    }
    out.push_str(rest);
    out
}

/// A page's title and readable text. Links become `text [n]` with their addresses
/// listed at the end, so the model can follow them.
pub fn html_text(html: &str, base: &str, max_chars: usize) -> (String, String) {
    const BLOCK: &[&str] = &["p", "div", "br", "li", "ul", "ol", "tr", "table", "section", "article", "header", "footer", "h1", "h2", "h3", "h4", "h5", "h6", "pre", "blockquote", "hr", "main", "nav", "form", "dd", "dt"];
    const SKIP: &[&str] = &["script", "style", "noscript", "template", "svg", "head", "iframe"];
    let (mut title, mut text, mut links) = (String::new(), String::new(), Vec::<String>::new());
    let mut rest = html;
    let mut skip: Option<String> = None;
    let mut in_title = false;
    let mut link: Option<String> = None;
    while !rest.is_empty() {
        let Some(lt) = rest.find('<') else { push_text(&mut text, rest, skip.is_some(), in_title, &mut title); break };
        push_text(&mut text, &rest[..lt], skip.is_some(), in_title, &mut title);
        rest = &rest[lt..];
        if rest.starts_with("<!--") { rest = rest.find("-->").map_or("", |e| &rest[e + 3..]); continue; }
        let Some(gt) = rest.find('>') else { break };
        let tag = &rest[1..gt];
        rest = &rest[gt + 1..];
        let closing = tag.starts_with('/');
        let name: String = tag.trim_start_matches('/').chars().take_while(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase();
        if let Some(s) = &skip { if closing && name == *s { skip = None; } continue; }
        if !closing && SKIP.contains(&name.as_str()) && !tag.ends_with('/') {
            if name == "head" { // keep the title inside head
                if let Some(t) = rest.find("<title").and_then(|a| rest[a..].find('>').map(|b| a + b + 1)) {
                    if let Some(e) = rest[t..].to_ascii_lowercase().find("</title") { title = entities(rest[t..t + e].trim()); }
                }
            }
            skip = Some(name); continue;
        }
        match (name.as_str(), closing) {
            ("title", false) => in_title = true,
            ("title", true) => in_title = false,
            ("a", false) => link = attr(tag, "href").map(|h| join(base, &entities(&h))).filter(|h| h.starts_with("http")),
            ("a", true) => if let Some(h) = link.take() {
                let n = match links.iter().position(|l| *l == h) { Some(i) => i + 1, None => { links.push(h); links.len() } };
                text.push_str(&format!(" [{n}]"));
            },
            ("img", false) => if let Some(alt) = attr(tag, "alt").filter(|a| !a.trim().is_empty()) { text.push_str(&format!(" (image: {})", entities(alt.trim()))); },
            (n, _) if BLOCK.contains(&n) => {
                if n.starts_with('h') && n.len() == 2 && !closing { text.push_str("\n\n## "); }
                else if n == "li" && !closing { if !text.ends_with('\n') { text.push('\n'); } text.push_str("- "); }
                else if !text.ends_with('\n') { text.push('\n'); }
            }
            _ => {}
        }
        if text.len() > max_chars * 2 { break; }
    }
    // Tidy: collapse blank lines and spaces.
    let mut out = String::new();
    let mut blank = 0;
    for l in text.lines() {
        let l = l.split_whitespace().collect::<Vec<_>>().join(" ");
        if l.is_empty() || l == "-" { blank += 1; continue; }
        if blank > 0 && !out.is_empty() { out.push('\n'); }
        blank = 0;
        out.push_str(&l);
        out.push('\n');
    }
    if out.chars().count() > max_chars { out = out.chars().take(max_chars).collect(); out.push_str("\n\u{2026} (cut short)\n"); }
    if !links.is_empty() {
        out.push_str("\nLinks:\n");
        for (i, l) in links.iter().enumerate().take(80) { out.push_str(&format!("[{}] {l}\n", i + 1)); }
    }
    (title.split_whitespace().collect::<Vec<_>>().join(" "), out)
}

fn push_text(out: &mut String, s: &str, skipping: bool, in_title: bool, title: &mut String) {
    if skipping { return; }
    if in_title { title.push_str(&entities(s)); return; }
    let t = entities(s);
    if t.trim().is_empty() { if !out.ends_with([' ', '\n']) && !out.is_empty() { out.push(' '); } return; }
    out.push_str(&t.replace(['\n', '\r', '\t'], " "));
}

/// An attribute's value in a tag's text.
fn attr(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let mut from = 0;
    while let Some(i) = lower[from..].find(name) {
        let at = from + i;
        from = at + name.len();
        if at > 0 && !lower.as_bytes()[at - 1].is_ascii_whitespace() { continue; }
        let rest = tag[at + name.len()..].trim_start();
        let Some(rest) = rest.strip_prefix('=') else { continue };
        let rest = rest.trim_start();
        return Some(match rest.chars().next() {
            Some(q @ ('"' | '\'')) => rest[1..].split(q).next().unwrap_or("").into(),
            _ => rest.split(|c: char| c.is_whitespace() || c == '>').next().unwrap_or("").into(),
        });
    }
    None
}

/// A search result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit { pub title: String, pub url: String, pub snippet: String }

/// DuckDuckGo's HTML results page (`https://html.duckduckgo.com/html/?q=`).
pub fn search_url(query: &str) -> String { format!("https://html.duckduckgo.com/html/?q={}", encode(query)) }

/// Percent-encodes a query.
pub fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b { b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char), b' ' => out.push('+'), _ => out.push_str(&format!("%{b:02X}")) }
    }
    out
}

fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(core::str::from_utf8(&b[i + 1..i + 3]).unwrap_or(""), 16) { out.push(v); i += 3; continue; }
        }
        out.push(if b[i] == b'+' { b' ' } else { b[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// The results on a DuckDuckGo HTML page: links of class `result__a`, their snippets,
/// and the real address from DuckDuckGo's redirect (`uddg=`).
pub fn search_hits(html: &str, max: usize) -> Vec<Hit> {
    let mut out = Vec::new();
    for part in html.split("class=\"result__a\"").skip(1) {
        let Some(gt) = part.find('>') else { continue };
        let href = attr(&format!(" {}", &part[..gt]), "href").unwrap_or_default();
        let href = entities(&href);
        let url = match href.find("uddg=") { Some(i) => decode(href[i + 5..].split('&').next().unwrap_or("")), None => href.clone() };
        let url = if url.starts_with("//") { format!("https:{url}") } else { url };
        let title_end = part[gt + 1..].find("</a>").map_or(part.len(), |e| gt + 1 + e);
        let title = strip_tags(&part[gt + 1..title_end]);
        let snippet = part.find("result__snippet").and_then(|s| {
            let a = s + part[s..].find('>')? + 1;
            let e = a + part[a..].find("</a>").or_else(|| part[a..].find("</td>")).or_else(|| part[a..].find("</div>"))?;
            Some(strip_tags(&part[a..e]))
        }).unwrap_or_default();
        if url.starts_with("http") && !title.is_empty() && !url.contains("duckduckgo.com/y.js") { out.push(Hit { title, url, snippet }); }
        if out.len() >= max { break; }
    }
    out
}

fn strip_tags(s: &str) -> String {
    let mut out = String::new();
    let mut inside = false;
    for c in s.chars() { match c { '<' => inside = true, '>' => inside = false, c if !inside => out.push(c), _ => {} } }
    entities(&out).split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_and_decodes() {
        assert_eq!(join("https://a.org/x/y.html?q=1", "z.html"), "https://a.org/x/z.html");
        assert_eq!(join("https://a.org/x/y", "/r"), "https://a.org/r");
        assert_eq!(join("https://a.org", "//cdn.b/c"), "https://cdn.b/c");
        assert_eq!(join("https://a.org/p?x", "#top"), "https://a.org/p?x#top");
        assert_eq!(entities("Tom &amp; Jerry &#8212; &#x27;hi&#x27; &bogus"), "Tom & Jerry \u{2014} 'hi' &bogus");
        assert_eq!(encode("rust lang & you"), "rust+lang+%26+you");
        assert_eq!(decode("https%3A%2F%2Fa.org%2Fb"), "https://a.org/b");
    }

    #[test]
    fn reads_pages() {
        let html = "<html><head><title>Zebra &amp; Co</title><style>p{}</style><script>var x='<p>no</p>';</script></head><body><nav><a href=\"/home\">Home</a></nav><h1>Hello</h1><p>First <b>bold</b> line.<br>Second <a href='https://b.org/x'>link</a>.</p><ul><li>One</li><li>Two</li></ul><img alt=\"A zebra\"><!-- hidden --></body></html>";
        let (title, text) = html_text(html, "https://a.org/page", 10_000);
        assert_eq!(title, "Zebra & Co");
        assert!(text.contains("## Hello") && text.contains("First bold line.") && text.contains("Second link [2]."));
        assert!(text.contains("- One\n- Two") && text.contains("(image: A zebra)"), "{text}");
        assert!(!text.contains("no") && !text.contains("hidden") && !text.contains("p{}"));
        assert!(text.contains("[1] https://a.org/home\n[2] https://b.org/x"));
    }

    #[test]
    fn reads_search_results() {
        let html = r#"<div class="result"><h2><a rel="nofollow" class="result__a" href="//duckduckgo.com/l/?uddg=https%3A%2F%2Fwww.rust-lang.org%2F&amp;rut=abc">Rust <b>Programming</b> Language</a></h2><a class="result__snippet" href="x">A language empowering <b>everyone</b>.</a></div>
<div class="result"><a class="result__a" href="https://example.com/">Example</a><div class="result__snippet">Plain.</div></div>"#;
        let h = search_hits(html, 10);
        assert_eq!(h.len(), 2);
        assert_eq!(h[0], Hit { title: "Rust Programming Language".into(), url: "https://www.rust-lang.org/".into(), snippet: "A language empowering everyone.".into() });
        assert_eq!((h[1].url.as_str(), h[1].snippet.as_str()), ("https://example.com/", "Plain."));
    }

    #[test]
    fn downloads_in_pieces_and_resumes() {
        use crate::backend::{Flow, Transport};
        use alloc::{boxed::Box, rc::Rc, vec};
        use core::cell::RefCell;
        struct Conn { answer: Vec<u8>, at: usize }
        impl Transport for Conn {
            fn write_all(&mut self, _: &[u8]) -> Result<(), String> { Ok(()) }
            fn read(&mut self, out: &mut [u8]) -> Result<usize, String> {
                let n = (self.answer.len() - self.at).min(5).min(out.len());
                out[..n].copy_from_slice(&self.answer[self.at..self.at + n]);
                self.at += n;
                Ok(n)
            }
        }
        struct Server(Rc<RefCell<Vec<Vec<u8>>>>, Rc<RefCell<Vec<String>>>);
        impl Connector for Server {
            fn connect(&mut self, e: &Endpoint) -> Result<Box<dyn Transport>, String> {
                self.1.borrow_mut().push(e.url());
                Ok(Box::new(Conn { answer: self.0.borrow_mut().remove(0), at: 0 }))
            }
        }
        let answers = vec![
            b"HTTP/1.1 302 Found\r\nLocation: https://cdn.example/f.gguf\r\nContent-Length: 0\r\n\r\n".to_vec(),
            b"HTTP/1.1 206 Partial Content\r\nContent-Length: 6\r\n\r\nworld!".to_vec(),
        ];
        let hosts = Rc::new(RefCell::new(Vec::new()));
        let mut server = Server(Rc::new(RefCell::new(answers)), hosts.clone());
        let mut got = Vec::new();
        let mut last = Progress { done: 0, total: None };
        let start = download(&mut server, "https://huggingface.co/a/b/resolve/main/f.gguf", 6, &mut |b, p| { got.extend_from_slice(b); last = p; Flow::More }).unwrap();
        assert_eq!((start, got.as_slice(), last), (6, &b"world!"[..], Progress { done: 12, total: Some(12) }));
        assert!(hosts.borrow()[1].contains("cdn.example"));
        // A server that ignores Range sends it all: start over at 0; a short body is an error.
        let mut server = Server(Rc::new(RefCell::new(vec![b"HTTP/1.1 200 OK\r\nContent-Length: 20\r\n\r\nhello".to_vec()])), hosts);
        let e = download(&mut server, "https://x.org/f", 6, &mut |_, _| Flow::More).unwrap_err();
        assert!(e.contains("cut off at 5 of 20"), "{e}");
    }
}
