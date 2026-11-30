// SPDX-License-Identifier: GPL-3.0-only
//! Skills: reusable instructions for a kind of task, one `SKILL.md` each, in the Agent
//! Skills format that Claude Code, Codex and LM Studio Bionic read, so their skills work
//! here unchanged:
//!
//! ```text
//! ---
//! name: pdf-forms
//! description: Fill in PDF forms. Use when the person asks to fill a form.
//! ---
//! (the instructions)
//! ```
//!
//! The model sees each skill's name and description in the system prompt and loads one
//! with the `use_skill` tool; `@name` in a question loads it at once. Pure: the program
//! finds and reads the files.
use alloc::{format, string::String, vec::Vec};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Skill {
    pub name: String,
    pub description: String,
    /// The instructions: the file after its front matter.
    pub body: String,
    /// Where it came from (shown to the person).
    pub path: String,
}

/// Reads a `SKILL.md`. `folder` names the skill when the front matter doesn't.
pub fn parse(text: &str, folder: &str, path: &str) -> Skill {
    let text = text.trim_start_matches('\u{feff}');
    let (mut name, mut description, mut body) = (String::new(), String::new(), text);
    if let Some(rest) = text.strip_prefix("---") {
        if let Some(end) = rest.find("\n---") {
            let head = &rest[..end];
            body = rest[end + 4..].trim_start_matches(['-', '\r', '\n']);
            let mut key = "";
            for line in head.lines() {
                let continued = line.starts_with([' ', '\t']) && !key.is_empty();
                if continued {
                    // A folded value (`description: >` or a wrapped line).
                    if key == "description" { if !description.is_empty() { description.push(' '); } description.push_str(line.trim()); }
                    continue;
                }
                let Some((k, v)) = line.split_once(':') else { key = ""; continue };
                key = k.trim();
                let v = v.trim().trim_matches(['"', '\'']);
                let v = if matches!(v, ">" | "|" | ">-" | "|-") { "" } else { v };
                match key { "name" => name = v.into(), "description" => description = v.into(), _ => {} }
            }
        }
    }
    if name.is_empty() { name = folder.into(); }
    Skill { name: clean_name(&name), description, body: body.trim().into(), path: path.into() }
}

/// A skill name as the model calls it: lower case, letters, digits and `-`.
pub fn clean_name(s: &str) -> String {
    let mut out = String::new();
    for c in s.trim().chars() {
        if c.is_ascii_alphanumeric() { out.push(c.to_ascii_lowercase()); } else if !out.ends_with('-') && !out.is_empty() { out.push('-'); }
    }
    out.trim_end_matches('-').into()
}

/// The system prompt's list of skills, or nothing when there are none.
pub fn index(skills: &[Skill]) -> String {
    if skills.is_empty() { return String::new(); }
    let mut s = String::from("\n\nSkills the person set up (load one with use_skill before that kind of task):\n");
    for k in skills {
        let d: String = k.description.chars().take(300).collect();
        s.push_str(&format!("- {}: {}\n", k.name, if d.is_empty() { "(no description)" } else { &d }));
    }
    s
}

/// What `use_skill` answers: the instructions, or the names there are.
pub fn load(skills: &[Skill], name: &str) -> String {
    let want = clean_name(name.trim_start_matches('@'));
    match skills.iter().find(|k| k.name == want) {
        Some(k) => format!("Skill {} ({}):\n\n{}", k.name, k.path, k.body),
        None => {
            let have: Vec<&str> = skills.iter().map(|k| k.name.as_str()).collect();
            format!("There is no skill named '{name}'. Skills: {}.", if have.is_empty() { String::from("none") } else { have.join(", ") })
        }
    }
}

/// The skills a question names with `@name`, in order, once each.
pub fn mentioned<'a>(skills: &'a [Skill], question: &str) -> Vec<&'a Skill> {
    let mut out: Vec<&Skill> = Vec::new();
    for word in question.split(|c: char| c.is_whitespace() || matches!(c, ',' | '.' | ';' | ':' | '!' | '?' | '(' | ')')) {
        if let Some(n) = word.strip_prefix('@') {
            if let Some(k) = skills.iter().find(|k| k.name == clean_name(n)) {
                if !out.iter().any(|o| o.name == k.name) { out.push(k); }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_agent_skills() {
        let k = parse("---\nname: PDF Forms\ndescription: >\n  Fill in PDF forms.\n  Use for forms.\nlicense: MIT\n---\n\n# Steps\n1. Read it.\n", "pdf", "skills/pdf/SKILL.md");
        assert_eq!(k.name, "pdf-forms");
        assert_eq!(k.description, "Fill in PDF forms. Use for forms.");
        assert_eq!(k.body, "# Steps\n1. Read it.");
        let plain = parse("Just do it.", "My Skill", "x");
        assert_eq!((plain.name.as_str(), plain.body.as_str()), ("my-skill", "Just do it."));
        let all = [k, plain];
        assert!(index(&all).contains("- pdf-forms: Fill in PDF forms."));
        assert!(load(&all, "@PDF-forms").contains("# Steps"));
        assert!(load(&all, "nope").contains("pdf-forms, my-skill"));
        assert_eq!(mentioned(&all, "Use @pdf-forms, then @my-skill and @pdf-forms.").len(), 2);
    }
}
