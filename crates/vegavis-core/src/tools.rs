// SPDX-License-Identifier: GPL-3.0-only
//! Tools the model may call, described the way the API takes them (a name, what it
//! does, a JSON Schema for its arguments), each with how much it can change. Like
//! Goose and Cline, nothing that writes, runs or reaches the network happens without
//! the person's OK unless they said "always" for that tool in this chat.
//!
//! The program runs the tools (it holds the grants); this module only describes them,
//! reads their arguments and does the pure ones ([`calculate`]).
use crate::json::{self, obj, Value};
use alloc::{format, string::String, vec::Vec};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Risk {
    /// Reads nothing outside the chat (a clock, arithmetic).
    Pure,
    /// Reads the person's files or the web.
    Read,
    /// Changes Vegavis's own soul, name or memory: runs at once, shown as a diff the
    /// person can undo.
    Own,
    /// Writes files or changes settings.
    Write,
    /// Starts programs or commands.
    Run,
}

impl Risk {
    /// Whether a call needs the person's OK before it runs.
    pub fn asks(self) -> bool { self >= Risk::Write }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolSpec {
    pub name: &'static str,
    /// The label the window shows ("Read a file").
    pub label: &'static str,
    pub description: &'static str,
    /// JSON Schema of the arguments, as JSON text.
    pub parameters: &'static str,
    pub risk: Risk,
}

impl ToolSpec {
    pub fn to_wire(&self) -> Value {
        let params = json::parse(self.parameters).unwrap_or(Value::Object(Vec::new()));
        obj([("type", "function".into()), ("function", obj([("name", self.name.into()), ("description", self.description.into()), ("parameters", params)]))])
    }
}

/// A tool known only at run time: an MCP server's, named `<server>__<tool>`. It
/// joins the built-in ones in a request and is gated by its risk like them.
#[derive(Clone, Debug, PartialEq)]
pub struct Tool {
    pub name: String,
    pub label: String,
    pub description: String,
    /// JSON Schema of the arguments, as JSON text.
    pub parameters: String,
    pub risk: Risk,
}

impl Tool {
    pub fn to_wire(&self) -> Value {
        let params = json::parse(&self.parameters).unwrap_or(Value::Object(Vec::new()));
        obj([("type", "function".into()), ("function", obj([("name", self.name.as_str().into()), ("description", self.description.as_str().into()), ("parameters", params)]))])
    }
}

/// Vegavis's own tools. MCP servers' tools join these in stage V4 (see docs/vegavis/PLAN.md).
pub const BUILTIN: &[ToolSpec] = &[
    ToolSpec {
        name: "current_time", label: "Check the time",
        description: "The current local date and time, and the day of the week.",
        parameters: r#"{"type":"object","properties":{}}"#, risk: Risk::Pure,
    },
    ToolSpec {
        name: "calculate", label: "Calculate",
        description: "Evaluates an arithmetic expression exactly as written: + - * / % ^, parentheses, and the functions sqrt, abs, ln, log10, sin, cos, tan, round, floor, ceil and the constants pi and e.",
        parameters: r#"{"type":"object","properties":{"expression":{"type":"string","description":"For example (3.5 + 2) * 4 ^ 2"}},"required":["expression"]}"#, risk: Risk::Pure,
    },
    ToolSpec {
        name: "list_folder", label: "List a folder",
        description: "Lists the files and folders in a folder of Vegavis's own space, or in a folder the person opened for this chat. Paths are relative to that folder; \"\" is its top.",
        parameters: r#"{"type":"object","properties":{"path":{"type":"string"}},"required":["path"]}"#, risk: Risk::Read,
    },
    ToolSpec {
        name: "read_file", label: "Read a file",
        description: "Reads a text file (up to 64 KB) from Vegavis's own space or a folder the person opened for this chat.",
        parameters: r#"{"type":"object","properties":{"path":{"type":"string"}},"required":["path"]}"#, risk: Risk::Read,
    },
    ToolSpec {
        name: "search_files", label: "Search files",
        description: "Searches the text of every file under a folder (the project folder, or Vegavis's own space) for a word or phrase, and lists matching lines as path:line: text. Lower-case patterns ignore case. Build output and .git are skipped.",
        parameters: r#"{"type":"object","properties":{"pattern":{"type":"string"},"path":{"type":"string","description":"Folder to search, relative; \"\" for the whole project"}},"required":["pattern"]}"#, risk: Risk::Read,
    },
    ToolSpec {
        name: "qlue", label: "Run a Qlue command",
        description: "Runs a line of Qlue, SexOS's shell (structured pipelines), read-only, in the chat's folder (\"/\" is its top): ls, open, where, sort-by, select, get, lines, length, math sum, from/to json, help. For example: ls | where size > 1mb | sort-by size; open notes.json | get items | where done == false. Programs don't run here; to change files use qlue_write.",
        parameters: r#"{"type":"object","properties":{"command":{"type":"string"}},"required":["command"]}"#, risk: Risk::Read,
    },
    ToolSpec {
        name: "qlue_write", label: "Run a Qlue command that changes files",
        description: "Runs a line of Qlue that may change files in the chat's folder (mkdir, mv, cp, rm, save, > file). The person sees the command and is asked first, and can roll the changes back. Use qlue for anything that only reads.",
        parameters: r#"{"type":"object","properties":{"command":{"type":"string"}},"required":["command"]}"#, risk: Risk::Write,
    },
    ToolSpec {
        name: "write_file", label: "Write a file",
        description: "Writes text to a file in Vegavis's own space or a folder the person opened, replacing it if it exists. Prefer edit_file to change part of a file. The person is asked first, and can roll it back.",
        parameters: r#"{"type":"object","properties":{"path":{"type":"string"},"content":{"type":"string"}},"required":["path","content"]}"#, risk: Risk::Write,
    },
    ToolSpec {
        name: "edit_file", label: "Edit a file",
        description: "Changes part of a text file: replaces old_text, copied exactly from the file (with its indentation) and unique in it, by new_text. Read the file first. Set replace_all to change every occurrence. The person sees the diff and is asked first, and can roll it back.",
        parameters: r#"{"type":"object","properties":{"path":{"type":"string"},"old_text":{"type":"string"},"new_text":{"type":"string"},"replace_all":{"type":"boolean"}},"required":["path","old_text","new_text"]}"#, risk: Risk::Write,
    },
    ToolSpec {
        name: "use_skill", label: "Use a skill",
        description: "Loads a skill: the instructions for a kind of task the person set up (the skills are listed in the system prompt). Call it before doing that kind of task, then follow what it says.",
        parameters: r#"{"type":"object","properties":{"name":{"type":"string"}},"required":["name"]}"#, risk: Risk::Read,
    },
    ToolSpec {
        name: "web_search", label: "Search the web",
        description: "Searches the web and answers the top results: title, address and a snippet each. Then read the useful pages with web_fetch.",
        parameters: r#"{"type":"object","properties":{"query":{"type":"string"}},"required":["query"]}"#, risk: Risk::Read,
    },
    ToolSpec {
        name: "web_fetch", label: "Read a web page",
        description: "Reads a web page as text, with its links numbered and listed at the end so you can follow them.",
        parameters: r#"{"type":"object","properties":{"url":{"type":"string"}},"required":["url"]}"#, risk: Risk::Read,
    },
    ToolSpec {
        name: "delegate", label: "Hand a task to a helper",
        description: "Starts a helper agent on a self-contained task (research, comparing sources, reading several pages) and answers with its findings. Helpers work at the same time: call delegate several times in one turn for independent parts. A helper can search and read the web and calculate, but can't change anything or see this chat, so put everything it needs in the task.",
        parameters: r#"{"type":"object","properties":{"task":{"type":"string","description":"What to find out or do, with all the context it needs"},"persona":{"type":"string","description":"Optional: a persona name to work as"}},"required":["task"]}"#, risk: Risk::Read,
    },
    ToolSpec {
        name: "http_request", label: "Call a web API",
        description: "Sends an HTTP request (an API call) and answers the status and body. Where a secret belongs (a token in a header), write {{secret NAME}}: Vegavis fills it in as the request leaves, only for the hosts that secret allows; you never see the value. list_secrets names them.",
        parameters: r#"{"type":"object","properties":{"method":{"type":"string","description":"GET, POST, PUT, PATCH or DELETE"},"url":{"type":"string"},"headers":{"type":"object","additionalProperties":{"type":"string"}},"body":{"type":"string"}},"required":["url"]}"#, risk: Risk::Write,
    },
    ToolSpec {
        name: "list_secrets", label: "List secrets",
        description: "The names of the secrets the person keeps for you and the hosts each may go to (never their values).",
        parameters: r#"{"type":"object","properties":{}}"#, risk: Risk::Read,
    },
    ToolSpec {
        name: "remember", label: "Remember",
        description: "Keeps one short, lasting fact in your memory (MEMORY.md), dated, for every later chat: something about the person, their work, their preferences or a decision. Never passwords or other secrets.",
        parameters: r#"{"type":"object","properties":{"fact":{"type":"string","description":"One fact, in a sentence"}},"required":["fact"]}"#, risk: Risk::Own,
    },
    ToolSpec {
        name: "forget", label: "Forget",
        description: "Removes the memories (lines of MEMORY.md) that contain the given text, when they are wrong or no longer true, or the person asks you to forget.",
        parameters: r#"{"type":"object","properties":{"text":{"type":"string","description":"Words the memories to remove contain"}},"required":["text"]}"#, risk: Risk::Own,
    },
    ToolSpec {
        name: "update_soul", label: "Update my soul",
        description: "Rewrites your SOUL.md: who you are, your voice, values and limits. Send the whole new file, and say why. Use it when the person asks you to change, or when you have learned who you want to be.",
        parameters: r#"{"type":"object","properties":{"soul":{"type":"string","description":"The whole new SOUL.md, in Markdown"},"why":{"type":"string"}},"required":["soul"]}"#, risk: Risk::Own,
    },
    ToolSpec {
        name: "set_name", label: "Change my name",
        description: "Changes the name you go by (in IDENTITY.md). Use it when the person gives you a name or asks you to choose one.",
        parameters: r#"{"type":"object","properties":{"name":{"type":"string"}},"required":["name"]}"#, risk: Risk::Own,
    },
    ToolSpec {
        name: "create_routine", label: "Make a routine",
        description: "Makes a standing goal you work on by yourself on a schedule, in its own chat: checking, watching, summarizing, reminding. Use it when the person asks for something repeated or ongoing (\"every morning\", \"tell me when\").",
        parameters: r#"{"type":"object","properties":{"title":{"type":"string","description":"A short name"},"task":{"type":"string","description":"What to do each time, with everything needed to do it"},"every":{"type":"string","description":"\"every 30 minutes\", \"every 6 hours\", \"daily at 08:00\""}},"required":["title","task","every"]}"#, risk: Risk::Write,
    },
    ToolSpec {
        name: "list_routines", label: "List routines",
        description: "The routines (standing goals) there are, how often they run and whether they are on.",
        parameters: r#"{"type":"object","properties":{}}"#, risk: Risk::Read,
    },
    ToolSpec {
        name: "cancel_routine", label: "Stop a routine",
        description: "Deletes the routine with this title, when its goal is met or the person asks.",
        parameters: r#"{"type":"object","properties":{"title":{"type":"string"}},"required":["title"]}"#, risk: Risk::Write,
    },
    ToolSpec {
        name: "notify", label: "Notify",
        description: "Shows the person a notification now (through Bell). Use it in routines when something needs their attention; keep it to one line and a short body.",
        parameters: r#"{"type":"object","properties":{"title":{"type":"string"},"text":{"type":"string"}},"required":["title"]}"#, risk: Risk::Own,
    },
    ToolSpec {
        name: "open_program", label: "Open a program",
        description: "Opens a SexOS program by name (for example quil, loom, kaleidoscope, abacus), optionally with a file or address. The person is asked first.",
        parameters: r#"{"type":"object","properties":{"name":{"type":"string"},"argument":{"type":"string"}},"required":["name"]}"#, risk: Risk::Run,
    },
];

pub fn find(name: &str) -> Option<&'static ToolSpec> { BUILTIN.iter().find(|t| t.name == name) }

/// The tools a new chat starts with.
pub fn default_set() -> Vec<String> { BUILTIN.iter().map(|t| String::from(t.name)).collect() }

/// The arguments of a call as an object (an empty one when the model wrote none).
pub fn arguments(text: &str) -> Result<Value, String> {
    let t = text.trim();
    if t.is_empty() { return Ok(Value::Object(Vec::new())); }
    match json::parse(t) {
        Ok(v @ Value::Object(_)) => Ok(v),
        Ok(_) => Err("The arguments must be a JSON object.".into()),
        Err(e) => Err(format!("The arguments aren't valid JSON ({} at byte {}).", e.what, e.at)),
    }
}

/// A relative path inside a tool's folder, cleaned: no `..`, no absolute paths, no
/// empty parts. Err when it tries to leave the folder.
pub fn safe_path(path: &str) -> Result<String, String> {
    let mut parts: Vec<&str> = Vec::new();
    for p in path.split('/') {
        match p {
            "" | "." => {}
            ".." => return Err("Paths can't go above the chat's folder.".into()),
            p if p.starts_with('@') => return Err("Use a path inside the chat's folder.".into()),
            p => parts.push(p),
        }
    }
    Ok(parts.join("/"))
}

/// Exact-as-written arithmetic for the `calculate` tool.
pub fn calculate(expr: &str) -> Result<f64, String> {
    let mut p = Calc { s: expr.as_bytes(), i: 0, depth: 0 };
    let v = p.sum()?;
    p.ws();
    if p.i != p.s.len() { return Err(format!("Unexpected '{}' at {}.", p.s[p.i] as char, p.i + 1)); }
    if !v.is_finite() { return Err("The result isn't a finite number.".into()); }
    Ok(v)
}

/// The number as a person writes it: rounded to 12 significant digits (so 0.1 + 0.2 is
/// 0.3), no trailing zeros, and small or huge values kept rather than rounded to 0.
pub fn format_number(v: f64) -> String {
    if v == (v as i64) as f64 && v.abs() < 1e15 { return format!("{}", v as i64); }
    let rounded: f64 = format!("{:.11e}", v).parse().unwrap_or(v);
    if rounded != 0.0 && (rounded.abs() < 1e-6 || rounded.abs() >= 1e15) { return format!("{rounded:e}"); }
    format!("{rounded}")
}

struct Calc<'a> { s: &'a [u8], i: usize, depth: usize }

impl Calc<'_> {
    fn ws(&mut self) { while self.i < self.s.len() && self.s[self.i].is_ascii_whitespace() { self.i += 1; } }
    fn peek(&mut self) -> Option<u8> { self.ws(); self.s.get(self.i).copied() }
    fn sum(&mut self) -> Result<f64, String> {
        let mut v = self.product()?;
        while let Some(c @ (b'+' | b'-')) = self.peek() { self.i += 1; let r = self.product()?; v = if c == b'+' { v + r } else { v - r }; }
        Ok(v)
    }
    fn product(&mut self) -> Result<f64, String> {
        let mut v = self.unary()?;
        while let Some(c @ (b'*' | b'/' | b'%' | b'\xC3')) = self.peek() {
            // "×" is C3 97 in UTF-8.
            if c == b'\xC3' { if self.s.get(self.i + 1) == Some(&0x97) { self.i += 1; } else { break; } }
            self.i += 1;
            let r = self.unary()?;
            v = match c {
                b'/' => { if r == 0.0 { return Err("Division by zero.".into()); } v / r }
                b'%' => { if r == 0.0 { return Err("Division by zero.".into()); } v % r }
                _ => v * r,
            };
        }
        Ok(v)
    }
    fn power(&mut self) -> Result<f64, String> {
        let base = self.atom()?;
        // Right-associative, and the exponent may carry its own sign: 2^-1.
        if self.peek() == Some(b'^') { self.i += 1; let e = self.unary()?; return Ok(libm_pow(base, e)); }
        Ok(base)
    }
    fn unary(&mut self) -> Result<f64, String> {
        match self.peek() {
            // Below ^, as in mathematics: -2^2 is -4.
            Some(b'-') => { self.i += 1; Ok(-self.unary()?) }
            Some(b'+') => { self.i += 1; self.unary() }
            _ => self.power(),
        }
    }
    fn atom(&mut self) -> Result<f64, String> {
        match self.peek() {
            Some(b'(') => {
                self.depth += 1;
                if self.depth > 64 { return Err("Too many parentheses.".into()); }
                self.i += 1;
                let v = self.sum()?;
                if self.peek() != Some(b')') { return Err("A parenthesis isn't closed.".into()); }
                self.i += 1;
                self.depth -= 1;
                Ok(v)
            }
            Some(c) if c.is_ascii_digit() || c == b'.' => {
                let start = self.i;
                while self.i < self.s.len() && (self.s[self.i].is_ascii_digit() || matches!(self.s[self.i], b'.' | b'_' | b',')) { self.i += 1; }
                if self.i < self.s.len() && matches!(self.s[self.i], b'e' | b'E') && self.s.get(self.i + 1).is_some_and(|c| c.is_ascii_digit() || *c == b'-' || *c == b'+') {
                    self.i += 2;
                    while self.i < self.s.len() && self.s[self.i].is_ascii_digit() { self.i += 1; }
                }
                let text: String = core::str::from_utf8(&self.s[start..self.i]).unwrap_or("").chars().filter(|c| *c != '_' && *c != ',').collect();
                text.parse().map_err(|_| format!("'{text}' isn't a number."))
            }
            Some(c) if c.is_ascii_alphabetic() => {
                let start = self.i;
                while self.i < self.s.len() && (self.s[self.i].is_ascii_alphanumeric()) { self.i += 1; }
                let name = core::str::from_utf8(&self.s[start..self.i]).unwrap_or("").to_ascii_lowercase();
                match name.as_str() {
                    "pi" => return Ok(core::f64::consts::PI),
                    "e" => return Ok(core::f64::consts::E),
                    _ => {}
                }
                if self.peek() != Some(b'(') { return Err(format!("Unknown name '{name}'.")); }
                let x = self.atom()?;
                Ok(match name.as_str() {
                    "sqrt" => { if x < 0.0 { return Err("Square root of a negative number.".into()); } sqrt(x) }
                    "abs" => if x < 0.0 { -x } else { x },
                    "round" => floor(x + 0.5),
                    "floor" => floor(x),
                    "ceil" => -floor(-x),
                    "ln" => { if x <= 0.0 { return Err("ln needs a positive number.".into()); } ln(x) }
                    "log10" | "log" => { if x <= 0.0 { return Err("log needs a positive number.".into()); } ln(x) / core::f64::consts::LN_10 }
                    "sin" => sin(x),
                    "cos" => sin(x + core::f64::consts::FRAC_PI_2),
                    "tan" => sin(x) / sin(x + core::f64::consts::FRAC_PI_2),
                    _ => return Err(format!("Unknown function '{name}'.")),
                })
            }
            Some(c) => Err(format!("Unexpected '{}'.", c as char)),
            None => Err("The expression ended early.".into()),
        }
    }
}

// core has no float maths without std: small, exact-enough versions for a calculator.
fn floor(x: f64) -> f64 { let t = x as i64 as f64; if t > x { t - 1.0 } else { t } }
fn sqrt(x: f64) -> f64 {
    if x == 0.0 { return 0.0; }
    // Start at 2^(e/2), within a factor of two of the root over the whole f64 range, so
    // Newton converges in a handful of steps.
    let e = ((x.to_bits() >> 52) & 0x7FF) as i64 - 1023;
    let mut g = f64::from_bits(((e / 2 + 1023).clamp(1, 2046) as u64) << 52);
    for _ in 0..64 { g = 0.5 * (g + x / g); }
    g
}
fn ln(x: f64) -> f64 {
    // x = m * 2^k with m in [1, 2): ln x = k ln 2 + 2 atanh((m-1)/(m+1)).
    let bits = x.to_bits();
    let k = ((bits >> 52) & 0x7FF) as i64 - 1023;
    let m = f64::from_bits((bits & ((1u64 << 52) - 1)) | (1023u64 << 52));
    let y = (m - 1.0) / (m + 1.0);
    let (mut term, mut sum, y2) = (y, 0.0, y * y);
    let mut n = 1.0;
    for _ in 0..60 { sum += term / n; term *= y2; n += 2.0; }
    k as f64 * core::f64::consts::LN_2 + 2.0 * sum
}
fn exp(x: f64) -> f64 {
    let k = floor(x / core::f64::consts::LN_2 + 0.5);
    let r = x - k * core::f64::consts::LN_2;
    let (mut term, mut sum) = (1.0, 1.0);
    for n in 1..30 { term *= r / n as f64; sum += term; }
    if k > 1023.0 { return f64::INFINITY; }
    if k < -1074.0 { return 0.0; }
    let mut v = sum;
    let mut kk = k as i64;
    while kk > 0 { v *= 2.0; kk -= 1; }
    while kk < 0 { v /= 2.0; kk += 1; }
    v
}
fn libm_pow(b: f64, e: f64) -> f64 {
    if e == (e as i64) as f64 && e.abs() < 1024.0 {
        let (mut r, mut base, mut n) = (1.0, b, (e as i64).unsigned_abs());
        while n > 0 { if n & 1 == 1 { r *= base; } base *= base; n >>= 1; }
        return if e < 0.0 { 1.0 / r } else { r };
    }
    if b < 0.0 { return f64::NAN; }
    if b == 0.0 { return 0.0; }
    exp(e * ln(b))
}
fn sin(x: f64) -> f64 {
    let tau = 2.0 * core::f64::consts::PI;
    let mut r = x - tau * floor(x / tau + 0.5);
    let pi = core::f64::consts::PI;
    if r > pi / 2.0 { r = pi - r; } else if r < -pi / 2.0 { r = -pi - r; }
    let (mut term, mut sum, r2) = (r, r, r * r);
    for n in 1..20 { term *= -r2 / ((2 * n) as f64 * (2 * n + 1) as f64); sum += term; }
    sum
}

/// What the tool panel shows for a call: its label and its arguments in short.
pub fn describe(name: &str, args: &str) -> String {
    let label = find(name).map(|t| t.label).unwrap_or(name);
    let a = arguments(args).ok();
    let detail = a.as_ref().and_then(|v| match v { Value::Object(o) => o.first().map(|(_, v)| match v { Value::String(s) => s.clone(), other => other.to_json() }), _ => None });
    match detail { Some(d) if !d.is_empty() => format!("{label}: {}", d.chars().take(80).collect::<String>()), _ => String::from(label) }
}

/// The schema list a request carries for the chat's enabled tools.
pub fn specs_for(names: &[String]) -> Vec<ToolSpec> { names.iter().filter_map(|n| find(n)).cloned().collect() }

/// The tools a short request describes in full: the everyday ones, plus the file
/// tools when the chat works in a project folder. Everything else is listed by name
/// in [`index`] and reached through [`USE_TOOL`].
pub fn core(project: bool) -> &'static [&'static str] {
    if project {
        &["current_time", "calculate", "web_search", "web_fetch", "remember", "list_folder", "read_file", "search_files", "edit_file"]
    } else {
        &["current_time", "calculate", "web_search", "web_fetch", "remember"]
    }
}

/// The one tool that reaches every tool [`index`] lists.
pub const USE_TOOL: ToolSpec = ToolSpec {
    name: "use_tool", label: "Use a tool",
    description: "Use one of the other tools listed under 'More tools' in your instructions.",
    parameters: r#"{"type":"object","properties":{"name":{"type":"string","description":"The tool's name"},"arguments":{"type":"object","description":"Its arguments"}},"required":["name"]}"#,
    risk: Risk::Pure,
};

/// A tool's argument names from its JSON Schema, for one line of the index.
fn signature(name: &str, parameters: &str) -> String {
    let args = json::parse(parameters).ok().and_then(|v| match v.get("properties") { Some(Value::Object(o)) => Some(o.iter().map(|(k, _)| k.clone()).collect::<Vec<_>>().join(", ")), _ => None }).unwrap_or_default();
    format!("{name}({args})")
}

/// The short list of the tools outside the core, for the end of the system prompt:
/// one line each, a few tokens where a full schema takes a hundred. A request built
/// with it stays the same from one question to the next, so a server that keeps its
/// processed prompt (Zebra does) reads it once.
pub fn index(names: &[String], extra: &[Tool], project: bool) -> String {
    let core = core(project);
    let mut lines: Vec<String> = specs_for(names).iter().filter(|t| !core.contains(&t.name)).map(|t| format!("- {}: {}", signature(t.name, t.parameters), t.label)).collect();
    lines.extend(extra.iter().map(|t| format!("- {}: {}", signature(&t.name, &t.parameters), if t.label.is_empty() { first_sentence(&t.description) } else { t.label.clone() })));
    if lines.is_empty() { return String::new(); }
    format!("\n\nMore tools, used through use_tool with their name and arguments, for example use_tool({{\"name\": \"qlue\", \"arguments\": {{\"command\": \"ls\"}}}}):\n{}", lines.join("\n"))
}

fn first_sentence(s: &str) -> String {
    let end = s.find(". ").map_or(s.len(), |i| i + 1);
    s[..end].chars().take(100).collect()
}

/// A `use_tool` call as the call it stands for: (name, arguments as JSON text).
pub fn unwrap_use_tool(name: &str, args: &str) -> Option<(String, String)> {
    if name != USE_TOOL.name { return None; }
    let a = arguments(args).ok()?;
    let inner = a.str_of("name");
    if inner.is_empty() || inner == USE_TOOL.name { return None; }
    let rest = match a.get("arguments") {
        Some(Value::String(s)) => s.clone(),
        Some(v) => v.to_json(),
        None => String::from("{}"),
    };
    Some((inner.into(), rest))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) -> bool { (a - b).abs() < 1e-9 * b.abs().max(1.0) }

    #[test]
    fn short_index() {
        let names = default_set();
        let idx = index(&names, &[], false);
        assert!(idx.contains("- qlue(command): Run a Qlue command"), "{idx}");
        assert!(!idx.contains("- calculate("), "core tools are sent in full");
        let full: usize = specs_for(&names).iter().map(|t| t.to_wire().to_json().len()).sum();
        let short: usize = idx.len() + core(false).iter().map(|n| find(n).unwrap().to_wire().to_json().len()).sum::<usize>() + USE_TOOL.to_wire().to_json().len();
        assert!(short * 2 < full, "short {short} vs full {full}");
        assert_eq!(unwrap_use_tool("use_tool", r#"{"name":"qlue","arguments":{"command":"ls"}}"#), Some(("qlue".into(), r#"{"command":"ls"}"#.into())));
        assert_eq!(unwrap_use_tool("use_tool", r#"{"name":"qlue","arguments":"{\"command\":\"ls\"}"}"#), Some(("qlue".into(), r#"{"command":"ls"}"#.into())));
        assert_eq!(unwrap_use_tool("use_tool", r#"{"name":"use_tool"}"#), None);
        assert_eq!(unwrap_use_tool("qlue", "{}"), None);
    }

    #[test]
    fn arithmetic() {
        assert_eq!(calculate("(3.5 + 2) * 4 ^ 2").unwrap(), 88.0);
        assert_eq!(calculate("2^3^2").unwrap(), 512.0);
        assert_eq!(calculate("-2^2").unwrap(), -4.0);
        assert_eq!(calculate("2^-1").unwrap(), 0.5);
        assert_eq!(calculate("1,000 * 3 × 2").unwrap(), 6000.0);
        assert_eq!(calculate("7 % 3").unwrap(), 1.0);
        assert!(close(calculate("sqrt(2)").unwrap(), core::f64::consts::SQRT_2));
        assert!(close(calculate("ln(e)").unwrap(), 1.0));
        assert!(close(calculate("log10(1000)").unwrap(), 3.0));
        assert!(close(calculate("sin(pi/6)").unwrap(), 0.5));
        assert!(close(calculate("cos(pi)").unwrap(), -1.0));
        assert!(close(calculate("2^0.5").unwrap(), core::f64::consts::SQRT_2));
        assert!(close(calculate("1.5e3 / 3").unwrap(), 500.0));
        assert_eq!(calculate("round(2.5) + floor(-1.5) + ceil(1.2)").unwrap(), 3.0 - 2.0 + 2.0);
        for bad in ["1/0", "(1+2", "2 +", "foo(1)", "sqrt(-1)", "1 2"] { assert!(calculate(bad).is_err(), "{bad}"); }
        assert_eq!(format_number(88.0), "88");
        assert_eq!(format_number(0.1 + 0.2), "0.3");
        assert_eq!(format_number(calculate("1e-13").unwrap()), "1e-13");
        assert_eq!(format_number(2.5e20), "2.5e20");
        assert_eq!(format_number(-0.125), "-0.125");
        assert!(close(calculate("sqrt(1e100)").unwrap(), 1e50));
        assert!(close(calculate("sqrt(1e-100)").unwrap(), 1e-50));
        assert!(close(calculate("sqrt(0.25)").unwrap(), 0.5));
    }

    #[test]
    fn paths_and_args() {
        assert_eq!(safe_path("./notes//todo.md").unwrap(), "notes/todo.md");
        assert!(safe_path("../secret").is_err());
        assert!(safe_path("a/../../b").is_err());
        assert_eq!(safe_path("/abs/x").unwrap(), "abs/x");
        assert!(arguments("[1]").is_err());
        assert_eq!(arguments("").unwrap(), Value::Object(Vec::new()));
        assert_eq!(describe("read_file", r#"{"path":"notes.md"}"#), "Read a file: notes.md");
        assert!(Risk::Write.asks() && Risk::Run.asks() && !Risk::Read.asks());
    }

    #[test]
    fn schemas_are_json() {
        for t in BUILTIN { assert!(json::parse(t.parameters).is_ok(), "{}", t.name); }
        assert!(BUILTIN[0].to_wire().to_json().starts_with(r#"{"type":"function","function":{"name":"current_time""#));
    }
}
