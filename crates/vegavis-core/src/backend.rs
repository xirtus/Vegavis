// SPDX-License-Identifier: GPL-3.0-only
//! Where answers come from. A [`Backend`] takes a chat request and streams back the
//! `data:` payloads of the OpenAI wire format; [`HttpBackend`] does it over any byte
//! [`Transport`] (SexOS TCP or TLS, `std::net`, a test double). Zebra linked into the
//! program (its in-process Session API) fits the same trait, so the window never knows
//! which one it talks to.
use crate::http::{Endpoint, Response};
use crate::anthropic::Translator;
use crate::openai::{parse_models, ModelInfo, Sse};
use crate::provider::Kind;
use alloc::{boxed::Box, format, string::String, vec::Vec};

/// A connection's bytes, both ways.
pub trait Transport {
    fn write_all(&mut self, bytes: &[u8]) -> Result<(), String>;
    /// Reads some bytes; Ok(0) when the peer closed.
    fn read(&mut self, out: &mut [u8]) -> Result<usize, String>;
}

/// Opens connections to an endpoint.
pub trait Connector {
    fn connect(&mut self, endpoint: &Endpoint) -> Result<Box<dyn Transport>, String>;
}

/// What the sink says after each payload: keep going, or stop (the person pressed Stop).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow { More, Stop }

pub trait Backend {
    /// Sends `body` (a `/chat/completions` request) and feeds each streamed `data:`
    /// payload, or the whole answer when the server doesn't stream, to `sink`.
    fn chat(&mut self, body: &str, sink: &mut dyn FnMut(&str) -> Flow) -> Result<(), String>;
    /// The models the backend offers.
    fn models(&mut self) -> Result<Vec<ModelInfo>, String>;
}

pub struct HttpBackend<C: Connector> {
    pub endpoint: Endpoint,
    pub key: String,
    pub connector: C,
    /// Which API the server speaks; Anthropic answers are translated as they arrive.
    pub kind: Kind,
}

impl<C: Connector> HttpBackend<C> {
    pub fn new(endpoint: Endpoint, key: &str, connector: C) -> Self { HttpBackend { endpoint, key: key.into(), connector, kind: Kind::OpenAi } }
    pub fn with_kind(mut self, kind: Kind) -> Self { self.kind = kind; self }

    fn exchange(&mut self, method: &str, path: &str, body: Option<&str>, stream: bool, on_body: &mut dyn FnMut(&Response, &[u8]) -> Flow) -> Result<Response, String> {
        let mut t = self.connector.connect(&self.endpoint)?;
        let accept = if stream { "text/event-stream" } else { "application/json" };
        let bytes = match self.kind {
            Kind::OpenAi => self.endpoint.request(method, path, body, Some(self.key.as_str()), stream),
            Kind::Anthropic => self.endpoint.request_with(method, path, body, None, accept, &[("x-api-key", self.key.as_str()), ("anthropic-version", crate::anthropic::VERSION)]),
        };
        t.write_all(&bytes)?;
        let mut r = Response::new();
        let mut buf = alloc::vec![0u8; 16 * 1024];
        let mut part = Vec::new();
        loop {
            let n = t.read(&mut buf)?;
            if n == 0 {
                // A body cut short (Content-Length or chunks unfinished) is an error, not
                // a finished answer; what arrived so far was already handed on.
                if r.has_head() && !r.end() { return Err(format!("{} closed the connection before the answer was complete.", self.endpoint.url())); }
                break;
            }
            part.clear();
            r.feed(&buf[..n], &mut part).map_err(|e| format!("The server's answer is malformed ({e:?})."))?;
            if r.has_head() && !part.is_empty() && on_body(&r, &part) == Flow::Stop { break; }
            if r.is_done() { break; }
        }
        if !r.has_head() { return Err(format!("{} closed the connection without answering.", self.endpoint.url())); }
        Ok(r)
    }
}

impl<C: Connector> Backend for HttpBackend<C> {
    fn chat(&mut self, body: &str, sink: &mut dyn FnMut(&str) -> Flow) -> Result<(), String> {
        let mut sse = Sse::new();
        let mut tr = Translator::new();
        let anthropic = self.kind == Kind::Anthropic;
        // Anthropic events become OpenAI-style chunks before the sink sees them.
        let mut feed = |d: &str, sink: &mut dyn FnMut(&str) -> Flow| -> Flow {
            if !anthropic { return sink(d); }
            for c in tr.event(d) { if sink(&c) == Flow::Stop { return Flow::Stop; } }
            Flow::More
        };
        let mut whole: Vec<u8> = Vec::new();
        let mut stopped = false;
        let mut streaming: Option<bool> = None;
        let path = if anthropic { "/messages" } else { "/chat/completions" };
        let r = self.exchange("POST", path, Some(body), true, &mut |r, bytes| {
            let is_sse = *streaming.get_or_insert_with(|| r.status < 300 && r.header("content-type").is_some_and(|c| c.contains("event-stream")));
            if !is_sse { whole.extend_from_slice(bytes); return Flow::More; }
            let mut flow = Flow::More;
            sse.feed(bytes, |d| { if flow == Flow::More { flow = feed(d, sink); } });
            if flow == Flow::Stop { stopped = true; }
            flow
        })?;
        if stopped { return Ok(()); }
        if streaming == Some(true) {
            sse.finish(|d| { feed(d, sink); });
            return Ok(());
        }
        let text = String::from_utf8_lossy(&whole);
        if r.status >= 400 && !text.trim_start().starts_with('{') {
            return Err(format!("The server answered {}: {}", r.status, text.chars().take(200).collect::<String>().trim()));
        }
        // A whole JSON answer (or a JSON error): the assembler reads either.
        if anthropic { sink(&crate::anthropic::whole(&text)); } else { sink(&text); }
        Ok(())
    }

    fn models(&mut self) -> Result<Vec<ModelInfo>, String> {
        let mut whole = Vec::new();
        let path = if self.kind == Kind::Anthropic { "/models?limit=1000" } else { "/models" };
        let r = self.exchange("GET", path, None, false, &mut |_, b| { whole.extend_from_slice(b); Flow::More })?;
        let text = String::from_utf8_lossy(&whole);
        if r.status >= 400 { return Err(format!("The server answered {} to the model list.", r.status)); }
        parse_models(&text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::openai::Assembler;
    use alloc::{rc::Rc, vec};
    use core::cell::RefCell;

    struct Fake { answer: Vec<u8>, at: usize, step: usize, sent: Rc<RefCell<Vec<u8>>> }
    impl Transport for Fake {
        fn write_all(&mut self, b: &[u8]) -> Result<(), String> { self.sent.borrow_mut().extend_from_slice(b); Ok(()) }
        fn read(&mut self, out: &mut [u8]) -> Result<usize, String> {
            let n = (self.answer.len() - self.at).min(self.step).min(out.len());
            out[..n].copy_from_slice(&self.answer[self.at..self.at + n]);
            self.at += n;
            Ok(n)
        }
    }
    struct Conn { answer: Vec<u8>, step: usize, sent: Rc<RefCell<Vec<u8>>> }
    impl Connector for Conn {
        fn connect(&mut self, _: &Endpoint) -> Result<Box<dyn Transport>, String> {
            Ok(Box::new(Fake { answer: self.answer.clone(), at: 0, step: self.step, sent: self.sent.clone() }))
        }
    }
    fn backend(answer: &[u8], step: usize) -> (HttpBackend<Conn>, Rc<RefCell<Vec<u8>>>) {
        let sent = Rc::new(RefCell::new(Vec::new()));
        (HttpBackend::new(Endpoint::parse("http://127.0.0.1:8080/v1").unwrap(), "", Conn { answer: answer.to_vec(), step, sent: sent.clone() }), sent)
    }

    #[test]
    fn streams_chunked_sse() {
        let mut wire = b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
        for part in ["data: {\"choices\":[{\"delta\":{\"content\":\"Hi\"}}]}\n\n", "data: {\"choices\":[{\"delta\":{\"content\":\" you\"}}]}\n\n", "data: [DONE]\n\n"] {
            wire.extend_from_slice(alloc::format!("{:x}\r\n{part}\r\n", part.len()).as_bytes());
        }
        wire.extend_from_slice(b"0\r\n\r\n");
        for step in [1, 5, 100, 10_000] {
            let (mut b, sent) = backend(&wire, step);
            let mut a = Assembler::new();
            b.chat("{}", &mut |d| { a.event(d); Flow::More }).unwrap();
            assert_eq!(a.message.content, "Hi you", "step {step}");
            assert!(a.done);
            assert!(sent.borrow().starts_with(b"POST /v1/chat/completions HTTP/1.1\r\n"));
        }
    }

    #[test]
    fn stop_and_plain_answers() {
        let wire: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"a\"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"b\"}}]}\n\n";
        let (mut b, _) = backend(wire, 7);
        let mut seen = vec![];
        b.chat("{}", &mut |d| { seen.push(String::from(d)); Flow::Stop }).unwrap();
        assert_eq!(seen.len(), 1);
        let wire: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 68\r\n\r\n{\"choices\":[{\"message\":{\"content\":\"whole\"},\"finish_reason\":\"stop\"}]}";
        let (mut b, _) = backend(wire, 9);
        let mut a = Assembler::new();
        b.chat("{}", &mut |d| { a.whole(d); Flow::More }).unwrap();
        assert_eq!(a.message.content, "whole");
        let (mut b, _) = backend(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 11\r\n\r\nupstream down", 64);
        assert!(b.chat("{}", &mut |_| Flow::More).unwrap_err().contains("502"));
        let (mut b, _) = backend(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: 9999\r\n\r\ndata: {\"choices\":[{\"delta\":{\"content\":\"a\"}}]}\n\n", 16);
        let mut got = 0;
        assert!(b.chat("{}", &mut |_| { got += 1; Flow::More }).unwrap_err().contains("before the answer was complete"));
        assert_eq!(got, 1);
        let (mut b, _) = backend(b"", 1);
        assert!(b.chat("{}", &mut |_| Flow::More).unwrap_err().contains("without answering"));
        let (mut b, _) = backend(b"HTTP/1.1 200 OK\r\nContent-Length: 28\r\n\r\n{\"data\":[{\"id\":\"zebra-3b\"}]}", 4);
        assert_eq!(b.models().unwrap()[0].id, "zebra-3b");
    }

    #[test]
    fn speaks_anthropic() {
        let wire: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\nevent: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"model\":\"claude-opus-5-5\",\"usage\":{\"input_tokens\":5}}}\n\nevent: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\nevent: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"Hello\"}}\n\nevent: message_delta\ndata: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":1}}\n\nevent: message_stop\ndata: {\"type\":\"message_stop\"}\n\n";
        let (b, sent) = backend(wire, 13);
        let mut b = b.with_kind(Kind::Anthropic);
        b.key = "sk-test".into();
        let mut a = Assembler::new();
        b.chat("{}", &mut |d| { a.event(d); Flow::More }).unwrap();
        assert_eq!(a.message.content, "Hello");
        assert!(a.done && a.message.blocks.contains("Hello"));
        let req = String::from_utf8(sent.borrow().clone()).unwrap();
        assert!(req.starts_with("POST /v1/messages HTTP/1.1\r\n"));
        assert!(req.contains("x-api-key: sk-test\r\n") && req.contains("anthropic-version: ") && !req.contains("Authorization"));
        let (b, _) = backend(b"HTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\nContent-Length: 86\r\n\r\n{\"type\":\"error\",\"error\":{\"type\":\"authentication_error\",\"message\":\"invalid x-api-key\"}}", 50);
        let mut a = Assembler::new();
        b.with_kind(Kind::Anthropic).chat("{}", &mut |d| { a.whole(d); Flow::More }).unwrap();
        assert!(a.error.unwrap().contains("invalid x-api-key"));
    }
}
