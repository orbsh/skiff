//! Shared page-rule condition for modifiers and extension hooks.
//!
//! One shape, stored as a JSON object in the rule row's text column:
//!
//!   domain    "" or "*" = every site; a host suffix (`example.com` matches
//!             the host and its subdomains); or `/regex/` matched against the
//!             host.
//!   selector  optional CSS selector. Alone it requires the node to exist;
//!             with `text` it narrows the text match to that node's text.
//!   text      optional literal substring or `/regex/`. Without a selector it
//!             matches the page's own text.
//!
//! No content fields means no DOM lookup at all: the content condition is
//! skipped (`*` is the same "match everything"). A configured content condition
//! whose DOM node is absent does not match.
//!
//! The text rules are interpreted by the page-side consumer (the modifier
//! injector / hook delivery evaluator); this module owns validation, the wire
//! shape, and the domain half that the daemon can evaluate from a URL alone.

use regex::Regex;
use serde_json::{Value, json};

/// Built-in reader palette presets (md.js owns the colours; this is the validator and the
/// export/import whitelist). `anthropic` is the warm-beige default; `gruvbox-light` /
/// `gruvbox-dark` match the terminal, `flexoki-light` the desktop alternate.
pub const PROFILE_THEMES: &[&str] = &[
    "anthropic",
    "gruvbox-light",
    "gruvbox-dark",
    "flexoki-light",
    "github-light",
    "solarized-light",
    "tokyo-night",
    "dracula",
];

/// Built-in reader typography presets (md.js owns the declarations).
pub const PROFILE_STYLES: &[&str] = &["web", "serif", "compact", "mono"];

pub fn profile_theme(theme: &str) -> Result<&str, String> {
    let t = theme.trim();
    if t.is_empty() {
        return Ok("anthropic");
    }
    PROFILE_THEMES
        .iter()
        .find(|v| **v == t)
        .copied()
        .ok_or_else(|| {
            format!(
                "unknown profile theme {t:?} (one of {})",
                PROFILE_THEMES.join(", ")
            )
        })
}

pub fn profile_style(style: &str) -> Result<&str, String> {
    let s = style.trim();
    if s.is_empty() {
        return Ok("web");
    }
    PROFILE_STYLES
        .iter()
        .find(|v| **v == s)
        .copied()
        .ok_or_else(|| {
            format!(
                "unknown profile style {s:?} (one of {})",
                PROFILE_STYLES.join(", ")
            )
        })
}

/// Validate a proxy rule's host condition: `*`/empty, a suffix, or `/regex/`.
pub fn validate_proxy_domain(domain: &str) -> Result<String, String> {
    let d = domain.trim();
    if d.is_empty() || d == "*" {
        return Ok(d.to_string());
    }
    if let Some(pattern) = regex_body(d) {
        Regex::new(pattern).map_err(|e| format!("bad proxy domain regex: {e}"))?;
        return Ok(d.to_string());
    }
    if d.contains(char::is_whitespace) || d.contains('/') {
        return Err(format!(
            "bad proxy domain {d:?}: expected * , a host suffix, or /regex/"
        ));
    }
    Ok(d.trim_start_matches('.').to_string())
}

/// Validate a proxy address (`host:port`, optionally `http://`/`https://`/`socks5://`).
pub fn validate_proxy(proxy: &str) -> Result<String, String> {
    let p = proxy.trim().trim_end_matches('/');
    if p.is_empty() {
        return Err("proxy address is required".into());
    }
    if p.contains(char::is_whitespace) {
        return Err(format!("bad proxy address {p:?}: no whitespace"));
    }
    let rest = match p.split_once("://") {
        Some((scheme, rest)) => {
            let s = scheme.to_ascii_lowercase();
            if !matches!(s.as_str(), "http" | "https" | "socks" | "socks4" | "socks5") {
                return Err(format!(
                    "bad proxy scheme {scheme:?} (http, https, socks4, socks5)"
                ));
            }
            rest
        }
        None => p,
    };
    let (host, port) = rest
        .rsplit_once(':')
        .ok_or_else(|| format!("bad proxy address {p:?}: expected host:port"))?;
    if host.is_empty() {
        return Err(format!("bad proxy address {p:?}: missing host"));
    }
    let port: u16 = port
        .parse()
        .map_err(|_| format!("bad proxy address {p:?}: port must be 1..65535"))?;
    if port == 0 {
        return Err(format!("bad proxy address {p:?}: port must be 1..65535"));
    }
    Ok(p.to_string())
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MatchRule {
    pub domain: String,
    pub selector: String,
    pub text: String,
}

impl MatchRule {
    /// Read the stored JSON column. An empty column is the all-matching rule.
    pub fn parse(text: &str) -> Result<Self, String> {
        let t = text.trim();
        if t.is_empty() {
            return Ok(Self::default());
        }
        let value: Value = serde_json::from_str(t).map_err(|e| format!("bad rule: {e}"))?;
        let obj = value
            .as_object()
            .ok_or_else(|| "bad rule: expected an object {domain, selector, text}".to_string())?;
        for key in obj.keys() {
            if !matches!(key.as_str(), "domain" | "selector" | "text") {
                return Err(format!("bad rule: unknown field {key:?}"));
            }
        }
        let s = |k: &str| -> Result<String, String> {
            match obj.get(k) {
                None | Some(Value::Null) => Ok(String::new()),
                Some(Value::String(v)) => Ok(v.clone()),
                Some(_) => Err(format!("bad rule: {k} must be a string")),
            }
        };
        Ok(Self {
            domain: s("domain")?,
            selector: s("selector")?,
            text: s("text")?,
        })
    }

    pub fn to_json(&self) -> String {
        json!({
            "domain": self.domain,
            "selector": self.selector,
            "text": self.text,
        })
        .to_string()
    }

    /// Reject an unparsable `/regex/` before it reaches the store.
    pub fn validate(&self) -> Result<(), String> {
        if let Some(pattern) = regex_body(&self.domain) {
            Regex::new(pattern).map_err(|e| format!("bad domain regex: {e}"))?;
        }
        if let Some(pattern) = regex_body(&self.text) {
            Regex::new(pattern).map_err(|e| format!("bad text regex: {e}"))?;
        }
        Ok(())
    }

    /// Whether any content condition is configured (if not, no DOM is read).
    pub fn needs_content(&self) -> bool {
        !self.selector.trim().is_empty() || !self.text.is_empty()
    }

    /// The domain half alone, evaluable in the daemon from an event URL.
    pub fn matches_url(&self, url: &str) -> bool {
        let domain = self.domain.trim();
        if domain.is_empty() || domain == "*" {
            return true;
        }
        let host = url_host(url);
        if host.is_empty() {
            return false;
        }
        if let Some(pattern) = regex_body(domain) {
            return Regex::new(pattern)
                .map(|re| re.is_match(&host))
                .unwrap_or(false);
        }
        let suffix = domain.trim_start_matches('.').to_ascii_lowercase();
        let host = host.to_ascii_lowercase();
        host == suffix || host.ends_with(&format!(".{suffix}"))
    }

    /// Does page/node text satisfy the `text` condition? `node_text` is present
    /// only when the rule has a selector and the caller found the node.
    /// An absent text condition passes; a literal is a substring match.
    pub fn matches_text(&self, page_text: &str, node_text: Option<&str>) -> bool {
        if self.text.is_empty() {
            return true;
        }
        let hay = if self.selector.trim().is_empty() {
            page_text
        } else {
            match node_text {
                Some(t) => t,
                None => return false,
            }
        };
        if let Some(pattern) = regex_body(&self.text) {
            return Regex::new(pattern)
                .map(|re| re.is_match(hay))
                .unwrap_or(false);
        }
        hay.contains(&self.text)
    }
}

/// The profile row's full stored rule: the shared match condition plus markdown-only settings
/// (`margin`, `generate_md`). Existing rows without the extra keys decode with zero defaults, so
/// the Profile table layout does not change (no layout cutover).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ProfileRule {
    pub rule: MatchRule,
    pub margin: u64,
    pub generate_md: u8,
}

pub fn parse_profile_matches(text: &str) -> Result<ProfileRule, String> {
    let t = text.trim();
    if t.is_empty() {
        return Ok(ProfileRule::default());
    }
    let value: Value = serde_json::from_str(t).map_err(|e| format!("bad profile rule: {e}"))?;
    let obj = value
        .as_object()
        .ok_or_else(|| "bad profile rule: expected an object".to_string())?;
    for key in obj.keys() {
        if !matches!(
            key.as_str(),
            "domain" | "selector" | "text" | "margin" | "generate_md"
        ) {
            return Err(format!("bad profile rule: unknown field {key:?}"));
        }
    }
    let s = |k: &str| -> Result<String, String> {
        match obj.get(k) {
            None | Some(Value::Null) => Ok(String::new()),
            Some(Value::String(v)) => Ok(v.clone()),
            Some(_) => Err(format!("bad profile rule: {k} must be a string")),
        }
    };
    let margin = match obj.get("margin") {
        None | Some(Value::Null) => 0,
        Some(Value::Number(n)) => n
            .as_u64()
            .ok_or_else(|| "bad profile rule: margin must be a non-negative integer".to_string())?,
        Some(_) => return Err("bad profile rule: margin must be a non-negative integer".into()),
    };
    let generate_md = match obj.get("generate_md") {
        None | Some(Value::Null) => 0,
        Some(Value::Bool(b)) => u8::from(*b),
        Some(Value::Number(n)) => n.as_u64().map(|v| v.min(1) as u8).unwrap_or(0),
        Some(_) => return Err("bad profile rule: generate_md must be a bool".into()),
    };
    Ok(ProfileRule {
        rule: MatchRule {
            domain: s("domain")?,
            selector: s("selector")?,
            text: s("text")?,
        },
        margin,
        generate_md,
    })
}

pub fn profile_matches_json(rule: &MatchRule, margin: u64, generate_md: u8) -> String {
    json!({
        "domain": rule.domain,
        "selector": rule.selector,
        "text": rule.text,
        "margin": margin,
        "generate_md": generate_md != 0,
    })
    .to_string()
}

/// `/pattern/` → `Some("pattern")`; anything else is not a regex.
fn regex_body(s: &str) -> Option<&str> {
    let t = s.trim();
    if t.len() >= 2 && t.starts_with('/') && t.ends_with('/') {
        Some(&t[1..t.len() - 1])
    } else {
        None
    }
}

/// The host of an http(s) URL, without port or userinfo; empty when absent.
pub fn url_host(url: &str) -> String {
    let rest = url.split_once("://").map(|(_, rest)| rest).unwrap_or(url);
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let authority = authority
        .rsplit_once('@')
        .map(|(_, h)| h)
        .unwrap_or(authority);
    let host = if let Some(stripped) = authority.strip_prefix('[') {
        stripped.split(']').next().unwrap_or("")
    } else {
        authority.split(':').next().unwrap_or("")
    };
    host.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn domain_suffix_star_and_regex() {
        let all = MatchRule::default();
        assert!(all.matches_url("https://anything.test/x"));
        let star = MatchRule {
            domain: "*".into(),
            ..Default::default()
        };
        assert!(star.matches_url("https://anything.test/x"));
        let suffix = MatchRule {
            domain: "example.com".into(),
            ..Default::default()
        };
        assert!(suffix.matches_url("https://example.com/a"));
        assert!(suffix.matches_url("https://news.example.com/a"));
        assert!(!suffix.matches_url("https://badexample.com/a"));
        let re = MatchRule {
            domain: "/^(.+\\.)?docs\\.rs$/".into(),
            ..Default::default()
        };
        assert!(re.matches_url("https://docs.rs/crate"));
        assert!(!re.matches_url("https://example.com/"));
    }

    #[test]
    fn text_literal_or_regex_and_node_scope() {
        let page = MatchRule {
            text: "needle".into(),
            ..Default::default()
        };
        assert!(page.matches_text("a needle here", None));
        assert!(!page.matches_text("nothing", None));
        let re = MatchRule {
            text: "/^hello \\d+$/".into(),
            ..Default::default()
        };
        assert!(re.matches_text("hello 42", None));
        assert!(!re.matches_text("hello x", None));
        let node = MatchRule {
            selector: "article".into(),
            text: "needle".into(),
            ..Default::default()
        };
        assert!(!node.matches_text("needle only in page text", None));
        assert!(node.matches_text("page text", Some("has needle")));
        assert!(node.needs_content());
        assert!(!MatchRule::default().needs_content());
    }

    #[test]
    fn parse_roundtrip_and_validation() {
        let r = MatchRule {
            domain: "example.com".into(),
            selector: "main".into(),
            text: "/x+/".into(),
        };
        assert_eq!(MatchRule::parse(&r.to_json()).unwrap(), r);
        assert_eq!(MatchRule::parse("").unwrap(), MatchRule::default());
        assert!(
            MatchRule {
                text: "/[/".into(),
                ..Default::default()
            }
            .validate()
            .is_err()
        );
        assert!(MatchRule::parse("{\"bogus\":1}").is_err());
    }
}
