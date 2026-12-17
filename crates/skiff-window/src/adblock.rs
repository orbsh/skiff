//! Ad filters in the browser process: store `AdRule` rows and `<config>/adblock.txt` lines, compiled
//! into memory and matched against every resource request in `OnBeforeResourceLoad` (ADR-0004
//! Decision 3 — a foreign program writes rules, not questions).
//!
//! The filter grammar is the declarativeNetRequest `urlFilter` subset that mudra's curated list and
//! the console's validator already speak:
//!
//! - `||host^` — domain anchor: the host must start a label boundary, and `^` is a separator (end of
//!   URL counts as one);
//! - `|` leading/trailing — beginning/end of the URL;
//! - `*` — any sequence; `^` — one separator (anything but a letter, digit, `_`, `-`, `.`, `%`);
//! - `$type1,type2` — resource types (`script`, `image`, `stylesheet`, `xmlhttprequest`, `sub_frame`,
//!   `main_frame`/`document`, `media`, `font`, `object`, `ping`, `websocket`, `other`);
//! - `/regex/` — **not supported** (no regex engine in this crate) and skipped fail-open, like a
//!   filter with an option this matcher does not understand. Blocking a request because a rule
//!   could not be compiled would be worse than letting it through.
//!
//! Matching is case-insensitive (DNR's `urlFilter` default) and only applies to `http`, `https`,
//! `ws`, `wss`: skiff's own `skiff://` console, `data:` documents and `about:` pages are never
//! blocked by a URL rule.

use std::sync::Arc;

/// One compiled rule set. Cheap to clone (the list is behind an `Arc`).
#[derive(Clone, Debug, Default)]
pub struct Rules {
    rules: Arc<Vec<Rule>>,
}

impl Rules {
    /// Compile filters. Unparsable or unsupported ones are skipped, not fatal.
    pub fn parse(filters: &[String]) -> Rules {
        let mut rules = Vec::new();
        let mut seen: Vec<String> = Vec::new();
        for raw in filters {
            let filter = raw.trim();
            if filter.is_empty() || seen.iter().any(|s| s == filter) {
                continue;
            }
            seen.push(filter.to_string());
            if let Some(rule) = Rule::parse(filter) {
                rules.push(rule);
            }
        }
        Rules {
            rules: Arc::new(rules),
        }
    }

    pub fn len(&self) -> usize {
        self.rules.len()
    }

    /// Does any rule block `url` for resource type `resource_type` (DNR spelling)?
    pub fn blocks(&self, url: &str, resource_type: &str) -> bool {
        if self.rules.is_empty() {
            return false;
        }
        let Some(scheme) = url.split_once(':').map(|(s, _)| s.to_ascii_lowercase()) else {
            return false;
        };
        if !matches!(scheme.as_str(), "http" | "https" | "ws" | "wss") {
            return false;
        }
        let lower = url.to_ascii_lowercase();
        self.rules
            .iter()
            .any(|rule| rule.type_matches(resource_type) && rule.pattern.matches(&lower))
    }
}

#[derive(Debug, Clone)]
struct Rule {
    pattern: Pattern,
    /// `None` = every resource type.
    types: Option<Vec<String>>,
}

impl Rule {
    fn parse(filter: &str) -> Option<Rule> {
        let (body, options) = split_options(filter)?;
        let types = parse_types(options)?;
        // `/regex/`: skipped rather than mis-parsed as a literal slash pattern.
        if body.len() >= 2 && body.starts_with('/') && body.ends_with('/') {
            return None;
        }
        let pattern = Pattern::parse(body)?;
        Some(Rule { pattern, types })
    }

    fn type_matches(&self, resource_type: &str) -> bool {
        match &self.types {
            None => true,
            Some(types) => types.iter().any(|t| t == resource_type),
        }
    }
}

/// Split `pattern$options` — only when the tail looks like an option list (letters, digits, `,`,
/// `_`, `-`, `~`, `=`); a `$` inside a path stays part of the pattern.
fn split_options(filter: &str) -> Option<(&str, &str)> {
    let Some(at) = filter.rfind('$') else {
        return Some((filter, ""));
    };
    let tail = &filter[at + 1..];
    let looks_like_options = !tail.is_empty()
        && tail
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b',' | b'_' | b'-' | b'~' | b'='));
    if looks_like_options {
        Some((&filter[..at], tail))
    } else {
        Some((filter, ""))
    }
}

/// `None` = no options (match every type); `Some(types)` = only those types; an outer `None` means
/// the option list contains something this matcher does not understand, which rejects the whole
/// rule (fail-open).
fn parse_types(options: &str) -> Option<Option<Vec<String>>> {
    if options.is_empty() {
        return Some(None);
    }
    let mut types = Vec::new();
    for opt in options.split(',') {
        let opt = opt.trim().to_ascii_lowercase();
        let name = match opt.as_str() {
            "script" => "script",
            "image" => "image",
            "stylesheet" | "css" => "stylesheet",
            "xmlhttprequest" | "xhr" => "xmlhttprequest",
            "sub_frame" | "subframe" => "sub_frame",
            "main_frame" | "document" => "main_frame",
            "media" => "media",
            "font" => "font",
            "object" => "object",
            "ping" => "ping",
            "websocket" => "websocket",
            "other" => "other",
            _ => return None,
        };
        if !types.iter().any(|t| t == name) {
            types.push(name.to_string());
        }
    }
    Some(Some(types))
}

#[derive(Debug, Clone)]
struct Pattern {
    domain_anchor: bool,
    start_anchor: bool,
    end_anchor: bool,
    tokens: Vec<Token>,
}

#[derive(Debug, Clone)]
enum Token {
    Literal(String),
    Wildcard,
    Separator,
}

impl Pattern {
    fn parse(body: &str) -> Option<Pattern> {
        if body.is_empty() {
            return None;
        }
        let mut rest = body;
        let mut domain_anchor = false;
        let mut start_anchor = false;
        let mut end_anchor = false;
        if let Some(after) = rest.strip_prefix("||") {
            domain_anchor = true;
            rest = after;
        } else if let Some(after) = rest.strip_prefix('|') {
            start_anchor = true;
            rest = after;
        }
        if let Some(before) = rest.strip_suffix('|') {
            end_anchor = true;
            rest = before;
        }
        let mut tokens: Vec<Token> = Vec::new();
        let mut literal = String::new();
        let push_literal = |literal: &mut String, tokens: &mut Vec<Token>| {
            if !literal.is_empty() {
                tokens.push(Token::Literal(std::mem::take(literal)));
            }
        };
        for ch in rest.chars() {
            match ch {
                '*' => {
                    push_literal(&mut literal, &mut tokens);
                    if !matches!(tokens.last(), Some(Token::Wildcard)) {
                        tokens.push(Token::Wildcard);
                    }
                }
                '^' => {
                    push_literal(&mut literal, &mut tokens);
                    tokens.push(Token::Separator);
                }
                other => literal.push(other.to_ascii_lowercase()),
            }
        }
        push_literal(&mut literal, &mut tokens);
        if tokens.is_empty() {
            return None;
        }
        Some(Pattern {
            domain_anchor,
            start_anchor,
            end_anchor,
            tokens,
        })
    }

    fn matches(&self, url: &str) -> bool {
        let bytes = url.as_bytes();
        if self.start_anchor {
            return match_tokens(&self.tokens, bytes, 0, self.end_anchor);
        }
        if self.domain_anchor {
            return domain_starts(url)
                .into_iter()
                .any(|pos| match_tokens(&self.tokens, bytes, pos, self.end_anchor));
        }
        for pos in 0..=bytes.len() {
            if match_tokens(&self.tokens, bytes, pos, self.end_anchor) {
                return true;
            }
        }
        false
    }
}

/// Positions where a host label starts: the URL start, the character after `://`, and the character
/// after every `.` (subdomain boundaries and the host's own labels).
fn domain_starts(url: &str) -> Vec<usize> {
    let bytes = url.as_bytes();
    let mut out = vec![0];
    if let Some(scheme_end) = url.find("://") {
        let start = scheme_end + 3;
        if start <= bytes.len() {
            out.push(start);
        }
    }
    for (i, b) in bytes.iter().enumerate() {
        if *b == b'.' && i + 1 <= bytes.len() {
            out.push(i + 1);
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// A separator: anything that is not a letter/digit/`_`/`-`/`.`/`%`; the end of the URL counts.
fn is_separator(byte: Option<&u8>) -> bool {
    match byte {
        None => true,
        Some(b) => !(b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'%')),
    }
}

fn match_tokens(tokens: &[Token], url: &[u8], pos: usize, end_anchor: bool) -> bool {
    let Some((first, rest)) = tokens.split_first() else {
        return !end_anchor || pos == url.len();
    };
    match first {
        Token::Literal(text) => {
            let bytes = text.as_bytes();
            pos + bytes.len() <= url.len()
                && url[pos..pos + bytes.len()] == *bytes
                && match_tokens(rest, url, pos + bytes.len(), end_anchor)
        }
        Token::Separator => {
            is_separator(url.get(pos))
                && match_tokens(rest, url, (pos + 1).min(url.len()), end_anchor)
        }
        Token::Wildcard => (pos..=url.len()).any(|next| match_tokens(rest, url, next, end_anchor)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(filters: &[&str]) -> Rules {
        Rules::parse(&filters.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn domain_anchor_matches_host_and_subdomains_but_not_a_prefix_label() {
        let r = rules(&["||ads.example^"]);
        assert!(r.blocks("https://ads.example/banner.js", "script"));
        assert!(r.blocks("https://cdn.ads.example/banner.js", "image"));
        assert!(r.blocks("https://ads.example", "other"));
        assert!(!r.blocks("https://notads.example/banner.js", "script"));
        assert!(!r.blocks("https://example.org/?q=||ads.example^", "other"));
    }

    #[test]
    fn plain_and_anchored_substrings() {
        let r = rules(&["/tracking/*", "|http://legacy.example/"]);
        assert!(r.blocks("https://site.test/tracking/pixel.gif", "image"));
        assert!(!r.blocks("https://site.test/news", "image"));
        assert!(r.blocks("http://legacy.example/page", "main_frame"));
        assert!(!r.blocks("https://legacy.example/page", "main_frame"));

        let exact = rules(&["|https://exact.test/ad.js|"]);
        assert!(exact.blocks("https://exact.test/ad.js", "script"));
        assert!(!exact.blocks("https://exact.test/ad.js?x=1", "script"));
    }

    #[test]
    fn wildcard_and_separator() {
        let r = rules(&["||tracker.test^*/collect*"]);
        assert!(r.blocks("https://tracker.test/api/collect?id=1", "xmlhttprequest"));
        assert!(!r.blocks("https://tracker.test/apicollect", "xmlhttprequest"));
        assert!(!r.blocks("https://tracker.test.evil/collect", "xmlhttprequest"));
    }

    #[test]
    fn options_filter_by_resource_type() {
        let r = rules(&["||ads.example^$script,image"]);
        assert!(r.blocks("https://ads.example/a.js", "script"));
        assert!(r.blocks("https://ads.example/a.png", "image"));
        assert!(!r.blocks("https://ads.example/page", "main_frame"));
        assert!(!r.blocks("https://ads.example/a.css", "stylesheet"));
        // Without options every type is matched.
        let all = rules(&["||ads.example^"]);
        assert!(all.blocks("https://ads.example/a.css", "stylesheet"));
        assert!(all.blocks("https://ads.example/page", "main_frame"));
    }

    #[test]
    fn unsupported_rules_are_skipped_fail_open() {
        let r = rules(&[
            "/ads?[a-z]+/",
            "||ads.example^$third-party",
            "||ads.example^$nosuchtype",
            "||ads.example^",
        ]);
        assert_eq!(r.len(), 1, "only the plain rule compiles");
        assert!(r.blocks("https://ads.example/x", "script"));
        let only_skipped = rules(&["/ads\\d+/", "||ads.example^$third-party"]);
        assert_eq!(only_skipped.len(), 0);
        assert!(!only_skipped.blocks("https://ads.example/x", "script"));
    }

    #[test]
    fn non_http_schemes_are_never_blocked() {
        let r = rules(&["*"]);
        assert!(!r.blocks("skiff://panel/", "main_frame"));
        assert!(!r.blocks("data:text/html,hi", "main_frame"));
        assert!(!r.blocks("about:blank", "main_frame"));
        assert!(r.blocks("https://anything.test/x", "image"));
    }

    #[test]
    fn matching_is_case_insensitive_and_deduped() {
        let r = rules(&["||ADS.Example^", "||ADS.Example^"]);
        assert_eq!(r.len(), 1);
        assert!(r.blocks("https://ads.example/X", "script"));
        assert!(r.blocks("https://cdn.Ads.Example/x", "script"));
    }
}
