// SPDX-License-Identifier: GPL-3.0-only
//! A chat: who said what, the tool calls the model made and what they returned, and
//! the settings it runs with. The same shape is the OpenAI wire format's message and
//! Vegavis's chat file (`.vegavis`, see [`crate::file`]).
use crate::json::{obj, Value};
use alloc::{string::String, vec::Vec};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role { System, User, Assistant, Tool }

impl Role {
    pub fn name(self) -> &'static str {
        match self { Role::System => "system", Role::User => "user", Role::Assistant => "assistant", Role::Tool => "tool" }
    }
    pub fn from_name(s: &str) -> Option<Role> {
        Some(match s { "system" | "developer" => Role::System, "user" => Role::User, "assistant" => Role::Assistant, "tool" => Role::Tool, _ => return None })
    }
}

/// One call the model asked for: `arguments` is the JSON text it wrote.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct ToolCall { pub id: String, pub name: String, pub arguments: String }

#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub role: Role,
    pub content: String,
    /// The model's reasoning, when the server sends it apart (`reasoning_content`), or
    /// what it wrote inside `<think>`: shown folded, never sent back.
    pub reasoning: String,
    pub tool_calls: Vec<ToolCall>,
    /// For a [`Role::Tool`] message: the call it answers.
    pub tool_call_id: String,
    /// Seconds since 1970 when it was written (0 when unknown).
    pub at: u64,
    /// The answer exactly as an Anthropic-style server sent it (its `content` blocks as
    /// JSON, thinking signatures included), sent back unchanged to that kind of server;
    /// empty otherwise.
    pub blocks: String,
}

impl Message {
    pub fn new(role: Role, content: &str) -> Message {
        Message { role, content: content.into(), reasoning: String::new(), tool_calls: Vec::new(), tool_call_id: String::new(), at: 0, blocks: String::new() }
    }
    pub fn tool_result(call_id: &str, content: &str) -> Message {
        let mut m = Message::new(Role::Tool, content);
        m.tool_call_id = call_id.into();
        m
    }

    /// The message as the API takes it (reasoning left out).
    pub fn to_wire(&self) -> Value {
        let mut o: Vec<(String, Value)> = Vec::new();
        o.push(("role".into(), self.role.name().into()));
        // OpenAI wants content null on an assistant turn that only calls tools.
        let content = if self.content.is_empty() && !self.tool_calls.is_empty() { Value::Null } else { self.content.as_str().into() };
        o.push(("content".into(), content));
        if !self.tool_calls.is_empty() {
            let calls = self.tool_calls.iter().map(|c| obj([
                ("id", c.id.as_str().into()),
                ("type", "function".into()),
                ("function", obj([("name", c.name.as_str().into()), ("arguments", c.arguments.as_str().into())])),
            ])).collect::<Vec<_>>();
            o.push(("tool_calls".into(), calls.into()));
        }
        if self.role == Role::Tool { o.push(("tool_call_id".into(), self.tool_call_id.as_str().into())); }
        Value::Object(o)
    }

    /// The message with everything Vegavis keeps (reasoning and time too), for files.
    pub fn to_file(&self) -> Value {
        let mut v = self.to_wire();
        if let Value::Object(o) = &mut v {
            if !self.reasoning.is_empty() { o.push(("reasoning".into(), self.reasoning.as_str().into())); }
            if self.at != 0 { o.push(("at".into(), self.at.into())); }
            if let Ok(b) = crate::json::parse(&self.blocks) { o.push(("blocks".into(), b)); }
        }
        v
    }

    pub fn from_value(v: &Value) -> Option<Message> {
        let role = Role::from_name(v.str_of("role"))?;
        let content = match v.get("content") {
            Some(Value::String(s)) => s.clone(),
            // Content parts: keep the text ones.
            Some(Value::Array(parts)) => parts.iter().filter_map(|p| p.get("text").and_then(Value::as_str)).collect::<Vec<_>>().join(""),
            _ => String::new(),
        };
        let mut m = Message::new(role, &content);
        m.reasoning = v.str_of("reasoning").into();
        m.tool_call_id = v.str_of("tool_call_id").into();
        m.at = v.get("at").and_then(Value::as_u64).unwrap_or(0);
        if let Some(b) = v.get("blocks").filter(|b| b.as_array().is_some()) { m.blocks = b.to_json(); }
        if let Some(calls) = v.get("tool_calls").and_then(Value::as_array) {
            for c in calls {
                let f = c.get("function");
                m.tool_calls.push(ToolCall {
                    id: c.str_of("id").into(),
                    name: f.map(|f| f.str_of("name")).unwrap_or("").into(),
                    arguments: match f.and_then(|f| f.get("arguments")) {
                        Some(Value::String(s)) => s.clone(),
                        Some(other) => other.to_json(),
                        None => String::new(),
                    },
                });
            }
        }
        Some(m)
    }
}

/// How the model samples: OpenAI's names, sent only when set.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Sampling {
    pub temperature: Option<f32>,
    pub top_p: Option<f32>,
    pub max_tokens: Option<u32>,
    pub stop: Vec<String>,
    /// Zebra and llama.cpp extras (ignored by servers that don't know them).
    pub top_k: Option<u32>,
    pub min_p: Option<f32>,
    pub repeat_penalty: Option<f32>,
    pub seed: Option<u64>,
    /// How hard a thinking model works before answering: `low`, `medium`, `high` or
    /// `max` (sent as `reasoning_effort` / Anthropic's `output_config.effort`); empty
    /// leaves it to the server.
    pub effort: String,
}

/// The effort levels a chat can pick.
pub const EFFORTS: [&str; 4] = ["low", "medium", "high", "max"];

#[derive(Clone, Debug, PartialEq)]
pub struct Chat {
    pub title: String,
    /// The model id the server knows (`/v1/models`); empty asks for the server's default.
    pub model: String,
    /// The system prompt: who the assistant is in this chat.
    pub system: String,
    pub messages: Vec<Message>,
    pub sampling: Sampling,
    /// Names of the tools this chat may use ([`crate::tools`]).
    pub tools: Vec<String>,
    pub created: u64,
    /// The project folder the file tools work in (a path the person chose); empty for
    /// Vegavis's own space.
    pub project: String,
    /// The name of the provider (Settings) this chat asks; empty for the model server
    /// Vegavis found by itself (Zebra).
    pub provider: String,
    /// Kept at the top of the chat list.
    pub pinned: bool,
    /// The persona it started from (its name), if any.
    pub persona: String,
    /// Soma crafts (LoRA adapters) mounted for this chat. Zebra applies them per
    /// request; other servers ignore the field.
    pub crafts: Vec<CraftMount>,
}

/// One craft mounted on a chat: its verified content hash (what Zebra knows it by,
/// `blake3:…`), how strongly to apply it, and a name to show.
#[derive(Clone, Debug, PartialEq)]
pub struct CraftMount {
    pub id: String,
    pub scale: f32,
    pub name: String,
}

impl CraftMount {
    /// The request form Zebra reads: `{"id": HASH, "scale": S}`.
    pub fn to_wire(&self) -> Value {
        crate::json::obj([("id", self.id.as_str().into()), ("scale", self.scale.into())])
    }
    pub fn to_file(&self) -> Value {
        crate::json::obj([("id", self.id.as_str().into()), ("scale", self.scale.into()), ("name", self.name.as_str().into())])
    }
    pub fn from_value(v: &Value) -> Option<CraftMount> {
        let id = v.get("id").and_then(Value::as_str)?;
        if id.is_empty() { return None; }
        Some(CraftMount { id: id.into(), scale: v.get("scale").and_then(Value::as_f64).unwrap_or(1.0) as f32, name: v.str_of("name").into() })
    }
}

pub const DEFAULT_SYSTEM: &str = "You are Vegavis, the assistant built into SexOS. Answer clearly and briefly, use Markdown, and say when you are unsure. When a tool would help, call it.";

impl Chat {
    pub fn new() -> Chat {
        Chat { title: String::new(), model: String::new(), system: DEFAULT_SYSTEM.into(), messages: Vec::new(), sampling: Sampling::default(), tools: Vec::new(), created: 0, project: String::new(), provider: String::new(), pinned: false, persona: String::new(), crafts: Vec::new() }
    }

    /// A new chat with this one's settings and its messages up to and including
    /// `index`, to try another direction from there. A cut inside a tool round (calls
    /// without all their results) moves back to before that round.
    pub fn fork(&self, index: usize) -> Chat {
        let mut c = self.clone();
        c.messages.truncate(index.saturating_add(1).min(self.messages.len()));
        // The newest assistant turn that called tools needs every result after it.
        while let Some(at) = c.messages.iter().rposition(|m| !m.tool_calls.is_empty()) {
            let answered = c.messages[at].tool_calls.iter().all(|t| c.messages[at + 1..].iter().any(|m| m.tool_call_id == t.id));
            if answered { break; }
            c.messages.truncate(at);
        }
        c.title = alloc::format!("{} (branch)", self.display_title());
        c.pinned = false;
        c
    }

    /// The title to show: the chosen one, or the first words of the first question.
    pub fn display_title(&self) -> String {
        if !self.title.is_empty() { return self.title.clone(); }
        match self.messages.iter().find(|m| m.role == Role::User) {
            Some(m) => title_from(&m.content),
            None => "New Chat".into(),
        }
    }

    /// The messages to send: the system prompt first, then the whole chat.
    pub fn wire_messages(&self) -> Vec<Value> {
        let mut v = Vec::with_capacity(self.messages.len() + 1);
        if !self.system.is_empty() { v.push(Message::new(Role::System, &self.system).to_wire()); }
        v.extend(self.messages.iter().filter(|m| m.role != Role::System).map(Message::to_wire));
        v
    }
}

impl Default for Chat { fn default() -> Self { Chat::new() } }

/// The first line of `text`, cut at a word near 40 characters.
pub fn title_from(text: &str) -> String {
    let line = text.trim().lines().next().unwrap_or("").trim();
    if line.chars().count() <= 40 { return line.into(); }
    let cut: String = line.chars().take(40).collect();
    let at = cut.rfind(' ').filter(|i| *i > 20).unwrap_or(cut.len());
    let mut t: String = cut[..at].trim_end().into();
    t.push('\u{2026}');
    t
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::parse;

    #[test]
    fn forks_at_a_clean_point() {
        let mut c = Chat::new();
        c.title = "Plan".into();
        c.pinned = true;
        c.messages.push(Message::new(Role::User, "a"));
        let mut call = Message::new(Role::Assistant, "");
        call.tool_calls.push(ToolCall { id: "t1".into(), name: "calculate".into(), arguments: "{}".into() });
        call.tool_calls.push(ToolCall { id: "t2".into(), name: "calculate".into(), arguments: "{}".into() });
        c.messages.push(call);
        c.messages.push(Message::tool_result("t1", "1"));
        c.messages.push(Message::tool_result("t2", "2"));
        c.messages.push(Message::new(Role::Assistant, "done"));
        assert_eq!(c.fork(4).messages.len(), 5);
        assert_eq!(c.fork(3).messages.len(), 4);
        // Between the two results: back to before the calls.
        assert_eq!(c.fork(2).messages.len(), 1);
        let f = c.fork(0);
        assert_eq!((f.title.as_str(), f.pinned, f.messages.len()), ("Plan (branch)", false, 1));
    }

    #[test]
    fn wire_form() {
        let mut a = Message::new(Role::Assistant, "");
        a.tool_calls.push(ToolCall { id: "c1".into(), name: "now".into(), arguments: "{}".into() });
        assert_eq!(a.to_wire().to_json(), r#"{"role":"assistant","content":null,"tool_calls":[{"id":"c1","type":"function","function":{"name":"now","arguments":"{}"}}]}"#);
        let t = Message::tool_result("c1", "12:00");
        assert_eq!(t.to_wire().to_json(), r#"{"role":"tool","content":"12:00","tool_call_id":"c1"}"#);
        assert_eq!(Message::from_value(&parse(&a.to_wire().to_json()).unwrap()).unwrap(), a);
    }

    #[test]
    fn titles() {
        assert_eq!(title_from("  How do I graft a program?\nmore"), "How do I graft a program?");
        assert_eq!(title_from("Explain the difference between a microkernel and a monolithic kernel please"), "Explain the difference between a\u{2026}");
        let mut c = Chat::new();
        assert_eq!(c.display_title(), "New Chat");
        c.messages.push(Message::new(Role::User, "hello"));
        assert_eq!(c.display_title(), "hello");
        assert_eq!(c.wire_messages().len(), 2);
    }
}
