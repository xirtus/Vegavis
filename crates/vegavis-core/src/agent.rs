// SPDX-License-Identifier: GPL-3.0-only
//! The agent loop, as in Goose and Cline: send the chat, take the answer, and while the
//! answer calls tools, run them (asking the person first for anything that writes or
//! runs), add their results and send again, up to a round limit. This is the decision
//! logic only; the program does the sending and the running.
use crate::chat::{Chat, Message, ToolCall};
use crate::openai::{Assembler, Finish};
use crate::tools::{self, Risk};
use alloc::{format, string::String, vec::Vec};

/// Rounds of tool calls one question may take before Vegavis stops and asks.
pub const MAX_ROUNDS: u32 = 12;

#[derive(Clone, Debug, PartialEq)]
pub enum Gate {
    /// Runs now without asking.
    Run,
    /// Waits for the person's Allow (once, or always for this tool in this chat).
    Ask,
    /// Not a tool this chat has: answered with an error so the model can recover.
    Refuse(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pending { pub call: ToolCall, pub gate: Gate, pub risk: Risk }

#[derive(Clone, Debug, PartialEq)]
pub enum Next {
    /// The answer is final.
    Done,
    /// The answer was cut off at the token limit.
    Truncated,
    /// The server failed; the chat keeps what came in.
    Failed(String),
    /// Run these calls, then [`Turn::send_again`].
    Tools(Vec<Pending>),
    /// The round limit is reached; the person decides whether to go on.
    RoundLimit,
}

/// One question's run through the loop.
#[derive(Clone, Debug, Default)]
pub struct Turn {
    pub rounds: u32,
    /// Tools the person allowed for the rest of this chat.
    pub always: Vec<String>,
    /// Tools known only at run time (MCP servers'), offered with the chat's own.
    pub extra: Vec<tools::Tool>,
}

impl Turn {
    pub fn new() -> Turn { Turn::default() }

    /// The answer `a` is complete: keep it in the chat and say what follows.
    pub fn answered(&mut self, chat: &mut Chat, mut a: Assembler, now: u64) -> Next {
        a.end();
        let failed = a.error.take();
        let finish = a.finish.clone();
        let mut m = a.message;
        m.at = now;
        let calls = m.tool_calls.clone();
        if !(m.content.is_empty() && m.reasoning.is_empty() && calls.is_empty()) { chat.messages.push(m); }
        if let Some(e) = failed { return Next::Failed(e); }
        if calls.is_empty() {
            return if finish == Some(Finish::Length) { Next::Truncated } else { Next::Done };
        }
        self.rounds += 1;
        if self.rounds > MAX_ROUNDS {
            for c in &calls { chat.messages.push(Message::tool_result(&c.id, "Not run: the round limit was reached. Ask the person whether to continue.")); }
            return Next::RoundLimit;
        }
        Next::Tools(calls.into_iter().map(|call| self.gate(chat, call)).collect())
    }

    fn gate(&self, chat: &Chat, call: ToolCall) -> Pending {
        let risk = tools::find(&call.name).filter(|_| chat.tools.contains(&call.name)).map(|s| s.risk)
            .or_else(|| self.extra.iter().find(|t| t.name == call.name).map(|t| t.risk));
        let Some(risk) = risk else {
            let have: Vec<&str> = chat.tools.iter().map(String::as_str).chain(self.extra.iter().map(|t| t.name.as_str())).collect();
            let why = format!("There is no tool named '{}' in this chat. Tools: {}.", call.name, have.join(", "));
            return Pending { call, gate: Gate::Refuse(why), risk: Risk::Pure };
        };
        let gate = if risk.asks() && !self.always.contains(&call.name) { Gate::Ask } else { Gate::Run };
        Pending { call, gate, risk }
    }

    /// The person allowed `tool` for the rest of the chat.
    pub fn allow_always(&mut self, tool: &str) { if !self.always.iter().any(|t| t == tool) { self.always.push(tool.into()); } }

    /// A call's result (or why it didn't run) goes into the chat for the model to read.
    pub fn result(chat: &mut Chat, call_id: &str, text: &str, now: u64) {
        // Big results are cut so one file can't push the question out of the context.
        const MAX: usize = 48 * 1024;
        let mut t: String = if text.len() > MAX {
            let mut end = MAX;
            while !text.is_char_boundary(end) { end -= 1; }
            format!("{}\n[... cut: {} more bytes]", &text[..end], text.len() - end)
        } else { text.into() };
        if t.is_empty() { t = "(no output)".into(); }
        let mut m = Message::tool_result(call_id, &t);
        m.at = now;
        chat.messages.push(m);
    }

    /// Whether every call of the last assistant message has its result.
    pub fn all_answered(chat: &Chat) -> bool {
        let Some(pos) = chat.messages.iter().rposition(|m| !m.tool_calls.is_empty()) else { return true };
        chat.messages[pos].tool_calls.iter().all(|c| chat.messages[pos + 1..].iter().any(|m| m.tool_call_id == c.id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chat::Role;

    fn answer(json: &str) -> Assembler { let mut a = Assembler::new(); a.whole(json); a }

    #[test]
    fn loop_with_tools() {
        let mut chat = Chat::new();
        chat.tools = tools::default_set();
        chat.tools.retain(|t| t != "open_program");
        chat.messages.push(Message::new(Role::User, "Save the time to now.txt"));
        let mut turn = Turn::new();
        let a = answer(r#"{"choices":[{"message":{"role":"assistant","content":null,"tool_calls":[{"id":"a","type":"function","function":{"name":"current_time","arguments":"{}"}},{"id":"b","type":"function","function":{"name":"write_file","arguments":"{\"path\":\"now.txt\",\"content\":\"x\"}"}},{"id":"c","type":"function","function":{"name":"open_program","arguments":"{\"name\":\"quil\"}"}}]},"finish_reason":"tool_calls"}]}"#);
        let Next::Tools(p) = turn.answered(&mut chat, a, 1) else { panic!() };
        assert_eq!(p[0].gate, Gate::Run);
        assert_eq!(p[1].gate, Gate::Ask);
        assert!(matches!(p[2].gate, Gate::Refuse(_)));
        assert!(!Turn::all_answered(&chat));
        for x in &p { Turn::result(&mut chat, &x.call.id, "ok", 2); }
        assert!(Turn::all_answered(&chat));
        turn.allow_always("write_file");
        assert_eq!(turn.gate(&chat, p[1].call.clone()).gate, Gate::Run);
        let a = answer(r#"{"choices":[{"message":{"role":"assistant","content":"Done."},"finish_reason":"stop"}]}"#);
        assert_eq!(turn.answered(&mut chat, a, 3), Next::Done);
        assert_eq!(chat.messages.last().unwrap().content, "Done.");
        assert_eq!(chat.messages.len(), 1 + 1 + 3 + 1);
    }

    #[test]
    fn limits_and_errors() {
        let mut chat = Chat::new();
        chat.tools = tools::default_set();
        let mut turn = Turn { rounds: MAX_ROUNDS, ..Turn::default() };
        let a = answer(r#"{"choices":[{"message":{"content":"<tool_call>{\"name\":\"calculate\",\"arguments\":{\"expression\":\"1+1\"}}</tool_call>"},"finish_reason":"stop"}]}"#);
        assert_eq!(turn.answered(&mut chat, a, 0), Next::RoundLimit);
        assert!(Turn::all_answered(&chat));
        let a = answer(r#"{"error":"busy"}"#);
        assert_eq!(Turn::new().answered(&mut chat, a, 0), Next::Failed("busy".into()));
        let a = answer(r#"{"choices":[{"message":{"content":"Half"},"finish_reason":"length"}]}"#);
        assert_eq!(Turn::new().answered(&mut chat, a, 0), Next::Truncated);
        let mut c2 = Chat::new();
        let big = "x".repeat(100_000);
        Turn::result(&mut c2, "id", &big, 0);
        assert!(c2.messages[0].content.len() < 50_000 && c2.messages[0].content.ends_with("more bytes]"));
    }
}
