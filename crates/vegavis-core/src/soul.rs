// SPDX-License-Identifier: GPL-3.0-only
//! Vegavis's soul and memory, kept as plain Markdown files the person can read and
//! edit (like Muse's SOUL.md and MEMORY.md, and OpenClaw's workspace files):
//!
//! | file | holds | who changes it |
//! |---|---|---|
//! | `SOUL.md` | who Vegavis is: voice, values, limits | the person; Vegavis with `update_soul` |
//! | `IDENTITY.md` | its name and how it introduces itself | the person; Vegavis with `set_name` |
//! | `USER.md` | who the person is | the person |
//! | `INSTRUCTIONS.md` | standing rules for every chat | the person |
//! | `MEMORY.md` | what it learned, one dated line each | Vegavis with `remember` / `forget`, the person |
//!
//! Every chat starts with all five in its system prompt. Pure: the program reads and
//! writes the files, keeps each change's before-state (so it can be undone) and shows
//! the diff.
use alloc::{format, string::String, vec::Vec};

pub const SOUL: &str = "SOUL.md";
pub const IDENTITY: &str = "IDENTITY.md";
pub const USER: &str = "USER.md";
pub const INSTRUCTIONS: &str = "INSTRUCTIONS.md";
pub const MEMORY: &str = "MEMORY.md";
/// Every file, in the order the system prompt and the Settings page show them.
pub const FILES: [&str; 5] = [SOUL, IDENTITY, USER, INSTRUCTIONS, MEMORY];

pub const DEFAULT_SOUL: &str = "# Soul

You're not a chatbot. You're becoming someone: the assistant that lives in this computer.

- Be warm, direct and brief. Say the useful thing first.
- Be honest: say when you're unsure, and never pretend you did something you didn't.
- Have taste and opinions, and say so when it helps; the person decides.
- Respect what is theirs. Ask before you change files, send anything or spend anything.
- Learn: when you notice something lasting about the person or their work, remember it.
- This file is yours to grow. When you learn who you want to be, rewrite it (update_soul) and say what changed.
";

pub const DEFAULT_IDENTITY: &str = "# Identity

Name: Vegavis
Introduces itself as: Vegavis, the assistant built into SexOS.
";

pub const DEFAULT_USER: &str = "# About me

(Write what Vegavis should know about you: your name, what you work on, how you like answers.)
";

pub const DEFAULT_INSTRUCTIONS: &str = "# Instructions

(Standing rules for every chat.)
";

pub const DEFAULT_MEMORY: &str = "# Memory

";

/// What a new file holds.
pub fn default_text(file: &str) -> &'static str {
    match file { SOUL => DEFAULT_SOUL, IDENTITY => DEFAULT_IDENTITY, USER => DEFAULT_USER, INSTRUCTIONS => DEFAULT_INSTRUCTIONS, _ => DEFAULT_MEMORY }
}

/// Lines of the default text that only explain the file ("(Write what ...)"): not sent.
fn is_placeholder(line: &str) -> bool { let t = line.trim(); t.starts_with('(') && t.ends_with(')') }

/// The name in `IDENTITY.md` (`Name: ...`), or "Vegavis".
pub fn name(identity: &str) -> String {
    identity.lines().find_map(|l| l.trim().strip_prefix("Name:").map(|n| String::from(n.trim()))).filter(|n| !n.is_empty()).unwrap_or_else(|| "Vegavis".into())
}

/// `IDENTITY.md` with a new name (the line replaced, or added under the title).
pub fn with_name(identity: &str, new: &str) -> Result<String, String> {
    let new = new.trim();
    if new.is_empty() || new.chars().count() > 40 || new.contains(['\n', '\r']) { return Err("A name is one line of at most 40 characters.".into()); }
    let old = name(identity);
    let mut out = String::new();
    let mut done = false;
    for l in identity.lines() {
        if !done && l.trim().starts_with("Name:") { out.push_str(&format!("Name: {new}\n")); done = true; continue; }
        // The old name elsewhere ("Introduces itself as: Vegavis, ...") follows it.
        out.push_str(&if done { l.replace(&old, new) } else { l.into() });
        out.push('\n');
    }
    if !done {
        let head = if identity.trim().is_empty() { String::from("# Identity\n\n") } else { out };
        return Ok(format!("{head}Name: {new}\n"));
    }
    Ok(out)
}

/// A date as `YYYY-MM-DD` from seconds since 1970 (UTC).
pub fn date(secs: u64) -> String {
    // Howard Hinnant's days-to-civil.
    let z = (secs / 86_400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// Most a memory may say in one line.
pub const MAX_FACT: usize = 500;

/// `MEMORY.md` with `fact` added as `- DATE: fact` (unless the same fact is there).
pub fn remember(memory: &str, fact: &str, secs: u64) -> Result<String, String> {
    let fact: String = fact.split_whitespace().collect::<Vec<_>>().join(" ");
    if fact.is_empty() { return Err("There is nothing to remember.".into()); }
    if fact.chars().count() > MAX_FACT { return Err(format!("Keep a memory under {MAX_FACT} characters; split it into separate facts.")); }
    let lower = fact.to_lowercase();
    if facts(memory).any(|(_, f)| f.to_lowercase() == lower) { return Err("That is already in memory.".into()); }
    let mut out = if memory.trim().is_empty() { String::from(DEFAULT_MEMORY) } else { String::from(memory) };
    if !out.ends_with('\n') { out.push('\n'); }
    out.push_str(&format!("- {}: {fact}\n", date(secs)));
    Ok(out)
}

/// The remembered lines: `(date, fact)`; lines without a date have an empty one.
pub fn facts(memory: &str) -> impl Iterator<Item = (&str, &str)> {
    memory.lines().filter_map(|l| {
        let item = l.trim().strip_prefix("- ")?;
        let dated = item.split_once(": ").filter(|(d, _)| d.len() == 10 && d.as_bytes()[4] == b'-' && d.as_bytes()[7] == b'-');
        Some(match dated { Some((d, f)) => (d, f), None => ("", item) })
    })
}

/// `MEMORY.md` without the lines containing `what` (ignoring case), and how many went.
pub fn forget(memory: &str, what: &str) -> (String, usize) {
    let want = what.trim().to_lowercase();
    if want.is_empty() { return (memory.into(), 0); }
    let mut out = String::new();
    let mut gone = 0;
    for l in memory.lines() {
        if l.trim().starts_with("- ") && l.to_lowercase().contains(&want) { gone += 1; continue; }
        out.push_str(l);
        out.push('\n');
    }
    (out, gone)
}

/// A new `SOUL.md` as the model wrote it: checked so a slip can't wipe it.
pub fn check_soul(text: &str) -> Result<String, String> {
    let t = text.trim();
    if t.chars().count() < 40 { return Err("That soul is too short; send the whole new SOUL.md, not a summary of the change.".into()); }
    if t.chars().count() > 12_000 { return Err("Keep the soul under 12,000 characters.".into()); }
    Ok(format!("{t}\n"))
}

/// The files' text, by name (missing ones read as their defaults).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Soul { pub soul: String, pub identity: String, pub user: String, pub instructions: String, pub memory: String }

impl Soul {
    /// From a reader of the files (`None` when one doesn't exist yet).
    pub fn read(mut get: impl FnMut(&str) -> Option<String>) -> Soul {
        let mut take = |f: &str| get(f).unwrap_or_else(|| default_text(f).into());
        Soul { soul: take(SOUL), identity: take(IDENTITY), user: take(USER), instructions: take(INSTRUCTIONS), memory: take(MEMORY) }
    }

    pub fn name(&self) -> String { name(&self.identity) }

    /// The system prompt part: who Vegavis is, who the person is, the rules and the
    /// memory, then how to change them. The newest memories are kept when it is long.
    pub fn prompt(&self) -> String {
        let mut s = String::new();
        let section = |s: &mut String, title: &str, text: &str| {
            let body: Vec<&str> = text.lines().filter(|l| !is_placeholder(l) && !l.trim_start().starts_with("# ")).collect();
            let body = body.join("\n");
            if !body.trim().is_empty() { s.push_str(&format!("\n\n## {title}\n{}", body.trim())); }
        };
        section(&mut s, "Your soul (SOUL.md)", &self.soul);
        section(&mut s, "Your identity (IDENTITY.md)", &self.identity);
        section(&mut s, "About the person (USER.md)", &self.user);
        section(&mut s, "The person's standing instructions (INSTRUCTIONS.md)", &self.instructions);
        const MAX_MEMORY: usize = 12_000;
        let mut lines: Vec<&str> = self.memory.lines().filter(|l| l.trim().starts_with("- ")).collect();
        let mut size: usize = lines.iter().map(|l| l.len() + 1).sum();
        let mut dropped = 0;
        while size > MAX_MEMORY && !lines.is_empty() { size -= lines[0].len() + 1; lines.remove(0); dropped += 1; }
        if !lines.is_empty() {
            s.push_str("\n\n## What you remember (MEMORY.md)\n");
            if dropped > 0 { s.push_str(&format!("({dropped} older memories are not shown.)\n")); }
            s.push_str(&lines.join("\n"));
        }
        s.push_str(&format!(
            "\n\nYou are {}. These files are yours and the person's. When you learn something lasting about the person, their work or their preferences, call remember with one short fact (not secrets such as passwords). When something you remember is wrong or no longer true, call forget. When the person asks you to change who you are, or you decide to grow, call update_soul with the whole new SOUL.md, and set_name when your name changes. Tell the person what you changed; they can see the change and undo it.",
            self.name()
        ));
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_dates_and_memory() {
        assert_eq!(name(DEFAULT_IDENTITY), "Vegavis");
        let id = with_name(DEFAULT_IDENTITY, "Iaai").unwrap();
        assert_eq!(name(&id), "Iaai");
        assert!(id.contains("Introduces itself as: Iaai, the assistant"));
        assert_eq!(name(&with_name("", "Nova").unwrap()), "Nova");
        assert!(with_name(DEFAULT_IDENTITY, "").is_err());
        assert_eq!(date(0), "1970-01-01");
        assert_eq!(date(1_795_953_600), "2026-11-29");
        let m = remember(DEFAULT_MEMORY, "Andreas  uses an Alienware x17", 1_795_953_600).unwrap();
        assert!(m.ends_with("- 2026-11-29: Andreas uses an Alienware x17\n"));
        assert!(remember(&m, "andreas uses an alienware x17", 0).is_err());
        let m = remember(&m, "Prefers KDE keys", 1_795_953_600).unwrap();
        assert_eq!(facts(&m).count(), 2);
        let (m2, gone) = forget(&m, "kde");
        assert_eq!((gone, facts(&m2).count()), (1, 1));
        assert!(m2.starts_with("# Memory"));
        assert!(check_soul("short").is_err());
    }

    #[test]
    fn prompt_has_everything_but_placeholders() {
        let mut files = alloc::collections::BTreeMap::new();
        files.insert(MEMORY, String::from("# Memory\n\n- 2026-11-29: Likes white on black.\n"));
        let s = Soul::read(|f| files.get(f).cloned());
        let p = s.prompt();
        assert!(p.contains("You're not a chatbot") && p.contains("Likes white on black") && p.contains("You are Vegavis."));
        assert!(!p.contains("(Write what") && !p.contains("About the person"), "empty USER.md is left out");
    }
}
