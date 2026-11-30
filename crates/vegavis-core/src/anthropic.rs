// SPDX-License-Identifier: GPL-3.0-only
//! The Anthropic Messages API (`POST /v1/messages`), for Claude and the servers that
//! speak it. Vegavis keeps one way of reading answers, so this module turns the
//! request into Anthropic's shape and each streamed event back into the OpenAI-style
//! chunk the [`crate::openai::Assembler`] already reads.
//!
//! Anthropic answers are blocks (text, thinking with a signature, tool use). The
//! translator hands the whole block list to the assembler at the end (`vegavis_blocks`,
//! kept in [`Message::blocks`]) and the next request sends it back unchanged, which
//! thinking with tools needs.
use crate::chat::{Chat, Message, Role};
use crate::json::{self, obj, Value};
use crate::tools::{Tool, ToolSpec};
use alloc::{format, string::String, vec::Vec};

/// The API version Vegavis speaks (`anthropic-version`).
pub const VERSION: &str = "2026-10-21";
/// Models think before they answer, so a request leaves room for both.
pub const MIN_MAX_TOKENS: u32 = 16_000;

/// The JSON body of `POST /v1/messages`. Sampling settings other than the stop
/// sequences are left out: this API version takes only its defaults.
pub fn request(chat: &Chat, tools: &[ToolSpec], extra: &[Tool], stream: bool) -> String {
    let mut o: Vec<(String, Value)> = Vec::new();
    o.push(("model".into(), chat.model.as_str().into()));
    let max = chat.sampling.max_tokens.map_or(32_000, |t| t.max(MIN_MAX_TOKENS));
    o.push(("max_tokens".into(), max.into()));
    let mut system: Vec<&str> = Vec::new();
    if !chat.system.trim().is_empty() { system.push(&chat.system); }
    system.extend(chat.messages.iter().filter(|m| m.role == Role::System && !m.content.trim().is_empty()).map(|m| m.content.as_str()));
    if !system.is_empty() { o.push(("system".into(), system.join("\n\n").as_str().into())); }
    o.push(("messages".into(), Value::Array(messages(&chat.messages))));
    if stream { o.push(("stream".into(), true.into())); }
    if !chat.sampling.effort.is_empty() { o.push(("output_config".into(), obj([("effort", chat.sampling.effort.as_str().into())]))); }
    if !chat.sampling.stop.is_empty() { o.push(("stop_sequences".into(), Value::Array(chat.sampling.stop.iter().map(|x| x.as_str().into()).collect()))); }
    let wire: Vec<Value> = tools.iter().map(ToolSpec::to_wire).chain(extra.iter().map(Tool::to_wire)).collect();
    if !wire.is_empty() { o.push(("tools".into(), Value::Array(wire.iter().map(tool).collect()))); }
    Value::Object(o).to_json()
}

/// An OpenAI tool (`{"type":"function","function":{..}}`) as Anthropic takes it.
fn tool(w: &Value) -> Value {
    let f = w.get("function").unwrap_or(w);
    let schema = f.get("parameters").cloned().unwrap_or_else(|| obj([("type", "object".into())]));
    obj([("name", f.str_of("name").into()), ("description", f.str_of("description").into()), ("input_schema", schema)])
}

fn text_block(t: &str) -> Value { obj([("type", "text".into()), ("text", t.into())]) }

/// The chat as Anthropic messages: tool results go back as the user's `tool_result`
/// blocks, and turns of the same role are joined (the API wants them alternating).
fn messages(list: &[Message]) -> Vec<Value> {
    let mut out: Vec<(Role, Vec<Value>)> = Vec::new();
    for m in list {
        let (role, blocks) = match m.role {
            Role::System => continue,
            Role::User => (Role::User, if m.content.is_empty() { Vec::new() } else { alloc::vec![text_block(&m.content)] }),
            Role::Tool => (Role::User, alloc::vec![obj([
                ("type", "tool_result".into()),
                ("tool_use_id", m.tool_call_id.as_str().into()),
                ("content", if m.content.is_empty() { "(no output)".into() } else { m.content.as_str().into() }),
            ])]),
            Role::Assistant => (Role::Assistant, match json::parse(&m.blocks) {
                Ok(Value::Array(b)) if !b.is_empty() => b,
                _ => {
                    let mut b = Vec::new();
                    if !m.content.is_empty() { b.push(text_block(&m.content)); }
                    for c in &m.tool_calls {
                        let input = json::parse(&c.arguments).ok().filter(|v| matches!(v, Value::Object(_))).unwrap_or(Value::Object(Vec::new()));
                        b.push(obj([("type", "tool_use".into()), ("id", c.id.as_str().into()), ("name", c.name.as_str().into()), ("input", input)]));
                    }
                    b
                }
            }),
        };
        if blocks.is_empty() { continue; }
        match out.last_mut() {
            Some((r, b)) if *r == role => b.extend(blocks),
            _ => out.push((role, blocks)),
        }
    }
    // The first turn must be the person's.
    if out.first().is_some_and(|(r, _)| *r == Role::Assistant) { out.insert(0, (Role::User, alloc::vec![text_block("(continue)")])); }
    out.into_iter().map(|(r, b)| obj([("role", r.name().into()), ("content", Value::Array(b))])).collect()
}

enum Block {
    Text(String),
    Thinking { text: String, signature: String },
    Tool { id: String, name: String, input: String, call: usize },
    /// Kept as it came (redacted thinking, server tool blocks).
    Other(Value),
}

impl Block {
    fn to_value(&self) -> Option<Value> {
        Some(match self {
            Block::Text(t) if t.is_empty() => return None,
            Block::Text(t) => text_block(t),
            Block::Thinking { text, signature } => obj([("type", "thinking".into()), ("thinking", text.as_str().into()), ("signature", signature.as_str().into())]),
            Block::Tool { id, name, input, .. } => {
                let input = json::parse(input).ok().filter(|v| matches!(v, Value::Object(_))).unwrap_or(Value::Object(Vec::new()));
                obj([("type", "tool_use".into()), ("id", id.as_str().into()), ("name", name.as_str().into()), ("input", input)])
            }
            Block::Other(v) => v.clone(),
        })
    }
}

/// Turns Anthropic's streamed events into OpenAI-style chunks, one event at a time.
#[derive(Default)]
pub struct Translator {
    blocks: Vec<(u64, Block)>,
    calls: usize,
    input_tokens: u64,
}

fn delta(d: Value) -> String { obj([("choices", Value::Array(alloc::vec![obj([("index", 0u64.into()), ("delta", d)])]))]).to_json() }

fn finish_reason(stop: &str) -> &str {
    match stop { "end_turn" | "stop_sequence" | "pause_turn" => "stop", "max_tokens" | "model_context_window_exceeded" => "length", "tool_use" => "tool_calls", other => other }
}

fn usage(prompt: u64, completion: u64) -> Value { obj([("prompt_tokens", prompt.into()), ("completion_tokens", completion.into())]) }

/// An Anthropic error body (`{"type":"error","error":{"type":..,"message":..}}`) as
/// one line for the person.
fn error_text(v: &Value) -> String {
    let e = v.get("error").unwrap_or(v);
    let (kind, msg) = (e.str_of("type"), e.str_of("message"));
    match (kind.is_empty(), msg.is_empty()) {
        (_, true) => e.to_json(),
        (true, false) => msg.into(),
        (false, false) => format!("{msg} ({kind})"),
    }
}

impl Translator {
    pub fn new() -> Translator { Translator::default() }

    fn block(&mut self, index: u64) -> Option<&mut Block> { self.blocks.iter_mut().find(|(i, _)| *i == index).map(|(_, b)| b) }

    /// One SSE `data:` payload; the chunks to hand on (none for pings).
    pub fn event(&mut self, data: &str) -> Vec<String> {
        let Ok(v) = json::parse(data.trim()) else { return alloc::vec![String::from(data)] };
        let index = v.get("index").and_then(Value::as_u64).unwrap_or(0);
        match v.str_of("type") {
            "message_start" => {
                let m = v.get("message");
                self.input_tokens = m.and_then(|m| m.get("usage")).map_or(0, input_tokens);
                let model = m.map(|m| m.str_of("model")).unwrap_or("");
                if model.is_empty() { Vec::new() } else { alloc::vec![obj([("model", model.into())]).to_json()] }
            }
            "content_block_start" => {
                let b = v.get("content_block").cloned().unwrap_or(Value::Null);
                match b.str_of("type") {
                    "text" => {
                        let t = String::from(b.str_of("text"));
                        let out = if t.is_empty() { Vec::new() } else { alloc::vec![delta(obj([("content", t.as_str().into())]))] };
                        self.blocks.push((index, Block::Text(t)));
                        out
                    }
                    "thinking" => {
                        let text = String::from(b.str_of("thinking"));
                        let out = if text.is_empty() { Vec::new() } else { alloc::vec![delta(obj([("reasoning_content", text.as_str().into())]))] };
                        self.blocks.push((index, Block::Thinking { text, signature: b.str_of("signature").into() }));
                        out
                    }
                    "tool_use" => {
                        let (id, name, call) = (String::from(b.str_of("id")), String::from(b.str_of("name")), self.calls);
                        self.calls += 1;
                        // A whole input in the start block (non-empty) is kept as the start.
                        let input = match b.get("input") { Some(Value::Object(o)) if !o.is_empty() => b.get("input").unwrap().to_json(), _ => String::new() };
                        let out = alloc::vec![delta(obj([("tool_calls", Value::Array(alloc::vec![obj([
                            ("index", (call as u64).into()), ("id", id.as_str().into()), ("type", "function".into()),
                            ("function", obj([("name", name.as_str().into()), ("arguments", input.as_str().into())])),
                        ])]))]))];
                        self.blocks.push((index, Block::Tool { id, name, input, call }));
                        out
                    }
                    _ => { self.blocks.push((index, Block::Other(b))); Vec::new() }
                }
            }
            "content_block_delta" => {
                let Some(d) = v.get("delta") else { return Vec::new() };
                let kind = String::from(d.str_of("type"));
                let Some(block) = self.block(index) else { return Vec::new() };
                match (kind.as_str(), block) {
                    ("text_delta", Block::Text(t)) => { let s = d.str_of("text"); t.push_str(s); alloc::vec![delta(obj([("content", s.into())]))] }
                    ("thinking_delta", Block::Thinking { text, .. }) => { let s = d.str_of("thinking"); text.push_str(s); alloc::vec![delta(obj([("reasoning_content", s.into())]))] }
                    ("signature_delta", Block::Thinking { signature, .. }) => { signature.push_str(d.str_of("signature")); Vec::new() }
                    ("input_json_delta", Block::Tool { input, call, .. }) => {
                        let s = d.str_of("partial_json");
                        input.push_str(s);
                        let call = *call as u64;
                        alloc::vec![delta(obj([("tool_calls", Value::Array(alloc::vec![obj([("index", call.into()), ("function", obj([("arguments", s.into())]))])]))]))]
                    }
                    _ => Vec::new(),
                }
            }
            "message_delta" => {
                let stop = v.get("delta").map(|d| d.str_of("stop_reason")).unwrap_or("");
                let u = v.get("usage");
                let prompt = u.map_or(0, input_tokens).max(self.input_tokens);
                let completion = u.and_then(|u| u.get("output_tokens")).and_then(Value::as_u64).unwrap_or(0);
                let mut choice: Vec<(String, Value)> = alloc::vec![("index".into(), 0u64.into()), ("delta".into(), Value::Object(Vec::new()))];
                if !stop.is_empty() { choice.push(("finish_reason".into(), finish_reason(stop).into())); }
                alloc::vec![obj([("choices", Value::Array(alloc::vec![Value::Object(choice)])), ("usage", usage(prompt, completion))]).to_json()]
            }
            "message_stop" => alloc::vec![self.blocks_chunk(), String::from("[DONE]")],
            "error" => alloc::vec![obj([("error", obj([("message", error_text(&v).as_str().into())]))]).to_json()],
            _ => Vec::new(),
        }
    }

    fn blocks_chunk(&self) -> String {
        let list: Vec<Value> = self.blocks.iter().filter_map(|(_, b)| b.to_value()).collect();
        obj([("vegavis_blocks", Value::Array(list))]).to_json()
    }
}

/// Prompt tokens, counting cached ones too.
fn input_tokens(u: &Value) -> u64 {
    ["input_tokens", "cache_read_input_tokens", "cache_creation_input_tokens"].iter().filter_map(|k| u.get(k).and_then(Value::as_u64)).sum()
}

/// A whole (non-streamed) answer, or an error body, as one OpenAI-style answer.
pub fn whole(body: &str) -> String {
    let Ok(v) = json::parse(body.trim()) else { return body.into() };
    if v.str_of("type") == "error" || v.get("error").is_some() {
        return obj([("error", obj([("message", error_text(&v).as_str().into())]))]).to_json();
    }
    let blocks = v.get("content").and_then(Value::as_array).unwrap_or(&[]);
    let (mut text, mut thought, mut calls) = (String::new(), String::new(), Vec::new());
    for b in blocks {
        match b.str_of("type") {
            "text" => text.push_str(b.str_of("text")),
            "thinking" => thought.push_str(b.str_of("thinking")),
            "tool_use" => calls.push(obj([
                ("id", b.str_of("id").into()), ("type", "function".into()),
                ("function", obj([("name", b.str_of("name").into()), ("arguments", b.get("input").map_or_else(|| String::from("{}"), Value::to_json).as_str().into())])),
            ])),
            _ => {}
        }
    }
    let mut message: Vec<(String, Value)> = alloc::vec![("content".into(), text.as_str().into())];
    if !thought.is_empty() { message.push(("reasoning_content".into(), thought.as_str().into())); }
    if !calls.is_empty() { message.push(("tool_calls".into(), Value::Array(calls))); }
    let u = v.get("usage");
    obj([
        ("model", v.str_of("model").into()),
        ("choices", Value::Array(alloc::vec![obj([("index", 0u64.into()), ("message", Value::Object(message)), ("finish_reason", finish_reason(v.str_of("stop_reason")).into())])])),
        ("usage", usage(u.map_or(0, input_tokens), u.and_then(|u| u.get("output_tokens")).and_then(Value::as_u64).unwrap_or(0))),
        ("vegavis_blocks", Value::Array(blocks.to_vec())),
    ]).to_json()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::ToolCall;
    use crate::openai::{Assembler, Finish};

    #[test]
    fn builds_requests() {
        let mut c = Chat::new();
        c.model = "claude-opus-5-5".into();
        c.sampling.temperature = Some(0.7);
        c.sampling.max_tokens = Some(4096);
        c.messages.push(Message::new(Role::User, "List my notes"));
        let mut a = Message::new(Role::Assistant, "Looking.");
        a.tool_calls.push(ToolCall { id: "toolu_1".into(), name: "list_files".into(), arguments: "{\"path\":\".\"}".into() });
        c.messages.push(a);
        c.messages.push(Message::tool_result("toolu_1", "a.md"));
        c.messages.push(Message::new(Role::User, "Thanks"));
        let body = request(&c, &crate::tools::BUILTIN[..1], &[], true);
        let v = json::parse(&body).unwrap();
        assert_eq!(v.get("max_tokens").and_then(Value::as_u64), Some(MIN_MAX_TOKENS as u64));
        assert!(v.get("temperature").is_none() && v.get("output_config").is_none());
        let mut c2 = c.clone();
        c2.sampling.effort = "max".into();
        let v2 = crate::json::parse(&request(&c2, &[], &[], true)).unwrap();
        assert_eq!(v2.get("output_config").map(|o| o.str_of("effort")), Some("max"));
        assert!(v.str_of("system").starts_with("You are Vegavis"));
        let m = v.get("messages").and_then(Value::as_array).unwrap();
        assert_eq!(m.len(), 3, "user, assistant, then tool result joined with the next question");
        assert_eq!(m[1].get("content").unwrap().at(1).unwrap().get("input").unwrap().str_of("path"), ".");
        let last = m[2].get("content").and_then(Value::as_array).unwrap();
        assert_eq!((last[0].str_of("type"), last[1].str_of("text")), ("tool_result", "Thanks"));
        let t = v.get("tools").unwrap().at(0).unwrap();
        assert!(t.get("input_schema").is_some() && t.get("function").is_none());
    }

    #[test]
    fn streams_into_the_assembler() {
        let events = [
            r#"{"type":"message_start","message":{"model":"claude-opus-5-5","usage":{"input_tokens":12,"cache_read_input_tokens":3}}}"#,
            r#"{"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":""}}"#,
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"Check files."}}"#,
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"sig=="}}"#,
            r#"{"type":"content_block_start","index":1,"content_block":{"type":"text","text":""}}"#,
            r#"{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"One moment."}}"#,
            r#"{"type":"ping"}"#,
            r#"{"type":"content_block_start","index":2,"content_block":{"type":"tool_use","id":"toolu_9","name":"read_file","input":{}}}"#,
            r#"{"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"{\"path\":"}}"#,
            r#"{"type":"content_block_delta","index":2,"delta":{"type":"input_json_delta","partial_json":"\"a.md\"}"}}"#,
            r#"{"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":40}}"#,
            r#"{"type":"message_stop"}"#,
        ];
        let (mut t, mut a) = (Translator::new(), Assembler::new());
        for e in events { for c in t.event(e) { a.event(&c); } }
        assert!(a.done);
        assert_eq!(a.model, "claude-opus-5-5");
        assert_eq!(a.message.content, "One moment.");
        assert_eq!(a.message.reasoning, "Check files.");
        assert_eq!(a.message.tool_calls, alloc::vec![ToolCall { id: "toolu_9".into(), name: "read_file".into(), arguments: "{\"path\":\"a.md\"}".into() }]);
        assert_eq!(a.finish, Some(Finish::ToolCalls));
        assert_eq!(a.usage.map(|u| (u.prompt, u.completion)), Some((15, 40)));
        // The blocks go back unchanged, signature and all.
        let mut c = Chat::new();
        c.messages.push(Message::new(Role::User, "hi"));
        c.messages.push(a.message.clone());
        let v = json::parse(&request(&c, &[], &[], false)).unwrap();
        let sent = v.get("messages").unwrap().at(1).unwrap().get("content").unwrap();
        assert_eq!(sent.at(0).unwrap().str_of("signature"), "sig==");
        assert_eq!(sent.at(2).unwrap().get("input").unwrap().str_of("path"), "a.md");
        // And survive a file.
        assert_eq!(Message::from_value(&a.message.to_file()).unwrap().blocks, a.message.blocks);
    }

    #[test]
    fn errors_and_whole_answers() {
        let mut a = Assembler::new();
        for c in Translator::new().event(r#"{"type":"error","error":{"type":"overloaded_error","message":"Overloaded"}}"#) { a.event(&c); }
        assert_eq!(a.error.as_deref(), Some("Overloaded (overloaded_error)"));
        let mut a = Assembler::new();
        a.whole(&whole(r#"{"type":"error","error":{"type":"authentication_error","message":"invalid x-api-key"}}"#));
        assert!(a.error.unwrap().contains("invalid x-api-key"));
        let mut a = Assembler::new();
        a.whole(&whole(r#"{"model":"m","content":[{"type":"text","text":"Hi"}],"stop_reason":"end_turn","usage":{"input_tokens":2,"output_tokens":1}}"#));
        assert_eq!((a.message.content.as_str(), a.finish.clone()), ("Hi", Some(Finish::Stop)));
        assert!(a.message.blocks.contains("\"Hi\""));
    }
}
