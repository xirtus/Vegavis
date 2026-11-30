// SPDX-License-Identifier: GPL-3.0-only
//! `vegavis` on a host terminal, the same core the SexOS app runs:
//!
//! ```text
//! vegavis models [URL]
//! vegavis chat [URL] [--model ID] [--tools] [--yes] [--save FILE] [--max-tokens N] PROMPT...
//! ```
//!
//! URL defaults to Zebra's `http://127.0.0.1:8080/v1` (`zebra serve`). With `--tools`
//! the model may call the built-in tools; the pure ones run at once, file tools work in
//! the current folder, and anything that writes or runs needs `--yes`.
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use vegavis_core::agent::{Gate, Next, Turn};
use vegavis_core::backend::{Backend, Connector, Flow, HttpBackend, Transport};
use vegavis_core::chat::{Chat, Message, Role};
use vegavis_core::http::Endpoint;
use vegavis_core::openai::{chat_request, Assembler};
use vegavis_core::{edit, file, tools};

struct Tcp(TcpStream);
impl Transport for Tcp {
    fn write_all(&mut self, b: &[u8]) -> Result<(), String> { self.0.write_all(b).map_err(|e| e.to_string()) }
    fn read(&mut self, out: &mut [u8]) -> Result<usize, String> { self.0.read(out).map_err(|e| e.to_string()) }
}
struct Net;
impl Connector for Net {
    fn connect(&mut self, e: &Endpoint) -> Result<Box<dyn Transport>, String> {
        if e.tls { return Err("https needs TLS; the host CLI speaks plain HTTP only.".into()); }
        let s = TcpStream::connect((e.host.as_str(), e.port)).map_err(|err| format!("Can't reach {}: {err}", e.url()))?;
        let _ = s.set_read_timeout(Some(Duration::from_secs(300)));
        Ok(Box::new(Tcp(s)))
    }
}

fn now() -> u64 { SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) }

/// `rel` inside `root`, refusing any path through a symbolic link (one could point
/// outside the folder the tools may use). `create`: the last parts may not exist yet.
fn confined(root: &std::path::Path, rel: &str, create: bool) -> Result<String, String> {
    let rel = tools::safe_path(rel)?;
    let mut at = root.canonicalize().map_err(|e| e.to_string())?;
    for part in rel.split('/').filter(|p| !p.is_empty()) {
        at.push(part);
        match std::fs::symlink_metadata(&at) {
            Ok(m) if m.file_type().is_symlink() => return Err(format!("{rel} goes through a link; file tools stay inside their folder.")),
            Ok(_) => {}
            Err(_) if create => break,
            Err(e) => return Err(format!("{rel}: {e}")),
        }
    }
    Ok(root.join(&rel).to_string_lossy().into_owned())
}

fn run_tool(name: &str, args: &str) -> String {
    let a = match tools::arguments(args) { Ok(a) => a, Err(e) => return e };
    let path = || confined(std::path::Path::new("."), a.str_of("path"), name == "write_file");
    match name {
        "current_time" => format!("Unix time {} (the host CLI has no time zone).", now()),
        "calculate" => match tools::calculate(a.str_of("expression")) { Ok(v) => tools::format_number(v), Err(e) => e },
        "list_folder" => match path() {
            Ok(p) => match std::fs::read_dir(&p) {
                Ok(d) => d.filter_map(|e| e.ok()).map(|e| { let dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false); format!("{}{}", e.file_name().to_string_lossy(), if dir { "/" } else { "" }) }).collect::<Vec<_>>().join("\n"),
                Err(e) => e.to_string(),
            },
            Err(e) => e,
        },
        "read_file" => match path() {
            Ok(p) => match std::fs::read(&p) { Ok(b) => String::from_utf8_lossy(&b[..b.len().min(64 * 1024)]).into_owned(), Err(e) => e.to_string() },
            Err(e) => e,
        },
        "write_file" => match path() {
            Ok(p) => match std::fs::write(&p, a.str_of("content")) { Ok(()) => format!("Wrote {p}."), Err(e) => e.to_string() },
            Err(e) => e,
        },
        "edit_file" => match path() {
            Ok(p) => match std::fs::read_to_string(&p) {
                Ok(before) => match edit::apply_edit(&before, a.str_of("old_text"), a.str_of("new_text"), a.get("replace_all").and_then(|v| v.as_bool()).unwrap_or(false)) {
                    Ok((after, _)) => match std::fs::write(&p, &after) { Ok(()) => edit::unified(&p, &edit::diff(&before, &after), 40), Err(e) => e.to_string() },
                    Err(e) => e,
                },
                Err(e) => e.to_string(),
            },
            Err(e) => e,
        },
        "search_files" => match confined(std::path::Path::new("."), a.str_of("path"), false) {
            Ok(p) => {
                let mut out = Vec::new();
                search_dir(std::path::Path::new(&p), a.str_of("pattern"), &mut out, &mut 0);
                if out.is_empty() { "No matches.".into() } else { out.join("\n") }
            }
            Err(e) => e,
        },
        other => format!("The host CLI can't run '{other}'."),
    }
}

/// `search_files` over a folder: at most 2,000 files and 200 hits, skipping build output.
fn search_dir(dir: &std::path::Path, pattern: &str, out: &mut Vec<String>, files: &mut usize) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        if out.len() >= 200 || *files >= 2000 { return; }
        let Ok(t) = e.file_type() else { continue };
        let name = e.file_name().to_string_lossy().into_owned();
        if t.is_symlink() { continue; }
        if t.is_dir() { if !edit::skip_folder(&name) { search_dir(&e.path(), pattern, out, files); } continue; }
        *files += 1;
        // Big files (databases, model weights) are skipped before they are read.
        if e.metadata().map_or(true, |m| m.len() > 1 << 20) { continue; }
        let Ok(bytes) = std::fs::read(e.path()) else { continue };
        if bytes.len() > 1 << 20 || bytes.contains(&0) { continue; }
        let text = String::from_utf8_lossy(&bytes);
        for h in edit::search(&text, pattern, 200 - out.len()) { out.push(format!("{}:{}: {}", e.path().display(), h.line, h.text)); }
    }
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = if args.is_empty() { String::from("help") } else { args.remove(0) };
    let url = if args.first().is_some_and(|a| a.contains("://") || a.contains(':') && !a.contains(' ')) { args.remove(0) } else { "http://127.0.0.1:8080/v1".into() };
    let Some(endpoint) = Endpoint::parse(&url) else { eprintln!("Not an address: {url}"); std::process::exit(2) };
    let key = std::env::var("VEGAVIS_API_KEY").unwrap_or_default();
    let mut backend = HttpBackend::new(endpoint, &key, Net);
    match cmd.as_str() {
        "models" => match backend.models() {
            Ok(m) => for x in m { println!("{}", x.id); },
            Err(e) => { eprintln!("{e}"); std::process::exit(1) }
        },
        "chat" => {
            let mut chat = Chat::new();
            let (mut with_tools, mut yes, mut save) = (false, false, None::<String>);
            let mut words = Vec::new();
            let mut it = args.into_iter();
            while let Some(a) = it.next() {
                match a.as_str() {
                    "--model" => chat.model = it.next().unwrap_or_default(),
                    "--tools" => with_tools = true,
                    "--yes" => yes = true,
                    "--save" => save = it.next(),
                    "--max-tokens" => chat.sampling.max_tokens = it.next().and_then(|n| n.parse().ok()),
                    "--temperature" => chat.sampling.temperature = it.next().and_then(|n| n.parse().ok()),
                    _ => words.push(a),
                }
            }
            if with_tools { chat.tools = tools::default_set(); }
            let mut q = Message::new(Role::User, &words.join(" "));
            q.at = now();
            chat.messages.push(q);
            let mut turn = Turn::new();
            if yes { for t in tools::BUILTIN { turn.allow_always(t.name); } }
            loop {
                let body = chat_request(&chat, &tools::specs_for(&chat.tools), true);
                let mut a = Assembler::new();
                let (mut said, mut thought) = (0usize, 0usize);
                let r = backend.chat(&body, &mut |d| {
                    a.event(d);
                    let m = &a.message;
                    if m.reasoning.len() > thought { eprint!("\x1b[2m{}\x1b[0m", &m.reasoning[thought..]); thought = m.reasoning.len(); }
                    if m.content.len() > said { print!("{}", &m.content[said..]); said = m.content.len(); }
                    let _ = std::io::stdout().flush();
                    Flow::More
                });
                if let Err(e) = r { eprintln!("\n{e}"); std::process::exit(1) }
                let usage = a.usage;
                match turn.answered(&mut chat, a, now()) {
                    Next::Tools(calls) => {
                        for p in calls {
                            let out = match p.gate {
                                Gate::Run => run_tool(&p.call.name, &p.call.arguments),
                                Gate::Ask => "The person declined (run the CLI with --yes to allow).".into(),
                                Gate::Refuse(why) => why,
                            };
                            eprintln!("\n[tool] {} -> {}", tools::describe(&p.call.name, &p.call.arguments), out.lines().next().unwrap_or(""));
                            Turn::result(&mut chat, &p.call.id, &out, now());
                        }
                    }
                    Next::Done | Next::Truncated | Next::RoundLimit => {
                        println!();
                        if let Some(u) = usage { eprintln!("[{} prompt + {} answer tokens]", u.prompt, u.completion); }
                        break;
                    }
                    Next::Failed(e) => { eprintln!("\n{e}"); std::process::exit(1) }
                }
            }
            if let Some(path) = save {
                if let Err(e) = std::fs::write(&path, file::save(&chat)) { eprintln!("Couldn't save {path}: {e}"); }
            }
        }
        _ => {
            println!("vegavis models [URL]\nvegavis chat [URL] [--model ID] [--tools] [--yes] [--save FILE] [--max-tokens N] [--temperature T] PROMPT...");
        }
    }
}

#[cfg(test)]
mod tests {
    #[cfg(unix)]
    #[test]
    fn links_stay_inside() {
        let base = std::env::temp_dir().join(format!("vegavis-confined-{}", std::process::id()));
        let root = base.join("root");
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(base.join("secret"), "x").unwrap();
        std::os::unix::fs::symlink(base.join("secret"), root.join("link")).unwrap();
        std::os::unix::fs::symlink(&base, root.join("sub/up")).unwrap();
        assert!(super::confined(&root, "link", false).is_err());
        assert!(super::confined(&root, "sub/up/secret", false).is_err());
        assert!(super::confined(&root, "sub/up/new.txt", true).is_err());
        assert!(super::confined(&root, "sub", false).is_ok());
        assert!(super::confined(&root, "sub/new.txt", true).is_ok());
        assert!(super::confined(&root, "../secret", false).is_err());
        let _ = std::fs::remove_dir_all(&base);
    }
}
