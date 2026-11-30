// SPDX-License-Identifier: GPL-3.0-only
//! Providers: where a chat's answers come from. Zebra on this computer is found by
//! itself; the person adds others (another local server, a computer on the network, a
//! cloud service) and each chat picks one. Two kinds of API cover them all: the
//! OpenAI-compatible one and Anthropic's Messages API.
use crate::chat::Chat;
use crate::tools::{Tool, ToolSpec};
use alloc::string::String;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Kind {
    /// `/chat/completions`: Zebra, llama.cpp, Ollama, LM Studio, vLLM, OpenAI,
    /// OpenRouter, Groq, Mistral, DeepSeek, Gemini's compatible endpoint, ...
    #[default]
    OpenAi,
    /// `/messages`: Claude.
    Anthropic,
}

impl Kind {
    pub fn name(self) -> &'static str { match self { Kind::OpenAi => "openai", Kind::Anthropic => "anthropic" } }
    pub fn from_name(s: &str) -> Kind { if s.eq_ignore_ascii_case("anthropic") { Kind::Anthropic } else { Kind::OpenAi } }
    /// What the person sees.
    pub fn label(self) -> &'static str { match self { Kind::OpenAi => "OpenAI-compatible", Kind::Anthropic => "Anthropic Messages" } }
    /// The kind an address most likely speaks.
    pub fn guess(url: &str) -> Kind { if url.contains("anthropic.com") { Kind::Anthropic } else { Kind::OpenAi } }
}

/// The request body for a chat, in the provider's shape.
pub fn chat_body(kind: Kind, chat: &Chat, tools: &[ToolSpec], extra: &[Tool], stream: bool) -> String {
    match kind {
        Kind::OpenAi => crate::openai::chat_request_with(chat, tools, extra, stream),
        Kind::Anthropic => crate::anthropic::request(chat, tools, extra, stream),
    }
}

/// A provider the person can add with one click; they paste a key where it needs one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Preset {
    pub name: &'static str,
    pub kind: Kind,
    pub url: &'static str,
    /// Whether it needs a key (cloud services do).
    pub key: bool,
}

pub const PRESETS: &[Preset] = &[
    Preset { name: "Anthropic", kind: Kind::Anthropic, url: "https://api.anthropic.com/v1", key: true },
    Preset { name: "OpenAI", kind: Kind::OpenAi, url: "https://api.openai.com/v1", key: true },
    Preset { name: "Google Gemini", kind: Kind::OpenAi, url: "https://generativelanguage.googleapis.com/v1beta/openai", key: true },
    Preset { name: "OpenRouter", kind: Kind::OpenAi, url: "https://openrouter.ai/api/v1", key: true },
    Preset { name: "Mistral", kind: Kind::OpenAi, url: "https://api.mistral.ai/v1", key: true },
    Preset { name: "DeepSeek", kind: Kind::OpenAi, url: "https://api.deepseek.com/v1", key: true },
    Preset { name: "Groq", kind: Kind::OpenAi, url: "https://api.groq.com/openai/v1", key: true },
    Preset { name: "Ollama", kind: Kind::OpenAi, url: "http://127.0.0.1:11434/v1", key: false },
    Preset { name: "LM Studio", kind: Kind::OpenAi, url: "http://127.0.0.1:1234/v1", key: false },
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_and_bodies() {
        assert_eq!(Kind::from_name(Kind::Anthropic.name()), Kind::Anthropic);
        assert_eq!(Kind::from_name("whatever"), Kind::OpenAi);
        assert_eq!(Kind::guess("https://api.anthropic.com/v1"), Kind::Anthropic);
        let mut c = Chat::new();
        c.model = "m".into();
        assert!(chat_body(Kind::OpenAi, &c, &[], &[], true).contains("\"stream_options\""));
        assert!(chat_body(Kind::Anthropic, &c, &[], &[], true).contains("\"max_tokens\""));
        assert!(PRESETS.iter().all(|p| crate::http::Endpoint::parse(p.url).is_some()));
    }
}
