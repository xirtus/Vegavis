// SPDX-License-Identifier: GPL-3.0-only
//! Vegavis, the SexOS assistant: everything that isn't drawing or I/O.
//!
//! - [`chat`]: messages, tool calls, sampling settings, the chat itself.
//! - [`openai`]: the OpenAI-compatible API Zebra serves (and llama.cpp, Ollama, LM
//!   Studio, Bionic, vLLM, cloud services): requests, streamed events, model lists.
//! - [`http`]: HTTP/1.1 request bytes and an incremental response reader.
//! - [`tools`] and [`agent`]: the tools the model may call and the loop that runs them,
//!   asking the person before anything writes or runs.
//! - [`anthropic`] and [`provider`]: Anthropic's Messages API, and the providers a
//!   chat can pick (Zebra found by itself, other servers, cloud services).
//! - [`backend`]: where answers come from (HTTP to Zebra or any server; Zebra in-process later).
//! - [`edit`] and [`checkpoint`]: project work: exact edits, line diffs, text search,
//!   and rolling an answer's file changes back.
//! - [`soul`]: SOUL.md, IDENTITY.md, USER.md, INSTRUCTIONS.md and MEMORY.md, Muse-style.
//! - [`routine`]: standing goals that run on a schedule.
//! - [`persona`]: saved starting points for chats (system prompt, model, effort, tools).
//! - [`skills`]: SKILL.md skills (the Agent Skills format) for the model to load.
//! - [`mcp`]: a Model Context Protocol client (Streamable HTTP) for tool servers.
//! - [`lugosi`]: the Lugosi fleet control plane: its tools, and model servers on the mesh.
//! - [`vault`]: secrets the model can use (`{{secret NAME}}`) but never read.
//! - [`web`]: fetching pages, readable text from HTML, search results.
//! - [`voice`]: speech to text and back through the OpenAI audio API; WAV in and out.
//! - [`hub`]: GGUF models on Hugging Face: search, quantizations, whether they fit.
//! - [`file`]: `.vegavis` chat files, foreign chat exports, Markdown export.
//!
//! `no_std` + `alloc`, no dependencies: the SexOS program and host tests run the same
//! code. The plan is docs/vegavis/PLAN.md.
#![no_std]
extern crate alloc;
#[cfg(test)]
extern crate std;

pub mod agent;
pub mod anthropic;
pub mod backend;
pub mod chat;
pub mod checkpoint;
pub mod edit;
pub mod file;
pub mod http;
pub mod hub;
pub mod json;
pub mod lugosi;
pub mod mcp;
pub mod openai;
pub mod persona;
pub mod provider;
pub mod routine;
pub mod skills;
pub mod soul;
pub mod tools;
pub mod vault;
pub mod voice;
pub mod web;
