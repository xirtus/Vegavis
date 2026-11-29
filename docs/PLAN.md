# Vegavis plan

**Vegavis** is SexOS's assistant: the chat app, model hub and agent layer above
[Zebra](https://github.com/xirtus/zebra), our pure-Rust LLM engine. It is native to
SexOS (no POSIX underneath, its own grants and services) and runs on any host for
development. The aim is not parity: it should be the best local AI desktop there is,
better than LM Studio, Jan, AnythingLLM, Bionic, Goose and Cline at what each does
best, and in one native app that looks like macOS and behaves like KDE Plasma.

Target machine: Alienware x17 R1 (i7-11800H, RTX 3070 Laptop 8 GB, Samsung NVMe).

## Shape

```
crates/vegavis-core   no_std + alloc, no deps: chats, the OpenAI-compatible client,
                      HTTP/1.1 + SSE, tools, the agent loop, chat files
crates/vegavis-hub    (V2) model catalogue, Hugging Face / mirrors, GGUF metadata,
                      resumable verified downloads, "fits on this machine" scoring
crates/vegavis-rag    (V3) document ingestion, chunking, embeddings index, citations
crates/vegavis-mcp    (V4) Model Context Protocol client (stdio over SexOS pipes,
                      streamable HTTP), tool discovery and consent
docs/                 this plan, the API contract, design notes
```

The SexOS program lives in xirtus/sexos as `apps/vegavis` (egui on `sex-egui`, built
for `x86_64-sex-std.json`) and takes these crates as a git dependency, the way Splicy
and Zebra are wired in. Everything below the window is host-tested here.

## Backends

One trait, `backend::Backend`, so the window never knows where answers come from:

| backend | when |
|---|---|
| HTTP to Zebra's OpenAI-compatible server (`zebra serve`, default `127.0.0.1:8080`) | now; Zebra's Z7 |
| HTTP to any OpenAI-compatible server: llama.cpp, Ollama, LM Studio, vLLM, Bionic, a cloud API with a key | now; the Mac's models over the LAN while the x17 grows its own |
| Zebra linked in-process (`zebra::session::Session::complete`, `zebra::chat::render`) | V2: no loopback socket, shared KV cache, zero-copy model mapping (Zebra Z4) |
| Several at once, routed per chat or per task (small fast model for titles and tool routing, big model for answers) | V5 |

API contract agreed with the Zebra thread (2026-11-29): `/v1/chat/completions` with SSE
streaming (`delta.content`, `delta.reasoning_content`, `delta.tool_calls`), finish
reasons `stop | length | tool_calls`, usage in the last chunk, `/v1/models`, later
`/v1/embeddings`. Zebra applies the GGUF's chat template and parses tool calls itself;
Vegavis also reads Hermes `<tool_call>` blocks from plain text for servers that don't.

## Stages

| stage | what | proof |
|---|---|---|
| **V1** | Core (this repo, done in the first PR): JSON, HTTP/1.1 + chunked + SSE, OpenAI chat client with streaming, reasoning split (`reasoning_content` and `<think>`), tool calls (API and text), the agent loop with consent gates and round limit, built-in tools (time, calculator, list / read / write file, open program), `.vegavis` chat files, foreign chat import, Markdown export. SexOS app: sidebar of chats, streaming Markdown messages, Stop, Regenerate, Edit and resend, model picker from `/v1/models`, per-chat system prompt and sampling, tool approval cards, Save / Save As / Open through Loom (KDE keys), chats kept automatically in Vegavis's own folder | host tests in CI; app on the x17 over the Tether, talking to `zebra serve` or the Mac's server |
| **V2** | **Model hub** (beats LM Studio's): search Hugging Face (and mirrors: hf-mirror, ModelScope, a LAN cache on the Mac) by name, family, size, licence; read each repo's GGUF files and quant list; show what fits the x17 (VRAM 8 GB + RAM, from Zebra's own memory estimate per quant and context length); resumable, parallel-range downloads with SHA-256 checks against the repo's LFS hashes, straight to sexfs via sexdrive lanes; a library of local models with metadata read from the GGUF in place (arch, params, context, template, licence); one click from "found" to "chatting"; Zebra in-process backend | download and run a 7-8B Q4_K_M on the x17 with no other machine involved |
| **V3** | **Documents and knowledge** (beats AnythingLLM): workspaces that own chats, files and settings; drag files from Loom (txt, md, pdf via Vellum's parser, docx via Assuit's engine, code); chunking by structure; embeddings from Zebra's `/v1/embeddings` (or in-process); a local vector index on sexfs (HNSW, no external DB); hybrid BM25 + vector retrieval with reranking; answers with numbered citations that open the source at the right page; whole-folder watch | ask questions of the SexOS source tree and the docs folder with correct citations |
| **V4** | **Agents and tools** (beats Goose and Cline): MCP client (stdio programs and streamable HTTP servers), tool discovery and per-tool consent stored per workspace; recipes (Goose) as files: a system prompt, tools, model and steps; a plan / act split (Cline): the model proposes a plan, the person approves, then it acts; checkpoints: every file the agent writes is snapshotted so a whole run can be undone; a coding agent over Quil projects (read, search, edit with diffs shown before applying, run Spindle commands through Collar grants); an append-only session event log (deepseek-harness) so runs can be replayed, forked and audited | fix a real bug in a SexOS crate from a description, with every change approved |
| **V5** | **Everywhere in SexOS** (no other desktop has this): a system-wide assistant on the Super panel (ask about the screen, the selection, a file in Loom); "Rewrite / Summarise / Translate / Explain" on any selected text in Quil, Assuit, Kaleidoscope through a Shell service; voice in and out (Bell mic + Zebra's Whisper-class model, TTS) with push-to-talk; Spindle `?` command that turns a sentence into a Qlue command line and asks before running; notifications and calendar (Date) as tools; model routing across backends | Andreas uses it daily on the x17 |
| **V6** | **Beyond one machine**: serve Vegavis's own OpenAI-compatible endpoint to the LAN (the x17 as a model server for the Mac and phone), a Paddler-style balancer across machines, Leeloo Multipass sign-in for shared workspaces, encrypted sync of chats | the Mac's editor uses the x17's GPU over the LAN |

Also on the list: images in and out (vision models through Zebra; image generation
later), structured outputs (JSON Schema / grammar sampling in Zebra), prompt library,
chat branching (a tree, not a list: edit any message and keep both futures),
speculative decoding settings, per-chat token and speed stats, benchmarks of local
models on the person's own prompts, accessibility (screen reader through `sex_app::a11y`).

## Rules it follows

- macOS look, KDE Plasma behaviour: KDE's shortcuts (Ctrl+N new chat, Ctrl+O open,
  Ctrl+S save, Ctrl+Shift+S save as, Ctrl+W close chat, Ctrl+F find, Ctrl+, settings),
  nothing text-only or primitive.
- Every document has working Save, Save As and Open through Loom.
- Nothing writes, runs or reaches the network on the model's say-so without the person's
  OK (once, or always for that tool in that workspace), and every action is logged.
- Native first: SexOS services (sexfs, sexdrive lanes, Shell, Collar grants), never a
  POSIX layer underneath. Host builds exist for development only.
- Proven on the x17 over the Tether OTA before anything x17-facing merges in sexos.

## References and licences

Vegavis's code is our own (GPL-3.0-only). Ideas, and where noted code, come from:

| project | licence | what we take |
|---|---|---|
| Goose (aaif-goose/goose) | Apache-2.0 | Rust agent architecture, MCP extensions, recipes, provider abstraction |
| Cline | Apache-2.0 | plan / act modes, diff-before-apply, checkpoints, per-action approval |
| deepseek-harness | MIT | append-only session event log with versioned migrations, plugin-shaped tools and providers |
| AnythingLLM | MIT | workspaces, document collector, citations, agent skills |
| Jan | check before borrowing code | local-first UX, model hub, threads, OpenAI-compatible local server |
| Bionic-GPT | Apache-2.0 | datasets mounted as files for the agent, team and audit model |
| LM Studio | proprietary | UX reference only (model search, fit estimate, download manager); no code |
| Hugging Face Hub API | public HTTP API | model search, file lists, LFS hashes |

MIT and Apache-2.0 code can be adapted into GPL-3 code with attribution (Apache-2.0
needs its NOTICE carried along).
