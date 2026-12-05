// SPDX-License-Identifier: GPL-3.0-only
//! Chat files. `.vegavis` is JSON (a version, the settings, every message with its tool
//! calls and reasoning), so a chat saved on the x17 opens anywhere and diffs cleanly.
//! Vegavis also opens OpenAI-style message lists (`[{"role":..}]` or `{"messages":[..]}`,
//! as Jan, LM Studio and most exporters write them) and exports Markdown.
use crate::chat::{Chat, Message, Role, Sampling};
use crate::json::{self, Value};
use alloc::{format, string::String, vec::Vec};

pub const EXTENSION: &str = "vegavis";
pub const VERSION: u64 = 1;

pub fn save(chat: &Chat) -> String {
    let mut o: Vec<(String, Value)> = alloc::vec![
        ("vegavis".into(), VERSION.into()),
        ("title".into(), chat.title.as_str().into()),
        ("model".into(), chat.model.as_str().into()),
        ("system".into(), chat.system.as_str().into()),
        ("created".into(), chat.created.into()),
        ("tools".into(), Value::Array(chat.tools.iter().map(|t| t.as_str().into()).collect())),
    ];
    if !chat.project.is_empty() { o.push(("project".into(), chat.project.as_str().into())); }
    if !chat.provider.is_empty() { o.push(("provider".into(), chat.provider.as_str().into())); }
    if chat.pinned { o.push(("pinned".into(), true.into())); }
    if !chat.persona.is_empty() { o.push(("persona".into(), chat.persona.as_str().into())); }
    if !chat.crafts.is_empty() { o.push(("crafts".into(), Value::Array(chat.crafts.iter().map(crate::chat::CraftMount::to_file).collect()))); }
    let s = &chat.sampling;
    let mut so: Vec<(String, Value)> = Vec::new();
    if let Some(v) = s.temperature { so.push(("temperature".into(), v.into())); }
    if let Some(v) = s.top_p { so.push(("top_p".into(), v.into())); }
    if let Some(v) = s.max_tokens { so.push(("max_tokens".into(), v.into())); }
    if let Some(v) = s.top_k { so.push(("top_k".into(), v.into())); }
    if let Some(v) = s.min_p { so.push(("min_p".into(), v.into())); }
    if let Some(v) = s.repeat_penalty { so.push(("repeat_penalty".into(), v.into())); }
    if let Some(v) = s.seed { so.push(("seed".into(), v.into())); }
    if !s.effort.is_empty() { so.push(("effort".into(), s.effort.as_str().into())); }
    if !s.stop.is_empty() { so.push(("stop".into(), Value::Array(s.stop.iter().map(|x| x.as_str().into()).collect()))); }
    o.push(("sampling".into(), Value::Object(so)));
    o.push(("messages".into(), Value::Array(chat.messages.iter().map(Message::to_file).collect())));
    // One message per line keeps saved chats readable and their diffs small.
    let mut out = Value::Object(o).to_json();
    out = out.replace("},{\"role\"", "},\n{\"role\"");
    out.push('\n');
    out
}

pub fn load(text: &str) -> Result<Chat, String> {
    let v = json::parse(text.trim_start_matches('\u{feff}')).map_err(|e| format!("This isn't a chat file ({} at byte {}).", e.what, e.at))?;
    let mut chat = Chat::new();
    let list = match &v {
        Value::Array(_) => { chat.system.clear(); &v }
        Value::Object(_) => {
            if let Some(n) = v.get("vegavis").and_then(Value::as_u64) {
                if n > VERSION { return Err(format!("This chat was saved by a newer Vegavis (format {n}).")); }
            }
            if v.get("system").is_some() { chat.system = v.str_of("system").into(); } else { chat.system.clear(); }
            chat.title = v.str_of("title").into();
            chat.model = v.str_of("model").into();
            chat.created = v.get("created").and_then(Value::as_u64).unwrap_or(0);
            chat.project = v.str_of("project").into();
            chat.provider = v.str_of("provider").into();
            chat.pinned = v.get("pinned").and_then(Value::as_bool).unwrap_or(false);
            chat.persona = v.str_of("persona").into();
            if let Some(c) = v.get("crafts").and_then(Value::as_array) { chat.crafts = c.iter().filter_map(crate::chat::CraftMount::from_value).collect(); }
            if let Some(t) = v.get("tools").and_then(Value::as_array) { chat.tools = t.iter().filter_map(|x| x.as_str().map(String::from)).collect(); }
            if let Some(s) = v.get("sampling") { chat.sampling = sampling(s); }
            v.get("messages").ok_or_else(|| String::from("This file has no messages."))?
        }
        _ => return Err("This isn't a chat file.".into()),
    };
    for m in list.as_array().ok_or_else(|| String::from("The messages aren't a list."))? {
        let msg = Message::from_value(m).ok_or_else(|| String::from("A message has no role Vegavis knows."))?;
        // A leading system message (exports) becomes the chat's system prompt.
        if msg.role == Role::System && chat.messages.is_empty() { chat.system = msg.content; continue; }
        chat.messages.push(msg);
    }
    Ok(chat)
}

fn sampling(v: &Value) -> Sampling {
    let f = |k: &str| v.get(k).and_then(Value::as_f64).map(|x| x as f32);
    let u = |k: &str| v.get(k).and_then(Value::as_u64);
    Sampling {
        temperature: f("temperature"), top_p: f("top_p"), max_tokens: u("max_tokens").map(|x| x as u32),
        top_k: u("top_k").map(|x| x as u32), min_p: f("min_p"), repeat_penalty: f("repeat_penalty"), seed: u("seed"),
        effort: v.str_of("effort").into(),
        stop: v.get("stop").and_then(Value::as_array).map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default(),
    }
}

/// The chat as a Markdown document (File > Export).
pub fn markdown(chat: &Chat) -> String {
    let mut out = format!("# {}\n\n", chat.display_title());
    if !chat.model.is_empty() { out.push_str(&format!("*Model: {}*\n\n", chat.model)); }
    for m in &chat.messages {
        match m.role {
            Role::User => out.push_str(&format!("## You\n\n{}\n\n", m.content.trim())),
            Role::Assistant => {
                out.push_str("## Vegavis\n\n");
                if !m.content.trim().is_empty() { out.push_str(m.content.trim()); out.push_str("\n\n"); }
                for c in &m.tool_calls { out.push_str(&format!("> Tool: `{}` `{}`\n\n", c.name, c.arguments)); }
            }
            Role::Tool => {
                let body: String = m.content.chars().take(2000).collect();
                out.push_str(&format!("```text\n{}\n```\n\n", body.trim_end()));
            }
            Role::System => {}
        }
    }
    out
}

/// A file name for the chat (Save As suggestion): its title, made safe.
pub fn suggested_name(chat: &Chat) -> String {
    let t = chat.display_title();
    let mut name: String = t.chars().filter(|c| !matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\u{2026}')).collect();
    name = String::from(name.trim());
    if name.is_empty() { name = "Chat".into(); }
    let name: String = name.chars().take(60).collect();
    format!("{name}.{EXTENSION}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::ToolCall;
    use alloc::vec;

    #[test]
    fn save_and_load() {
        let mut c = Chat::new();
        c.title = "Kernel notes".into();
        c.model = "qwen3-8b-q4_k_m".into();
        c.created = 1_795_000_000;
        c.tools = vec!["calculate".into()];
        c.sampling.temperature = Some(0.6);
        c.sampling.stop = vec!["</s>".into()];
        c.sampling.effort = "high".into();
        c.pinned = true;
        c.persona = "Coder".into();
        c.crafts = vec![crate::chat::CraftMount { id: "blake3:65af".into(), scale: 0.5, name: "rust-nostd".into() }];
        c.messages.push(Message::new(Role::User, "What is 2+2?\nThanks"));
        let mut a = Message::new(Role::Assistant, "");
        a.reasoning = "Use the calculator.".into();
        a.tool_calls.push(ToolCall { id: "c1".into(), name: "calculate".into(), arguments: "{\"expression\":\"2+2\"}".into() });
        a.at = 5;
        c.messages.push(a);
        c.messages.push(Message::tool_result("c1", "4"));
        c.messages.push(Message::new(Role::Assistant, "It's **4**."));
        let text = save(&c);
        assert!(text.contains("\n{\"role\""));
        assert_eq!(load(&text).unwrap(), c);
        let md = markdown(&c);
        assert!(md.starts_with("# Kernel notes\n\n*Model: qwen3-8b-q4_k_m*"));
        assert!(md.contains("## Vegavis\n\nIt's **4**."));
        assert_eq!(suggested_name(&c), "Kernel notes.vegavis");
    }

    #[test]
    fn foreign_files() {
        let c = load(r#"[{"role":"system","content":"S"},{"role":"user","content":[{"type":"text","text":"hi"}]},{"role":"assistant","content":"yo"}]"#).unwrap();
        assert_eq!((c.system.as_str(), c.messages.len(), c.messages[0].content.as_str()), ("S", 2, "hi"));
        let c = load(r#"{"messages":[{"role":"user","content":"q"}]}"#).unwrap();
        assert_eq!(c.system, "");
        assert!(load(r#"{"vegavis":9,"messages":[]}"#).unwrap_err().contains("newer"));
        assert!(load("not json").is_err());
        assert!(load(r#"[{"role":"wizard","content":"x"}]"#).is_err());
    }
}
