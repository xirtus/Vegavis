// SPDX-License-Identifier: GPL-3.0-only
//! Working in a project folder: exact text edits, line diffs to show them, and text
//! search across files. Pure: the program reads and writes the files.
use alloc::{format, string::String, vec::Vec};

/// Replaces `old` with `new` in `content`. `old` must occur exactly once unless `all`;
/// the answer is the new text and how many places changed.
pub fn apply_edit(content: &str, old: &str, new: &str, all: bool) -> Result<(String, usize), String> {
    if old.is_empty() { return Err("old_text is empty; to write a whole file use write_file.".into()); }
    if old == new { return Err("old_text and new_text are the same; nothing to change.".into()); }
    let n = content.matches(old).count();
    match n {
        0 => {
            // A near miss is usually whitespace: say so, the model can copy it exactly.
            let squash = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
            let hint = if squash(content).contains(&squash(old)) { " It matches if spaces or line breaks are ignored: copy the text exactly, with its indentation." } else { " Read the file again and copy the text exactly." };
            Err(format!("old_text wasn't found.{hint}"))
        }
        1 => Ok((content.replacen(old, new, 1), 1)),
        _ if all => Ok((content.replace(old, new), n)),
        _ => Err(format!("old_text occurs {n} times; include more lines around it so it is unique, or set replace_all.")),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change { Same, Added, Removed }

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffLine {
    pub change: Change,
    pub text: String,
    /// Line number in the old text (Same, Removed) or the new one (Added), from 1.
    pub line: usize,
}

/// A line without its terminator, for display.
fn shown(t: &str) -> String { t.trim_end_matches('\n').trim_end_matches('\r').into() }

/// The lines that changed from `old` to `new` (a longest-common-subsequence diff).
/// Very large texts fall back to "all removed, all added" past `MAX_CELLS` work.
pub fn diff(old: &str, new: &str) -> Vec<DiffLine> {
    const MAX_CELLS: usize = 4_000_000;
    // Lines keep their terminators for comparing, so a newline-only change (CRLF to
    // LF, a final newline added or taken away) still shows as a changed line.
    let a: Vec<&str> = old.split_inclusive('\n').collect();
    let b: Vec<&str> = new.split_inclusive('\n').collect();
    // Common head and tail first: an edit usually touches a few lines in the middle.
    let mut head = 0;
    while head < a.len() && head < b.len() && a[head] == b[head] { head += 1; }
    let mut tail = 0;
    while tail < a.len() - head && tail < b.len() - head && a[a.len() - 1 - tail] == b[b.len() - 1 - tail] { tail += 1; }
    let (am, bm) = (&a[head..a.len() - tail], &b[head..b.len() - tail]);
    let mut out: Vec<DiffLine> = Vec::new();
    for (i, t) in a[..head].iter().enumerate() { out.push(DiffLine { change: Change::Same, text: shown(t), line: i + 1 }); }
    let (n, m) = (am.len(), bm.len());
    if n.saturating_mul(m) > MAX_CELLS {
        for (i, t) in am.iter().enumerate() { out.push(DiffLine { change: Change::Removed, text: shown(t), line: head + i + 1 }); }
        for (j, t) in bm.iter().enumerate() { out.push(DiffLine { change: Change::Added, text: shown(t), line: head + j + 1 }); }
    } else {
        // lcs[i][j]: common lines of am[i..] and bm[j..].
        let w = m + 1;
        let mut lcs = alloc::vec![0u32; (n + 1) * w];
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                lcs[i * w + j] = if am[i] == bm[j] { lcs[(i + 1) * w + j + 1] + 1 } else { lcs[(i + 1) * w + j].max(lcs[i * w + j + 1]) };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < n || j < m {
            if i < n && j < m && am[i] == bm[j] {
                out.push(DiffLine { change: Change::Same, text: shown(am[i]), line: head + i + 1 });
                i += 1; j += 1;
            } else if i < n && (j == m || lcs[(i + 1) * w + j] >= lcs[i * w + j + 1]) {
                // Removed lines before added ones, as diffs are read.
                out.push(DiffLine { change: Change::Removed, text: shown(am[i]), line: head + i + 1 });
                i += 1;
            } else {
                out.push(DiffLine { change: Change::Added, text: shown(bm[j]), line: head + j + 1 });
                j += 1;
            }
        }
    }
    for k in 0..tail { out.push(DiffLine { change: Change::Same, text: shown(a[a.len() - tail + k]), line: a.len() - tail + k + 1 }); }
    out
}

/// Lines added and removed.
pub fn counts(d: &[DiffLine]) -> (usize, usize) {
    (d.iter().filter(|l| l.change == Change::Added).count(), d.iter().filter(|l| l.change == Change::Removed).count())
}

/// Only the changes and `context` lines around them; `None` marks a gap ("...").
pub fn hunks(d: &[DiffLine], context: usize) -> Vec<Option<&DiffLine>> {
    let keep: Vec<bool> = (0..d.len()).map(|i| {
        let lo = i.saturating_sub(context);
        let hi = (i + context + 1).min(d.len());
        d[lo..hi].iter().any(|l| l.change != Change::Same)
    }).collect();
    let mut out = Vec::new();
    let mut gap = false;
    for (i, l) in d.iter().enumerate() {
        if keep[i] { if gap && !out.is_empty() { out.push(None); } gap = false; out.push(Some(l)); } else { gap = true; }
    }
    out
}

/// A unified-style text of the diff for the model and logs: `+`/`-`/space prefixes,
/// `...` between hunks, at most `max_lines` lines.
pub fn unified(path: &str, d: &[DiffLine], max_lines: usize) -> String {
    let (add, del) = counts(d);
    let mut s = format!("{path}: +{add} -{del}\n");
    let h = hunks(d, 2);
    for (k, l) in h.iter().enumerate() {
        if k == max_lines { s.push_str(&format!("... ({} more lines)\n", h.len() - k)); break; }
        match l {
            None => s.push_str("...\n"),
            Some(l) => {
                s.push(match l.change { Change::Same => ' ', Change::Added => '+', Change::Removed => '-' });
                s.push_str(&l.text);
                s.push('\n');
            }
        }
    }
    s
}

/// A match of [`search`]: the line number (from 1) and the line, trimmed and cut short.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit { pub line: usize, pub text: String }

/// Lines of `text` containing `pattern`, ignoring case when `pattern` is all lower case
/// (like ripgrep's smart case). At most `max` hits.
pub fn search(text: &str, pattern: &str, max: usize) -> Vec<Hit> {
    if pattern.is_empty() { return Vec::new(); }
    let fold = !pattern.chars().any(char::is_uppercase);
    let want = if fold { pattern.to_lowercase() } else { pattern.into() };
    let mut out = Vec::new();
    for (i, l) in text.lines().enumerate() {
        let found = if fold { l.to_lowercase().contains(&want) } else { l.contains(&want) };
        if found {
            let t = l.trim();
            let t: String = if t.chars().count() > 200 { t.chars().take(200).chain(core::iter::once('\u{2026}')).collect() } else { t.into() };
            out.push(Hit { line: i + 1, text: t });
            if out.len() >= max { break; }
        }
    }
    out
}

/// Folders a project search skips: build output, dependencies, version control.
pub fn skip_folder(name: &str) -> bool {
    matches!(name, ".git" | "target" | "node_modules" | ".hg" | ".svn" | "dist" | "build" | ".venv" | "__pycache__" | ".cache")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newline_only_changes_show() {
        assert_eq!(counts(&diff("a\nb", "a\nb\n")), (1, 1));
        assert_eq!(counts(&diff("a\r\nb\r\n", "a\nb\n")), (2, 2));
        assert_eq!(counts(&diff("a\nb\n", "a\nb\n")), (0, 0));
        assert!(diff("a\r\n", "a\n").iter().all(|l| l.text == "a"));
    }

    #[test]
    fn edits_are_exact_and_unique() {
        assert_eq!(apply_edit("a b a", "b", "c", false).unwrap(), ("a c a".into(), 1));
        assert!(apply_edit("a b a", "a", "c", false).unwrap_err().contains("2 times"));
        assert_eq!(apply_edit("a b a", "a", "c", true).unwrap(), ("c b c".into(), 2));
        assert!(apply_edit("fn  x()", "fn x()", "y", false).unwrap_err().contains("spaces"));
        assert!(apply_edit("x", "", "y", false).is_err());
    }

    #[test]
    fn diffs_show_the_changed_lines() {
        let d = diff("a\nb\nc\nd\n", "a\nB\nc\nd\ne\n");
        let marks: String = d.iter().map(|l| match l.change { Change::Same => '=', Change::Added => '+', Change::Removed => '-' }).collect();
        assert_eq!(marks, "=-+==+");
        assert_eq!(counts(&d), (2, 1));
        let u = unified("f.rs", &d, 50);
        assert!(u.starts_with("f.rs: +2 -1\n"));
        assert!(u.contains("-b\n+B\n"));
        assert!(diff("same\n", "same\n").iter().all(|l| l.change == Change::Same));
        let long: String = (0..100).map(|i| format!("{i}\n")).collect();
        let changed = long.replace("50\n", "fifty\n");
        let d = diff(&long, &changed);
        let h = hunks(&d, 2);
        assert!(h.len() < 10 && h.iter().flatten().any(|l| l.text == "fifty"));
    }

    #[test]
    fn search_is_smart_case() {
        let t = "Hello world\nhello again\nbye";
        assert_eq!(search(t, "hello", 10).len(), 2);
        assert_eq!(search(t, "Hello", 10), alloc::vec![Hit { line: 1, text: "Hello world".into() }]);
        assert_eq!(search(t, "hello", 1).len(), 1);
    }
}
