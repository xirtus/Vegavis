// SPDX-License-Identifier: GPL-3.0-only
//! The OpenAI-compatible API that Zebra serves (its stage Z7) and so do llama.cpp's
//! server, Ollama, LM Studio, vLLM, Bionic and the cloud services: the chat request,
//! the server-sent events of a streamed answer, and an [`Assembler`] that turns those
//! events into one assistant [`Message`] as they arrive.
use crate::chat::{Chat, Message, Role, ToolCall};
use crate::json::{self, obj, Value};
use crate::tools::ToolSpec;
use alloc::{string::String, vec::Vec};

/// The JSON body of `POST /v1/chat/completions`.
pub fn chat_request(chat: &Chat, tools: &[ToolSpec], stream: bool) -> String { chat_request_with(chat, tools, &[], stream) }

/// [`chat_request`] with tools known only at run time (MCP servers') added.
pub fn chat_request_with(chat: &Chat, tools: &[ToolSpec], extra: &[crate::tools::Tool], stream: bool) -> String {
    let mut o: Vec<(String, Value)> = Vec::new();
    if !chat.model.is_empty() { o.push(("model".into(), chat.model.as_str().into())); }
    o.push(("messages".into(), Value::Array(chat.wire_messages())));
    o.push(("stream".into(), stream.into()));
    if stream { o.push(("stream_options".into(), obj([("include_usage", true.into())]))); }
    let s = &chat.sampling;
    if let Some(t) = s.temperature { o.push(("temperature".into(), t.into())); }
    if let Some(t) = s.top_p { o.push(("top_p".into(), t.into())); }
    if let Some(t) = s.max_tokens { o.push(("max_tokens".into(), t.into())); }
    if let Some(t) = s.top_k { o.push(("top_k".into(), t.into())); }
    if let Some(t) = s.min_p { o.push(("min_p".into(), t.into())); }
    if let Some(t) = s.repeat_penalty { o.push(("repeat_penalty".into(), t.into())); }
    if let Some(t) = s.seed { o.push(("seed".into(), t.into())); }
    // OpenAI-style servers know low/medium/high.
    if !s.effort.is_empty() { o.push(("reasoning_effort".into(), (if s.effort == "max" { "high" } else { s.effort.as_str() }).into())); }
    if !s.stop.is_empty() { o.push(("stop".into(), Value::Array(s.stop.iter().map(|x| x.as_str().into()).collect()))); }
    // Zebra's per-request LoRA field; unknown fields are ignored by other servers.
    if !chat.crafts.is_empty() { o.push(("crafts".into(), Value::Array(chat.crafts.iter().map(crate::chat::CraftMount::to_wire).collect()))); }
    if !tools.is_empty() || !extra.is_empty() {
        o.push(("tools".into(), Value::Array(tools.iter().map(ToolSpec::to_wire).chain(extra.iter().map(crate::tools::Tool::to_wire)).collect())));
        o.push(("tool_choice".into(), "auto".into()));
    }
    Value::Object(o).to_json()
}

/// Splits a server-sent event stream into the `data:` payload of each event.
#[derive(Default, Debug)]
pub struct Sse { line: Vec<u8>, data: String, }

impl Sse {
    pub fn new() -> Sse { Sse::default() }
    /// Feeds body bytes; calls `event` with each event's data as it completes.
    pub fn feed(&mut self, bytes: &[u8], mut event: impl FnMut(&str)) {
        for &b in bytes {
            if b != b'\n' { self.line.push(b); continue; }
            if self.line.last() == Some(&b'\r') { self.line.pop(); }
            let line = core::mem::take(&mut self.line);
            if line.is_empty() {
                if !self.data.is_empty() { let d = core::mem::take(&mut self.data); event(&d); }
                continue;
            }
            let text = String::from_utf8_lossy(&line);
            if let Some(rest) = text.strip_prefix("data:") {
                if !self.data.is_empty() { self.data.push('\n'); }
                self.data.push_str(rest.strip_prefix(' ').unwrap_or(rest));
            }
            // `event:`, `id:`, `retry:` and `:` comments carry nothing Vegavis uses.
        }
    }
    /// The stream ended: an event without its blank line still counts.
    pub fn finish(&mut self, mut event: impl FnMut(&str)) {
        if !self.line.is_empty() { self.feed(b"\n", &mut event); }
        if !self.data.is_empty() { let d = core::mem::take(&mut self.data); event(&d); }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Usage { pub prompt: u64, pub completion: u64 }

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Finish { Stop, Length, ToolCalls, Other(String) }

/// What one streamed event changed, for the window to redraw.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Change { pub text: bool, pub reasoning: bool, pub tools: bool, pub done: bool }

/// Builds the assistant's message from streamed chunks (or one whole answer).
#[derive(Debug)]
pub struct Assembler {
    pub message: Message,
    pub finish: Option<Finish>,
    pub usage: Option<Usage>,
    pub error: Option<String>,
    pub model: String,
    /// Inside a `<think>` block the model wrote into its content.
    thinking: bool,
    /// The end of the content that may be the start of a `<think>` or `</think>` tag.
    held: String,
    pub done: bool,
}

impl Default for Assembler { fn default() -> Self { Assembler::new() } }

impl Assembler {
    pub fn new() -> Assembler {
        Assembler { message: Message::new(Role::Assistant, ""), finish: None, usage: None, error: None, model: String::new(), thinking: false, held: String::new(), done: false }
    }

    /// One SSE `data:` payload.
    pub fn event(&mut self, data: &str) -> Change {
        let data = data.trim();
        if data == "[DONE]" { self.end(); return Change { done: true, ..Change::default() }; }
        match json::parse(data) {
            Ok(v) => self.chunk(&v),
            Err(_) => { self.error = Some(alloc::format!("The server sent something that isn't JSON: {}", short(data))); Change::default() }
        }
    }

    /// A non-streamed answer (`stream: false`), or an error body.
    pub fn whole(&mut self, body: &str) -> Change {
        let mut c = match json::parse(body.trim()) {
            Ok(v) => self.chunk(&v),
            Err(_) => { self.error = Some(alloc::format!("The server's answer isn't JSON: {}", short(body))); Change::default() }
        };
        self.end();
        c.done = true;
        c
    }

    /// The stream is over: flush what was held back and pick up tool calls the model
    /// wrote as text.
    pub fn end(&mut self) {
        if self.done { return; }
        let held = core::mem::take(&mut self.held);
        if self.thinking { self.message.reasoning.push_str(&held); } else { self.message.content.push_str(&held); }
        if self.message.tool_calls.is_empty() {
            let (text, calls) = text_tool_calls(&self.message.content);
            if !calls.is_empty() {
                self.message.content = text;
                self.message.tool_calls = calls;
                if self.finish.is_none() || self.finish == Some(Finish::Stop) { self.finish = Some(Finish::ToolCalls); }
            }
        }
        for (i, c) in self.message.tool_calls.iter_mut().enumerate() {
            if c.id.is_empty() { c.id = alloc::format!("call_{i}"); }
            if c.arguments.trim().is_empty() { c.arguments = "{}".into(); }
        }
        self.message.content = String::from(self.message.content.trim_start_matches('\n'));
        self.done = true;
    }

    fn chunk(&mut self, v: &Value) -> Change {
        let mut change = Change::default();
        if let Some(e) = v.get("error") {
            let msg = match e { Value::String(s) => s.clone(), other => String::from(other.str_of("message")) };
            self.error = Some(if msg.is_empty() { e.to_json() } else { msg });
            return change;
        }
        if let Some(m) = v.get("model").and_then(Value::as_str) { if self.model.is_empty() { self.model = m.into(); } }
        // An Anthropic-style answer's own blocks (see crate::anthropic), kept to send back.
        if let Some(b) = v.get("vegavis_blocks") { self.message.blocks = b.to_json(); }
        if let Some(u) = v.get("usage").filter(|u| !u.is_null()) {
            self.usage = Some(Usage { prompt: u.get("prompt_tokens").and_then(Value::as_u64).unwrap_or(0), completion: u.get("completion_tokens").and_then(Value::as_u64).unwrap_or(0) });
        }
        let Some(choice) = v.get("choices").and_then(|c| c.at(0)) else { return change };
        // Streams carry `delta`, whole answers `message`.
        let part = choice.get("delta").or_else(|| choice.get("message"));
        if let Some(d) = part {
            for key in ["reasoning_content", "reasoning"] {
                if let Some(r) = d.get(key).and_then(Value::as_str) { if !r.is_empty() { self.message.reasoning.push_str(r); change.reasoning = true; } }
            }
            if let Some(t) = d.get("content").and_then(Value::as_str) {
                let (text, thought) = self.split_think(t);
                change.text |= text;
                change.reasoning |= thought;
            }
            if let Some(calls) = d.get("tool_calls").and_then(Value::as_array) {
                for (n, c) in calls.iter().enumerate() {
                    let i = c.get("index").and_then(Value::as_u64).map(|i| i as usize).unwrap_or(n);
                    while self.message.tool_calls.len() <= i { self.message.tool_calls.push(ToolCall::default()); }
                    let call = &mut self.message.tool_calls[i];
                    if let Some(id) = c.get("id").and_then(Value::as_str) { if !id.is_empty() { call.id = id.into(); } }
                    if let Some(f) = c.get("function") {
                        if let Some(nm) = f.get("name").and_then(Value::as_str) { call.name.push_str(nm); }
                        match f.get("arguments") {
                            Some(Value::String(a)) => call.arguments.push_str(a),
                            Some(Value::Object(_)) => call.arguments = f.get("arguments").unwrap().to_json(),
                            _ => {}
                        }
                    }
                    change.tools = true;
                }
            }
        }
        if let Some(f) = choice.get("finish_reason").and_then(Value::as_str) {
            self.finish = Some(match f { "stop" | "eos" => Finish::Stop, "length" => Finish::Length, "tool_calls" | "function_call" => Finish::ToolCalls, other => Finish::Other(other.into()) });
        }
        change
    }

    /// Routes content into the answer or, between `<think>` and `</think>`, into the
    /// reasoning, holding back a tail that may be half a tag.
    fn split_think(&mut self, t: &str) -> (bool, bool) {
        let mut s = core::mem::take(&mut self.held);
        s.push_str(t);
        let (mut text, mut thought) = (false, false);
        loop {
            let tag = if self.thinking { "</think>" } else { "<think>" };
            if let Some(i) = s.find(tag) {
                let (before, after) = (&s[..i], &s[i + tag.len()..]);
                if self.thinking { self.message.reasoning.push_str(before); thought |= !before.is_empty(); } else { self.message.content.push_str(before); text |= !before.is_empty(); }
                self.thinking = !self.thinking;
                s = String::from(after);
                continue;
            }
            // Keep back the longest tail that is a prefix of the tag.
            let keep = (1..tag.len()).rev().find(|n| s.len() >= *n && s.is_char_boundary(s.len() - n) && tag.starts_with(&s[s.len() - n..])).unwrap_or(0);
            let out = &s[..s.len() - keep];
            if self.thinking { self.message.reasoning.push_str(out); thought |= !out.is_empty(); } else { self.message.content.push_str(out); text |= !out.is_empty(); }
            self.held = String::from(&s[s.len() - keep..]);
            break;
        }
        (text, thought)
    }
}

fn short(s: &str) -> String { s.chars().take(160).collect() }

/// Tool calls a model wrote into its text instead of the API's field: Hermes / Qwen
/// `<tool_call>{"name":..,"arguments":{..}}</tool_call>` blocks. Returns the text
/// without them, and the calls.
pub fn text_tool_calls(content: &str) -> (String, Vec<ToolCall>) {
    let mut calls = Vec::new();
    let mut rest = content;
    let mut text = String::new();
    while let Some(i) = rest.find("<tool_call>") {
        let after = &rest[i + "<tool_call>".len()..];
        let Some(end) = after.find("</tool_call>") else { break };
        let Ok(v) = json::parse(after[..end].trim()) else { break };
        let name = v.str_of("name");
        if name.is_empty() { break; }
        let arguments = match v.get("arguments").or_else(|| v.get("parameters")) {
            Some(Value::String(s)) => s.clone(),
            Some(other) => other.to_json(),
            None => "{}".into(),
        };
        text.push_str(&rest[..i]);
        calls.push(ToolCall { id: String::new(), name: name.into(), arguments });
        rest = &after[end + "</tool_call>".len()..];
    }
    text.push_str(rest);
    if calls.is_empty() { return bare_tool_calls(text.trim()); }
    (String::from(text.trim()), calls)
}

/// Llama 3 style: the answer ends with bare `{"name":..,"parameters":{..}}` objects
/// (maybe after `<|python_tag|>` or in a ```json fence). Only objects at the very end
/// count, so JSON shown in the middle of an answer stays text.
fn bare_tool_calls(content: &str) -> (String, Vec<ToolCall>) {
    let mut calls = Vec::new();
    let mut end = content.len();
    loop {
        let tail = trim_tail(&content[..end]);
        if !tail.ends_with('}') { break; }
        let Some(start) = object_start(tail) else { break };
        let Ok(v) = json::parse(&tail[start..]) else { break };
        let name = v.str_of("name");
        let args = v.get("parameters").or_else(|| v.get("arguments"));
        let ok_args = matches!(args, Some(Value::Object(_)) | Some(Value::String(_)));
        if name.is_empty() || !ok_args || matches!(&v, Value::Object(o) if o.len() > 3) { break; }
        let arguments = match args { Some(Value::String(s)) => s.clone(), Some(other) => other.to_json(), None => "{}".into() };
        calls.insert(0, ToolCall { id: String::new(), name: name.into(), arguments });
        end = start;
        // Objects separated by `;` or `,` (several calls in one go).
        end = content[..end].trim_end().trim_end_matches([';', ',']).len();
    }
    if calls.is_empty() { return (String::from(content), calls); }
    (String::from(trim_tail(&content[..end]).trim()), calls)
}

/// `s` without trailing space, code fences, `<|python_tag|>` and end-of-turn marks.
fn trim_tail(s: &str) -> &str {
    let mut t = s.trim_end();
    loop {
        let before = t.len();
        for mark in ["```json", "```", "<|python_tag|>", "<|eom_id|>", "<|eot_id|>"] { t = t.strip_suffix(mark).unwrap_or(t).trim_end(); }
        if t.len() == before { return t; }
    }
}

/// Where the JSON object that ends `s` starts: the nearest `{` (walking back, at most
/// 64 of them) from which the rest of `s` parses as one object. Braces in the prose
/// before it don't matter.
fn object_start(s: &str) -> Option<usize> {
    let mut end = s.len();
    for _ in 0..64 {
        let i = s[..end].rfind('{')?;
        if matches!(json::parse(&s[i..]), Ok(Value::Object(_))) { return Some(i); }
        end = i;
    }
    None
}

/// A model the server offers (`GET /v1/models`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelInfo {
    pub id: String,
    pub owned_by: String,
    /// The context window in tokens when the server says (0 when it doesn't).
    pub context: u64,
}

/// The context window a model list entry gives, under whichever name the server uses
/// (OpenRouter, vLLM, LM Studio, llama.cpp's `meta`, Anthropic, Zebra).
fn context_of(m: &Value) -> u64 {
    ["context_length", "max_model_len", "max_context_length", "loaded_context_length", "max_input_tokens", "context_window"]
        .iter().find_map(|k| m.get(k).and_then(Value::as_u64))
        .or_else(|| m.get("meta").and_then(|x| x.get("n_ctx_train").or_else(|| x.get("n_ctx"))).and_then(Value::as_u64))
        .unwrap_or(0)
}

/// The tokens the chat fills after an answer (its prompt plus the answer), for the
/// context meter.
pub fn context_used(usage: Usage) -> u64 { usage.prompt + usage.completion }

pub fn parse_models(body: &str) -> Result<Vec<ModelInfo>, String> {
    let v = json::parse(body.trim()).map_err(|_| String::from("The server's model list isn't JSON."))?;
    // OpenAI: {"data":[{"id":..}]}; Ollama's own /api/tags: {"models":[{"name":..}]}.
    let list = v.get("data").or_else(|| v.get("models")).and_then(Value::as_array).ok_or_else(|| String::from("The server sent no model list."))?;
    Ok(list.iter().filter_map(|m| {
        let id = m.get("id").or_else(|| m.get("name")).and_then(Value::as_str)?;
        Some(ModelInfo { id: id.into(), owned_by: m.str_of("owned_by").into(), context: context_of(m) })
    }).collect())
}

#[cfg(test)]
mod tests {
    #[test]
    fn llama_bare_tool_calls() {
        let (t, c) = super::text_tool_calls("I'll need to call the delegate function.\n\n{\"name\":\"delegate\",\"parameters\":{\"task\":\"plan a trip\",\"persona\":\"\"}}");
        assert_eq!((t.as_str(), c.len(), c[0].name.as_str()), ("I'll need to call the delegate function.", 1, "delegate"));
        assert!(c[0].arguments.contains("plan a trip"));
        let (_, c) = super::text_tool_calls("<|python_tag|>{\"name\": \"calculate\", \"parameters\": {\"expression\": \"1+1\"}}; {\"name\": \"current_time\", \"parameters\": {}}");
        assert_eq!(c.iter().map(|c| c.name.as_str()).collect::<alloc::vec::Vec<_>>(), ["calculate", "current_time"]);
        let (_, c) = super::text_tool_calls("```json\n{\"name\": \"web_search\", \"arguments\": {\"query\": \"a }\"}}\n```");
        assert_eq!(c[0].arguments, "{\"query\":\"a }\"}");
        // JSON in the middle of an answer, or without parameters, stays text.
        assert!(super::text_tool_calls("Use {\"name\":\"x\",\"parameters\":{}} like this.").1.is_empty());
        assert!(super::text_tool_calls("{\"name\":\"Ada\",\"age\":36}").1.is_empty());
        // A lone brace in the prose before the call doesn't hide it.
        let (t, c) = super::text_tool_calls("I will search for the literal `{`.\n{\"name\":\"web_search\",\"parameters\":{\"query\":\"rust brace\"}}");
        assert_eq!((t.as_str(), c.len()), ("I will search for the literal `{`.", 1));
    }

    use super::*;
    use crate::chat::Sampling;
    use alloc::vec;

    fn run(events: &str, step: usize) -> Assembler {
        let mut sse = Sse::new();
        let mut a = Assembler::new();
        for c in events.as_bytes().chunks(step) { sse.feed(c, |d| { a.event(d); }); }
        sse.finish(|d| { a.event(d); });
        a.end();
        a
    }

    #[test]
    fn request_body() {
        let mut c = Chat::new();
        c.model = "qwen3-8b".into();
        c.system = "Be brief.".into();
        c.messages.push(Message::new(Role::User, "Hi"));
        c.sampling = Sampling { temperature: Some(0.7), max_tokens: Some(512), stop: vec!["###".into()], ..Sampling::default() };
        let body = chat_request(&c, &[], true);
        assert_eq!(body, r####"{"model":"qwen3-8b","messages":[{"role":"system","content":"Be brief."},{"role":"user","content":"Hi"}],"stream":true,"stream_options":{"include_usage":true},"temperature":0.7,"max_tokens":512,"stop":["###"]}"####);
        let mut c2 = Chat::new();
        c2.system.clear();
        c2.crafts.push(crate::chat::CraftMount { id: "blake3:65af".into(), scale: 0.5, name: "rust-nostd".into() });
        assert!(chat_request(&c2, &[], false).contains(r#""crafts":[{"id":"blake3:65af","scale":0.5}]"#));
    }

    #[test]
    fn streamed_text_any_split() {
        let events = "data: {\"model\":\"m\",\"choices\":[{\"delta\":{\"role\":\"assistant\"}}]}\n\n: keepalive\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"<think>hm\"}}]}\r\n\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"m</thi\"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"nk>\\n\\nHello \"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"world\"},\"finish_reason\":\"stop\"}]}\n\ndata: {\"choices\":[],\"usage\":{\"prompt_tokens\":9,\"completion_tokens\":4}}\n\ndata: [DONE]\n\n";
        for step in [1, 2, 3, 7, 64, 4096] {
            let a = run(events, step);
            assert_eq!(a.message.content, "Hello world", "step {step}");
            assert_eq!(a.message.reasoning, "hmm");
            assert_eq!(a.finish, Some(Finish::Stop));
            assert_eq!(a.usage, Some(Usage { prompt: 9, completion: 4 }));
            assert_eq!(a.model, "m");
            assert!(a.error.is_none());
        }
    }

    #[test]
    fn streamed_tool_calls() {
        let events = concat!(
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_a\",\"type\":\"function\",\"function\":{\"name\":\"read_file\",\"arguments\":\"\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"{\\\"path\\\":\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":0,\"function\":{\"arguments\":\"\\\"notes.md\\\"}\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"tool_calls\":[{\"index\":1,\"id\":\"call_b\",\"function\":{\"name\":\"now\"}}]}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: [DONE]\n\n");
        let a = run(events, 5);
        assert_eq!(a.finish, Some(Finish::ToolCalls));
        assert_eq!(a.message.tool_calls, vec![
            ToolCall { id: "call_a".into(), name: "read_file".into(), arguments: "{\"path\":\"notes.md\"}".into() },
            ToolCall { id: "call_b".into(), name: "now".into(), arguments: "{}".into() },
        ]);
    }

    #[test]
    fn tool_calls_written_as_text() {
        let mut a = Assembler::new();
        a.whole(r#"{"choices":[{"message":{"role":"assistant","content":"Let me look.\n<tool_call>\n{\"name\": \"list_folder\", \"arguments\": {\"path\": \"/\"}}\n</tool_call>"},"finish_reason":"stop"}]}"#);
        assert_eq!(a.message.content, "Let me look.");
        assert_eq!(a.message.tool_calls.len(), 1);
        assert_eq!(a.message.tool_calls[0].name, "list_folder");
        assert_eq!(a.message.tool_calls[0].arguments, r#"{"path":"/"}"#);
        assert_eq!(a.message.tool_calls[0].id, "call_0");
        assert_eq!(a.finish, Some(Finish::ToolCalls));
    }

    #[test]
    fn errors_and_models() {
        let mut a = Assembler::new();
        a.whole(r#"{"error":{"message":"model 'x' not found","type":"invalid_request_error"}}"#);
        assert_eq!(a.error.as_deref(), Some("model 'x' not found"));
        let mut a = Assembler::new();
        a.event("<html>");
        assert!(a.error.is_some());
        let m = parse_models(r#"{"object":"list","data":[{"id":"qwen3:8b","owned_by":"library"},{"id":"llama3.2"}]}"#).unwrap();
        assert_eq!(m.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["qwen3:8b", "llama3.2"]);
        assert_eq!(parse_models(r#"{"models":[{"name":"gemma3:4b"}]}"#).unwrap()[0].id, "gemma3:4b");
        assert_eq!(m[0].context, 0);
        let c = parse_models(r#"{"data":[{"id":"a","context_length":131072},{"id":"b","meta":{"n_ctx_train":32768}}]}"#).unwrap();
        assert_eq!((c[0].context, c[1].context), (131_072, 32_768));
        assert_eq!(context_used(Usage { prompt: 9, completion: 4 }), 13);
    }
}
