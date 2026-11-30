// SPDX-License-Identifier: GPL-3.0-only
//! Checkpoints: before a tool changes a file, what it held is kept, grouped by the
//! question that led to the change, so the person can roll a whole answer's edits
//! back (like Bionic's and Cline's checkpoints). Pure: the program reads the old
//! contents and writes them back.
use alloc::{string::String, vec::Vec};

use crate::json::{obj, Value};

/// One file as it was before the first change in a checkpoint: `None` when it didn't exist.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Before { pub path: String, pub text: Option<String> }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checkpoint {
    /// What led to the changes: the person's question, shortened.
    pub label: String,
    /// Seconds since 1970.
    pub at: u64,
    pub files: Vec<Before>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Checkpoints { pub list: Vec<Checkpoint> }

/// Files bigger than this are not kept (and say so), so a checkpoint can't fill memory.
pub const MAX_FILE: usize = 4 * 1024 * 1024;

impl Checkpoints {
    /// Starts a checkpoint for a new question; an empty previous one is dropped.
    pub fn begin(&mut self, label: &str, at: u64) {
        if self.list.last().is_some_and(|c| c.files.is_empty()) { self.list.pop(); }
        let label: String = label.trim().chars().take(80).collect();
        self.list.push(Checkpoint { label, at, files: Vec::new() });
    }

    /// Before a file changes: keeps what it held, the first time in this checkpoint only
    /// (later changes in the same answer roll back to the same starting point).
    pub fn keep(&mut self, path: &str, text: Option<String>) {
        if self.list.is_empty() { self.begin("", 0); }
        let c = self.list.last_mut().expect("begun");
        if c.files.iter().any(|f| f.path == path) { return; }
        c.files.push(Before { path: path.into(), text });
    }

    /// Whether `path` was already kept in the current checkpoint.
    pub fn has(&self, path: &str) -> bool { self.list.last().is_some_and(|c| c.files.iter().any(|f| f.path == path)) }

    /// The latest checkpoint with changes, taken off the list: the program writes each
    /// file back (or removes it when `text` is `None`).
    pub fn undo(&mut self) -> Option<Checkpoint> {
        while let Some(c) = self.list.pop() { if !c.files.is_empty() { return Some(c); } }
        None
    }

    /// How many files the latest checkpoint with changes would restore.
    pub fn pending(&self) -> usize { self.list.iter().rev().find(|c| !c.files.is_empty()).map_or(0, |c| c.files.len()) }

    pub fn to_value(&self) -> Value {
        Value::Array(self.list.iter().map(|c| obj([
            ("label", c.label.as_str().into()),
            ("at", c.at.into()),
            ("files", Value::Array(c.files.iter().map(|f| obj([
                ("path", f.path.as_str().into()),
                ("text", match &f.text { Some(t) => t.as_str().into(), None => Value::Null }),
            ])).collect())),
        ])).collect())
    }

    pub fn from_value(v: &Value) -> Checkpoints {
        let list = v.as_array().map(|a| a.iter().map(|c| Checkpoint {
            label: c.str_of("label").into(),
            at: c.get("at").and_then(Value::as_u64).unwrap_or(0),
            files: c.get("files").and_then(Value::as_array).map(|fs| fs.iter().map(|f| Before {
                path: f.str_of("path").into(),
                text: f.get("text").and_then(Value::as_str).map(String::from),
            }).collect()).unwrap_or_default(),
        }).collect()).unwrap_or_default();
        Checkpoints { list }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rolls_back_to_the_first_state() {
        let mut c = Checkpoints::default();
        c.begin("fix the bug", 1);
        c.keep("a.rs", Some("old".into()));
        c.keep("a.rs", Some("middle".into()));
        c.keep("new.rs", None);
        c.begin("nothing changed", 2);
        assert_eq!(c.pending(), 2);
        let back = Checkpoints::from_value(&crate::json::parse(&c.to_value().to_json()).unwrap());
        assert_eq!(back, c);
        let u = c.undo().unwrap();
        assert_eq!(u.files, alloc::vec![Before { path: "a.rs".into(), text: Some("old".into()) }, Before { path: "new.rs".into(), text: None }]);
        assert!(c.undo().is_none());
    }
}
