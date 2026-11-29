// SPDX-License-Identifier: GPL-3.0-only
//! Secrets the model can use but never read. The person keeps named secrets (an API
//! token, a password), each locked to the hosts it may go to. The model writes
//! `{{secret NAME}}` where one belongs (an `http_request` header or body); the program
//! puts the value in only as the request leaves, only for an allowed host, and takes
//! any echo of a value out of what comes back. The chat, the model and the files
//! never hold a value.
use alloc::{format, string::String, vec::Vec};

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct Secret {
    pub name: String,
    /// Hosts it may be sent to (`api.github.com`, `*.example.com`).
    pub hosts: Vec<String>,
    pub value: String,
}

/// The names in `{{secret NAME}}` placeholders in `text`, once each.
pub fn placeholders(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find("{{secret ") {
        rest = &rest[i + 9..];
        let Some(e) = rest.find("}}") else { break };
        let n = rest[..e].trim();
        if !n.is_empty() && !out.iter().any(|o| o == n) { out.push(n.into()); }
        rest = &rest[e + 2..];
    }
    out
}

/// Whether `host` matches a pattern (`*.x.com` matches `a.x.com` and `x.com`).
pub fn host_allowed(patterns: &[String], host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    patterns.iter().any(|p| {
        let p = p.trim().to_ascii_lowercase();
        match p.strip_prefix("*.") { Some(base) => host == base || host.ends_with(&format!(".{base}")), None => host == p }
    })
}

/// `text` with every placeholder filled in for a request to `host`.
pub fn fill(text: &str, secrets: &[Secret], host: &str) -> Result<String, String> {
    let mut out = String::from(text);
    for name in placeholders(text) {
        let s = secrets.iter().find(|s| s.name == name).ok_or_else(|| format!("There is no secret named {name}. Secrets: {}.", names(secrets)))?;
        if !host_allowed(&s.hosts, host) { return Err(format!("The secret {name} may not be sent to {host}; it is for {}.", s.hosts.join(", "))); }
        out = out.replace(&format!("{{{{secret {name}}}}}"), &s.value);
    }
    Ok(out)
}

/// `text` with any secret's value replaced by its placeholder (values of 4+ characters).
pub fn redact(text: &str, secrets: &[Secret]) -> String {
    let mut out = String::from(text);
    for s in secrets.iter().filter(|s| s.value.len() >= 4) { out = out.replace(&s.value, &format!("{{{{secret {}}}}}", s.name)); }
    out
}

pub fn names(secrets: &[Secret]) -> String {
    if secrets.is_empty() { return "none".into(); }
    secrets.iter().map(|s| format!("{} (for {})", s.name, s.hosts.join(", "))).collect::<Vec<_>>().join("; ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fills_only_for_allowed_hosts() {
        let v = [Secret { name: "GITHUB".into(), hosts: alloc::vec!["api.github.com".into()], value: "ghp_secret".into() }, Secret { name: "X".into(), hosts: alloc::vec!["*.x.com".into()], value: "xx-123".into() }];
        assert_eq!(placeholders("a {{secret GITHUB}} b {{secret X}} {{secret GITHUB}}"), alloc::vec!["GITHUB", "X"]);
        assert_eq!(fill("Bearer {{secret GITHUB}}", &v, "api.github.com").unwrap(), "Bearer ghp_secret");
        assert!(fill("Bearer {{secret GITHUB}}", &v, "evil.com").unwrap_err().contains("may not be sent"));
        assert!(fill("{{secret NOPE}}", &v, "a").is_err());
        assert!(host_allowed(&v[1].hosts, "api.x.com") && host_allowed(&v[1].hosts, "x.com") && !host_allowed(&v[1].hosts, "evilx.com"));
        assert_eq!(redact("token=ghp_secret ok", &v), "token={{secret GITHUB}} ok");
    }
}
