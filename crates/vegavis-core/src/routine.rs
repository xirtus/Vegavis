// SPDX-License-Identifier: GPL-3.0-only
//! Routines: standing goals Vegavis works on by itself on a schedule, like Muse's goal
//! tracker and OpenMausBot's routines ("every 6 hours, check whether this price moved
//! 2% and tell me"). Each routine keeps one chat, so every run sees what earlier runs
//! found; a run tells the person through a notification only when it matters.
//!
//! Pure: the program keeps the list (`routines.json`), checks [`Routine::due`] and
//! asks the model.
use crate::json::{obj, Value};
use alloc::{format, string::String, vec::Vec};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Every {
    /// Every so many minutes (at least 5).
    Minutes(u32),
    /// Once a day at this minute of the day, local time.
    Daily(u16),
}

pub const MIN_MINUTES: u32 = 5;

impl Every {
    /// Reads "every 6 hours", "30 minutes", "hourly", "daily at 08:30", "8:30".
    pub fn parse(text: &str) -> Result<Every, String> {
        let t = text.trim().to_lowercase();
        let t = t.strip_prefix("every").unwrap_or(&t).trim();
        let bad = || format!("Say how often as \"every 30 minutes\", \"every 6 hours\" or \"daily at 08:00\", not {text:?}.");
        if t == "hour" || t == "hourly" { return Ok(Every::Minutes(60)); }
        if t == "day" || t == "daily" { return Ok(Every::Daily(9 * 60)); }
        let clock = t.strip_prefix("daily").or_else(|| t.strip_prefix("day")).unwrap_or(t).trim();
        let clock = clock.strip_prefix("at").unwrap_or(clock).trim();
        if let Some((h, m)) = clock.split_once(':') {
            let (pm, m) = match m.trim_end().strip_suffix("pm") { Some(m) => (true, m), None => (false, m.trim_end().strip_suffix("am").unwrap_or(m)) };
            let (h, m): (u16, u16) = (h.trim().parse().map_err(|_| bad())?, m.trim().parse().map_err(|_| bad())?);
            let h = if pm && h < 12 { h + 12 } else { h };
            if h > 23 || m > 59 { return Err(bad()); }
            return Ok(Every::Daily(h * 60 + m));
        }
        let mut parts = t.split_whitespace();
        let (n, unit) = match (parts.next(), parts.next()) {
            (Some(n), Some(u)) => (n.parse::<u32>().map_err(|_| bad())?, u),
            (Some(u), None) => (1, u),
            _ => return Err(bad()),
        };
        let minutes = match unit.trim_end_matches('s') {
            "minute" | "min" | "m" => n,
            "hour" | "hr" | "h" => n.saturating_mul(60),
            "day" | "d" => n.saturating_mul(24 * 60),
            "week" | "w" => n.saturating_mul(7 * 24 * 60),
            _ => return Err(bad()),
        };
        if minutes < MIN_MINUTES { return Err(format!("Routines run at most every {MIN_MINUTES} minutes.")); }
        Ok(Every::Minutes(minutes))
    }

    /// "every 6 hours", "daily at 08:30".
    pub fn describe(self) -> String {
        match self {
            Every::Minutes(m) if m % (24 * 60) == 0 => plural(m / (24 * 60), "day"),
            Every::Minutes(m) if m % 60 == 0 => plural(m / 60, "hour"),
            Every::Minutes(m) => plural(m, "minute"),
            Every::Daily(t) => format!("daily at {:02}:{:02}", t / 60, t % 60),
        }
    }
}

fn plural(n: u32, unit: &str) -> String { if n == 1 { format!("every {unit}") } else { format!("every {n} {unit}s") } }

#[derive(Clone, Debug, PartialEq)]
pub struct Routine {
    pub id: u64,
    pub title: String,
    /// What to do each time, in the person's words (the goal).
    pub task: String,
    pub every: Every,
    pub enabled: bool,
    /// Seconds since 1970: when it was made, and when it last ran (0 = never).
    pub created: u64,
    pub last: u64,
    pub runs: u32,
    /// The chat its runs go into (0 until the first run makes one).
    pub chat: u64,
}

impl Routine {
    pub fn new(id: u64, title: &str, task: &str, every: Every, now: u64) -> Routine {
        Routine { id, title: title.trim().into(), task: task.trim().into(), every, enabled: true, created: now, last: 0, runs: 0, chat: 0 }
    }

    /// When it runs next (seconds since 1970, UTC). `offset` is local time's minutes
    /// from UTC. A new interval routine runs at once; a daily one at its next time.
    pub fn next(&self, offset: i32) -> u64 {
        match self.every {
            Every::Minutes(m) => if self.last == 0 { self.created } else { self.last + u64::from(m) * 60 },
            Every::Daily(at) => {
                let after = self.last.max(self.created) as i64;
                let local = after + i64::from(offset) * 60;
                let day = local.div_euclid(86_400) * 86_400;
                let mut t = day + i64::from(at) * 60;
                if t <= local { t += 86_400; }
                (t - i64::from(offset) * 60).max(0) as u64
            }
        }
    }

    pub fn due(&self, now: u64, offset: i32) -> bool { self.enabled && now >= self.next(offset) }

    /// The message a run starts with.
    pub fn prompt(&self, now_text: &str) -> String {
        format!(
            "Routine \"{}\" ({}), run {} at {now_text}.\n\nGoal: {}\n\nWork on it now with your tools. Earlier runs are above. Call notify only when there is something the person should know now; otherwise end with one short line saying nothing needs them.",
            self.title, self.every.describe(), self.runs + 1, self.task
        )
    }

    pub fn to_value(&self) -> Value {
        let (kind, n) = match self.every { Every::Minutes(m) => ("minutes", u64::from(m)), Every::Daily(t) => ("daily", u64::from(t)) };
        obj([
            ("id", self.id.into()), ("title", self.title.as_str().into()), ("task", self.task.as_str().into()),
            ("every", kind.into()), ("n", n.into()), ("enabled", self.enabled.into()),
            ("created", self.created.into()), ("last", self.last.into()), ("runs", u64::from(self.runs).into()), ("chat", self.chat.into()),
        ])
    }

    pub fn from_value(v: &Value) -> Option<Routine> {
        let u = |k: &str| v.get(k).and_then(Value::as_u64).unwrap_or(0);
        let every = match v.str_of("every") { "daily" => Every::Daily(u("n").min(24 * 60 - 1) as u16), _ => Every::Minutes((u("n") as u32).max(MIN_MINUTES)) };
        Some(Routine {
            id: u("id"), title: v.str_of("title").into(), task: v.str_of("task").into(), every,
            enabled: v.get("enabled").and_then(Value::as_bool).unwrap_or(true),
            created: u("created"), last: u("last"), runs: u("runs") as u32, chat: u("chat"),
        }).filter(|r| !r.task.is_empty())
    }
}

/// A list for the model (`list_routines`).
pub fn list_text(list: &[Routine]) -> String {
    if list.is_empty() { return "No routines yet.".into(); }
    list.iter().map(|r| format!("- {} ({}, {}, {} runs): {}", r.title, r.every.describe(), if r.enabled { "on" } else { "paused" }, r.runs, r.task)).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schedules() {
        assert_eq!(Every::parse("every 6 hours"), Ok(Every::Minutes(360)));
        assert_eq!(Every::parse("30 minutes"), Ok(Every::Minutes(30)));
        assert_eq!(Every::parse("hourly"), Ok(Every::Minutes(60)));
        assert_eq!(Every::parse("daily at 08:30"), Ok(Every::Daily(510)));
        assert_eq!(Every::parse("7:15pm"), Ok(Every::Daily(19 * 60 + 15)));
        assert!(Every::parse("every 2 minutes").is_err() && Every::parse("sometimes").is_err());
        assert_eq!(Every::Minutes(360).describe(), "every 6 hours");
        assert_eq!(Every::Daily(510).describe(), "daily at 08:30");

        let day = 1_795_910_400; // 2026-11-29 00:00 UTC
        let mut r = Routine::new(1, "Price", "Tell me if it moved 2%", Every::Minutes(360), day + 100);
        assert!(r.due(day + 100, 0));
        r.last = day + 100;
        assert!(!r.due(day + 200, 0) && r.due(day + 100 + 360 * 60, 0));
        // Daily at 08:00 in UTC-6 is 14:00 UTC.
        let d = Routine::new(2, "Morning", "Brief me", Every::Daily(8 * 60), day + 3600);
        assert_eq!(d.next(-360), day + 14 * 3600);
        let mut d2 = d.clone();
        d2.last = day + 14 * 3600;
        assert_eq!(d2.next(-360), day + 86_400 + 14 * 3600);
        let back = Routine::from_value(&crate::json::parse(&d2.to_value().to_json()).unwrap()).unwrap();
        assert_eq!(back, d2);
        assert!(r.prompt("now").contains("Goal: Tell me if it moved 2%"));
        assert!(list_text(&[r]).contains("every 6 hours, on"));
    }
}
