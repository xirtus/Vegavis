# Vegavis

The assistant for [SexOS](https://github.com/xirtus/sexos): chats, a model hub, documents
and agents, above [Zebra](https://github.com/xirtus/zebra), our pure-Rust LLM engine.
It talks to Zebra (or any OpenAI-compatible server) and, on SexOS, will link Zebra in
the same program.

- `crates/vegavis-core`: `no_std` + `alloc`, no dependencies. Chats, the streaming
  OpenAI-compatible client over HTTP/1.1 and server-sent events, tool calls (the API's
  and Hermes `<tool_call>` text), the agent loop with consent gates, built-in tools,
  `.vegavis` chat files.
- The SexOS program is `apps/vegavis` in xirtus/sexos.

Plan and stages: [docs/PLAN.md](docs/PLAN.md).

```
cargo test
```

Licence: GPL-3.0-only.
