// SPDX-License-Identifier: GPL-3.0-only
//! Personas: saved starting points for a chat (like LM Studio's presets and Bionic's
//! agents): who the assistant is, which model and provider, how hard it thinks, and
//! which tools it may use. A new chat from a persona copies them; the soul and memory
//! still come first, so it is the same Vegavis wearing a hat.
use crate::chat::Chat;
use crate::json::{obj, Value};
use alloc::{string::String, vec::Vec};

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Persona {
    pub name: String,
    /// The system prompt (who to be in these chats).
    pub system: String,
    /// Empty: the model new chats start with.
    pub model: String,
    pub provider: String,
    /// low/medium/high/max, or empty.
    pub effort: String,
    /// Tool names; empty means the usual ones.
    pub tools: Vec<String>,
}

/// The personas a new install starts with; the person edits or prunes them.
pub fn defaults() -> Vec<Persona> {
    let p = |name: &str, system: &str, effort: &str| Persona { name: name.into(), system: system.into(), effort: effort.into(), ..Persona::default() };
    alloc::vec![
        p("Coder", "You are a careful senior engineer. Read the code before changing it, make the smallest change that works, explain it briefly, and say how to check it.", "high"),
        p("Researcher", "You research questions on the web. Search, read the best sources, compare them, and answer with what is known, what is uncertain, and links to the sources.", "high"),
        p("Writer", "You are an editor. Keep the author's voice, make it clear and short, and point out anything that is unclear or wrong.", ""),
    ]
}

impl Persona {
    /// Puts this persona on a new chat.
    pub fn apply(&self, chat: &mut Chat) {
        if !self.system.trim().is_empty() { chat.system = self.system.clone(); }
        if !self.model.is_empty() { chat.model = self.model.clone(); chat.provider = self.provider.clone(); }
        if !self.effort.is_empty() { chat.sampling.effort = self.effort.clone(); }
        if !self.tools.is_empty() { chat.tools = self.tools.clone(); }
        chat.persona = self.name.clone();
    }

    pub fn to_value(&self) -> Value {
        obj([
            ("name", self.name.as_str().into()), ("system", self.system.as_str().into()), ("model", self.model.as_str().into()),
            ("provider", self.provider.as_str().into()), ("effort", self.effort.as_str().into()),
            ("tools", Value::Array(self.tools.iter().map(|t| t.as_str().into()).collect())),
        ])
    }

    pub fn from_value(v: &Value) -> Option<Persona> {
        let p = Persona {
            name: v.str_of("name").trim().into(), system: v.str_of("system").into(), model: v.str_of("model").into(),
            provider: v.str_of("provider").into(), effort: v.str_of("effort").into(),
            tools: v.get("tools").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect()).unwrap_or_default(),
        };
        (!p.name.is_empty()).then_some(p)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn personas_set_up_a_chat() {
        let mut c = Chat::new();
        let mut coder = defaults().remove(0);
        coder.model = "qwen3-coder".into();
        coder.apply(&mut c);
        assert_eq!((c.persona.as_str(), c.model.as_str(), c.sampling.effort.as_str()), ("Coder", "qwen3-coder", "high"));
        assert!(c.system.contains("senior engineer"));
        let back = Persona::from_value(&crate::json::parse(&coder.to_value().to_json()).unwrap()).unwrap();
        assert_eq!(back, coder);
        assert!(Persona::from_value(&crate::json::parse("{\"name\":\" \"}").unwrap()).is_none());
    }
}
