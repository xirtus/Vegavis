// SPDX-License-Identifier: GPL-3.0-only
//! A Model Context Protocol client over Streamable HTTP (MCP 2025-06-18): Vegavis
//! connects to a tool server, lists its tools, and calls them for the model, like
//! Goose, Cline and LM Studio Bionic. Each server's tools are offered as
//! `<server>__<tool>`; a tool the server marks read-only runs at once, every other one
//! asks the person first. The stdio transport waits for SexOS programs that pipe.
use crate::backend::Connector;
use crate::http::{Endpoint, Response};
use crate::json::{self, obj, Value};
use crate::openai::Sse;
use crate::tools::{Risk, Tool};
use alloc::{format, string::String, vec::Vec};

pub const PROTOCOL: &str = "2025-06-18";

/// A tool the server offers: how the model calls it, and its name on the server.
#[derive(Clone, Debug, PartialEq)]
pub struct McpTool { pub tool: Tool, pub original: String }

pub fn initialize_body(id: u64) -> String {
    obj([
        ("jsonrpc", "2.0".into()), ("id", id.into()), ("method", "initialize".into()),
        ("params", obj([
            ("protocolVersion", PROTOCOL.into()),
            ("capabilities", Value::Object(Vec::new())),
            ("clientInfo", obj([("name", "Vegavis".into()), ("version", env!("CARGO_PKG_VERSION").into())])),
        ])),
    ]).to_json()
}

pub fn initialized_body() -> String {
    obj([("jsonrpc", "2.0".into()), ("method", "notifications/initialized".into())]).to_json()
}

pub fn list_body(id: u64, cursor: Option<&str>) -> String {
    let params = match cursor { Some(c) => obj([("cursor", c.into())]), None => Value::Object(Vec::new()) };
    obj([("jsonrpc", "2.0".into()), ("id", id.into()), ("method", "tools/list".into()), ("params", params)]).to_json()
}

/// `arguments`: the model's JSON object text (an empty object when blank).
pub fn call_body(id: u64, name: &str, arguments: &str) -> Result<String, String> {
    let args = crate::tools::arguments(arguments)?;
    Ok(obj([
        ("jsonrpc", "2.0".into()), ("id", id.into()), ("method", "tools/call".into()),
        ("params", obj([("name", name.into()), ("arguments", args)])),
    ]).to_json())
}

/// The `result` of the JSON-RPC response with `id` in a body (one object, a batch, or
/// the data of one server-sent event).
pub fn result_of(text: &str, id: u64) -> Option<Result<Value, String>> {
    let v = json::parse(text.trim()).ok()?;
    let items: Vec<&Value> = match &v { Value::Array(a) => a.iter().collect(), other => alloc::vec![other] };
    for m in items {
        if m.get("id").and_then(Value::as_u64) != Some(id) { continue; }
        if let Some(e) = m.get("error") {
            return Some(Err(format!("The tool server answered: {} ({})", e.str_of("message"), e.get("code").map(Value::to_json).unwrap_or_default())));
        }
        return Some(Ok(m.get("result").cloned().unwrap_or(Value::Null)));
    }
    None
}

/// A name the model can call: letters, digits, `_` and `-`, at most 64 characters.
pub fn tool_name(server: &str, tool: &str) -> String {
    let clean = |s: &str| s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect::<String>();
    let mut n = format!("{}__{}", clean(server), clean(tool));
    n.truncate(64);
    n
}

/// The tools in a `tools/list` result, and the cursor for the next page.
pub fn tools_from(result: &Value, server: &str) -> (Vec<McpTool>, Option<String>) {
    let mut out = Vec::new();
    for t in result.get("tools").and_then(Value::as_array).unwrap_or(&[]) {
        let original = t.str_of("name");
        if original.is_empty() { continue; }
        let annotations = t.get("annotations");
        let read_only = annotations.and_then(|a| a.get("readOnlyHint")).and_then(Value::as_bool) == Some(true);
        let title = [t.str_of("title"), annotations.map(|a| a.str_of("title")).unwrap_or("")].into_iter().find(|s| !s.is_empty()).unwrap_or(original);
        let schema = t.get("inputSchema").map(Value::to_json).unwrap_or_else(|| String::from(r#"{"type":"object","properties":{}}"#));
        out.push(McpTool {
            tool: Tool {
                name: tool_name(server, original),
                label: format!("{title} ({server})"),
                description: format!("{} (from the {server} tool server)", t.str_of("description")).trim().into(),
                parameters: schema,
                risk: if read_only { Risk::Read } else { Risk::Run },
            },
            original: original.into(),
        });
    }
    (out, result.get("nextCursor").and_then(Value::as_str).filter(|c| !c.is_empty()).map(String::from))
}

/// A `tools/call` result as text for the model: its text parts (other parts named), and
/// whether the tool reported an error.
pub fn call_text(result: &Value) -> (String, bool) {
    let mut parts: Vec<String> = Vec::new();
    for c in result.get("content").and_then(Value::as_array).unwrap_or(&[]) {
        match c.str_of("type") {
            "text" => parts.push(c.str_of("text").into()),
            "resource" => {
                let r = c.get("resource");
                let text = r.map(|r| r.str_of("text")).unwrap_or("");
                parts.push(if text.is_empty() { format!("[resource {}]", r.map(|r| r.str_of("uri")).unwrap_or("")) } else { text.into() });
            }
            "resource_link" => parts.push(format!("[link {} {}]", c.str_of("name"), c.str_of("uri"))),
            other => parts.push(format!("[{other} {}]", c.str_of("mimeType"))),
        }
    }
    if parts.is_empty() { if let Some(s) = result.get("structuredContent") { parts.push(s.to_json()); } }
    (parts.join("\n"), result.get("isError").and_then(Value::as_bool) == Some(true))
}

/// One tool server.
pub struct McpClient<C: Connector> {
    /// The name its tools carry (`<name>__<tool>`).
    pub name: String,
    pub endpoint: Endpoint,
    pub key: String,
    pub connector: C,
    session: Option<String>,
    next_id: u64,
}

impl<C: Connector> McpClient<C> {
    pub fn new(name: &str, endpoint: Endpoint, key: &str, connector: C) -> Self {
        McpClient { name: name.into(), endpoint, key: key.into(), connector, session: None, next_id: 1 }
    }

    /// Posts one JSON-RPC message; for a request (`id`), its result.
    fn post(&mut self, body: &str, id: Option<u64>) -> Result<Value, String> {
        let mut t = self.connector.connect(&self.endpoint)?;
        let mut extra: Vec<(&str, &str)> = alloc::vec![("MCP-Protocol-Version", PROTOCOL)];
        if let Some(s) = &self.session { extra.push(("Mcp-Session-Id", s.as_str())); }
        let key = if self.key.is_empty() { None } else { Some(self.key.as_str()) };
        let path = if self.endpoint.base.is_empty() { "/" } else { "" };
        t.write_all(&self.endpoint.request_with("POST", path, Some(body), key, "application/json, text/event-stream", &extra))?;
        let mut r = Response::new();
        let mut buf = alloc::vec![0u8; 16 * 1024];
        let (mut whole, mut part) = (Vec::new(), Vec::new());
        let mut sse = Sse::new();
        let mut found: Option<Result<Value, String>> = None;
        loop {
            let n = t.read(&mut buf)?;
            if n == 0 { break; }
            part.clear();
            r.feed(&buf[..n], &mut part).map_err(|e| format!("The tool server's answer is malformed ({e:?})."))?;
            if r.has_head() && r.header("content-type").is_some_and(|c| c.contains("event-stream")) {
                // A stream may carry progress and other messages before the answer.
                if let Some(id) = id { sse.feed(&part, |d| { if found.is_none() { found = result_of(d, id); } }); }
                if found.is_some() { break; }
            } else {
                whole.extend_from_slice(&part);
            }
            if r.is_done() { break; }
        }
        if !r.has_head() { return Err(format!("{} closed the connection without answering.", self.endpoint.url())); }
        if let Some(s) = r.header("mcp-session-id") { self.session = Some(s.into()); }
        if r.status >= 400 {
            let text = String::from_utf8_lossy(&whole);
            return Err(format!("The tool server answered {}: {}", r.status, text.chars().take(200).collect::<String>().trim()));
        }
        let Some(id) = id else { return Ok(Value::Null) };
        if found.is_none() { sse.finish(|d| { if found.is_none() { found = result_of(d, id); } }); }
        if found.is_none() { found = result_of(&String::from_utf8_lossy(&whole), id); }
        found.unwrap_or_else(|| Err("The tool server's answer has no result.".into()))
    }

    fn request(&mut self, make: impl FnOnce(u64) -> String) -> Result<Value, String> {
        let id = self.next_id;
        self.next_id += 1;
        let body = make(id);
        self.post(&body, Some(id))
    }

    /// Opens the session: `initialize`, then the `initialized` notice.
    pub fn connect(&mut self) -> Result<String, String> {
        let r = self.request(initialize_body)?;
        self.post(&initialized_body(), None)?;
        let info = r.get("serverInfo");
        Ok(format!("{} {}", info.map(|i| i.str_of("name")).unwrap_or(""), info.map(|i| i.str_of("version")).unwrap_or("")).trim().into())
    }

    /// Every tool, following pages (at most 20).
    pub fn list_tools(&mut self) -> Result<Vec<McpTool>, String> {
        let mut all = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..20 {
            let c = cursor.clone();
            let r = self.request(|id| list_body(id, c.as_deref()))?;
            let (tools, next) = tools_from(&r, &self.name);
            all.extend(tools);
            match next { Some(n) => cursor = Some(n), None => break }
        }
        Ok(all)
    }

    /// Calls `original` (the server's name for the tool) with the model's arguments.
    pub fn call(&mut self, original: &str, arguments: &str) -> Result<(String, bool), String> {
        call_body(0, original, arguments)?; // the arguments must be a JSON object
        let r = self.request(|id| call_body(id, original, arguments).unwrap_or_default())?;
        Ok(call_text(&r))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::Transport;
    use alloc::{boxed::Box, rc::Rc, vec};
    use core::cell::RefCell;

    /// Answers each request with the next canned response, and keeps what was sent.
    struct Server { answers: Rc<RefCell<Vec<Vec<u8>>>>, sent: Rc<RefCell<Vec<String>>> }
    struct Conn { answer: Vec<u8>, at: usize, sent: Rc<RefCell<Vec<String>>> }
    impl Transport for Conn {
        fn write_all(&mut self, b: &[u8]) -> Result<(), String> { self.sent.borrow_mut().push(String::from_utf8_lossy(b).into()); Ok(()) }
        fn read(&mut self, out: &mut [u8]) -> Result<usize, String> {
            let n = (self.answer.len() - self.at).min(7).min(out.len());
            out[..n].copy_from_slice(&self.answer[self.at..self.at + n]);
            self.at += n;
            Ok(n)
        }
    }
    impl Connector for Server {
        fn connect(&mut self, _: &Endpoint) -> Result<Box<dyn Transport>, String> {
            let answer = self.answers.borrow_mut().remove(0);
            Ok(Box::new(Conn { answer, at: 0, sent: self.sent.clone() }))
        }
    }
    fn json(body: &str, extra: &str) -> Vec<u8> { format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n{extra}Content-Length: {}\r\n\r\n{body}", body.len()).into_bytes() }
    fn sse(events: &[&str]) -> Vec<u8> {
        let body: String = events.iter().map(|e| format!("event: message\ndata: {e}\n\n")).collect();
        format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\n\r\n{body}", body.len()).into_bytes()
    }

    #[test]
    fn talks_to_a_tool_server() {
        let answers = vec![
            json(r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"notes","version":"1.2"}}}"#, "Mcp-Session-Id: abc123\r\n"),
            b"HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\n\r\n".to_vec(),
            sse(&[
                r#"{"jsonrpc":"2.0","method":"notifications/progress","params":{}}"#,
                r#"{"jsonrpc":"2.0","id":2,"result":{"tools":[{"name":"search","description":"Find notes","inputSchema":{"type":"object","properties":{"q":{"type":"string"}}},"annotations":{"readOnlyHint":true}},{"name":"add.note","title":"Add a note","inputSchema":{"type":"object"}}]}}"#,
            ]),
            json(r#"{"jsonrpc":"2.0","id":3,"result":{"content":[{"type":"text","text":"2 notes found"},{"type":"image","mimeType":"image/png","data":"x"}]}}"#, ""),
            json(r#"{"jsonrpc":"2.0","id":4,"error":{"code":-32602,"message":"Unknown tool"}}"#, ""),
        ];
        let sent = Rc::new(RefCell::new(Vec::new()));
        let server = Server { answers: Rc::new(RefCell::new(answers)), sent: sent.clone() };
        let mut c = McpClient::new("notes", Endpoint::parse("http://127.0.0.1:9000/mcp").unwrap(), "", server);
        assert_eq!(c.connect().unwrap(), "notes 1.2");
        let tools = c.list_tools().unwrap();
        assert_eq!(tools.len(), 2);
        assert_eq!(tools[0].tool.name, "notes__search");
        assert_eq!(tools[0].tool.risk, Risk::Read);
        assert_eq!((tools[1].tool.name.as_str(), tools[1].original.as_str(), tools[1].tool.risk), ("notes__add_note", "add.note", Risk::Run));
        assert_eq!(c.call("search", r#"{"q":"x"}"#).unwrap(), ("2 notes found\n[image image/png]".into(), false));
        assert!(c.call("nope", "").unwrap_err().contains("Unknown tool"));
        let sent = sent.borrow();
        assert!(sent[0].starts_with("POST /mcp HTTP/1.1\r\n") && sent[0].contains("Accept: application/json, text/event-stream"));
        assert!(!sent[0].contains("Mcp-Session-Id"));
        assert!(sent[2].contains("Mcp-Session-Id: abc123") && sent[2].contains("\"tools/list\""));
    }
}
