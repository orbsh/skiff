//! The extraction rules for one url: what a page becomes a document *of*.
//!
//! Ported from mudrad's `export.rs`. The layering is the whole design, so it is kept as it was: built-in
//! defaults, then the config file's `extract { }` group and its per-host entries (broadest suffix to the
//! longest), then the store's managed rows — a host's `site:` row wins over the `tpl:` template it names,
//! and a field a row leaves empty keeps whatever the layer below said.
//!
//! Two writers, in that order, because the two hands are unequal: a file ships defaults, and the hand that
//! can click (the console's extractor view) wins.
//!
//! The rules travel to the page — only it can see the DOM. What stays here is the file: a name pattern and
//! the frontmatter.

use serde_json::{Value, json};

use skiff_store::ExtractRule;

const DEFAULT_CONTENT: &str = "article, main, [role=main]";
const DEFAULT_DROP: &str = "nav, aside, footer, header, form, .ad, [aria-hidden=true]";

/// The rule shape the page's converter reads, and the built-in fallback: a store and a config that never
/// mention extraction still export something reasonable.
pub fn defaults() -> Value {
    json!({
        "content": DEFAULT_CONTENT,
        "drop": DEFAULT_DROP,
        "cover": "",
        "images": "keep",
        "links": "keep",
        "minWidth": 120,
        "minHeight": 120,
        "maxImages": 200,
        "template": "article",
        "h1": false,
        "meta": "site",
        "filename": "{title}",
    })
}

/// The rules for one url, layered low to high.
pub fn rules_for(config: &Value, url: &str, rows: &[ExtractRule]) -> Value {
    let mut out = defaults();
    if let Some(group) = config.get("extract").and_then(Value::as_object) {
        merge_object(&mut out, group);
        if let (Some(sites), Some(host)) =
            (group.get("sites").and_then(Value::as_object), host_of(url))
        {
            // Broadest suffix first, longest last: a rule on `example.test` shapes all its subdomains and
            // a rule on `a.example.test` refines just that one.
            let mut matched: Vec<(usize, &Value)> = sites
                .iter()
                .filter_map(|(name, rule)| {
                    let name = name.to_lowercase();
                    let hit = host == name || host.ends_with(&format!(".{name}"));
                    hit.then_some((name.len(), rule))
                })
                .collect();
            matched.sort_by_key(|(len, _)| *len);
            for (_, rule) in matched {
                if let Value::Object(rule) = rule {
                    merge_object(&mut out, rule);
                }
            }
        }
    }
    if let Some(host) = host_of(url) {
        apply_store_rules(&mut out, &host, rows);
    }
    out
}

/// The managed table, over the config file: the template the site names (or `article`), then the site's
/// own fields from the broadest suffix to the longest.
fn apply_store_rules(out: &mut Value, host: &str, rows: &[ExtractRule]) {
    let mut sites: Vec<&ExtractRule> = rows
        .iter()
        .filter(|rule| rule.enabled == 1)
        .filter(|rule| {
            rule.key.strip_prefix("site:").is_some_and(|name| {
                let name = name.to_lowercase();
                host == name || host.ends_with(&format!(".{name}"))
            })
        })
        .collect();
    sites.sort_by_key(|rule| rule.key.len());
    let template = sites
        .iter()
        .rev()
        .map(|rule| rule.template.as_str())
        .find(|template| !template.is_empty())
        .unwrap_or("article")
        .to_string();
    let key = format!("tpl:{template}");
    if let Some(row) = rows
        .iter()
        .find(|rule| rule.key == key && rule.enabled == 1)
    {
        merge_row(out, row);
    }
    if let Value::Object(rules) = out {
        rules.insert("template".to_string(), json!(template));
    }
    for row in sites {
        merge_row(out, row);
    }
}

/// Fields a row sets are written; an empty string and a zero mean "not set here", so a site that only
/// changes `images` does not have to repeat its template's selectors.
fn merge_row(dst: &mut Value, row: &ExtractRule) {
    let Value::Object(dst) = dst else { return };
    for (key, value) in [
        ("content", &row.content),
        ("drop", &row.drop),
        ("images", &row.images),
        ("links", &row.links),
        ("meta", &row.meta),
        ("filename", &row.filename),
    ] {
        if !value.is_empty() {
            dst.insert(key.to_string(), json!(value));
        }
    }
    if row.min_width != 0 {
        dst.insert("minWidth".to_string(), json!(row.min_width));
    }
    if row.h1 != 0 {
        dst.insert("h1".to_string(), json!(true));
    }
}

/// Copy only the keys a rule may carry. Absent fields keep the layer below — a site that changes `images`
/// must not reset the global `drop`.
fn merge_object(dst: &mut Value, rule: &serde_json::Map<String, Value>) {
    let Value::Object(dst) = dst else { return };
    for key in [
        "content",
        "drop",
        "cover",
        "images",
        "links",
        "meta",
        "filename",
        "minWidth",
        "minHeight",
        "maxImages",
        "h1",
    ] {
        if let Some(value) = rule.get(key) {
            dst.insert(key.to_string(), value.clone());
        }
    }
}

/// The host of a url, lowercase, without a port. `None` for `file:`, `data:` and anything unparsable —
/// those match no site rule, which is the right answer: a local file has no host to have rules about.
pub fn host_of(url: &str) -> Option<String> {
    let rest = url.split_once("://")?.1;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = authority
        .rsplit('@')
        .next()
        .unwrap_or("")
        .split(':')
        .next()
        .unwrap_or("");
    let host = host.to_lowercase();
    (!host.is_empty()).then_some(host)
}

/// The file name a pattern asks for. `{title}`, `{host}` and `{date}` are the three tokens; anything else
/// is literal, and a pattern that uses no token is the title's name anyway.
pub fn filename_for(pattern: &str, title: &str, url: &str, date: &str) -> String {
    let pattern = if pattern.trim().is_empty() {
        "{title}"
    } else {
        pattern
    };
    let host = host_of(url).unwrap_or_default();
    let name = pattern
        .replace("{title}", title.trim())
        .replace("{host}", &host)
        .replace("{date}", date);
    if name.trim().is_empty() {
        title.trim().to_string()
    } else {
        name
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(key: &str, content: &str, images: &str) -> ExtractRule {
        ExtractRule {
            key: key.to_string(),
            content: content.to_string(),
            images: images.to_string(),
            enabled: 1,
            ..ExtractRule::default()
        }
    }

    #[test]
    fn a_host_matches_its_own_suffixes_and_nothing_else() {
        assert_eq!(
            host_of("https://a.example.test/x?y").as_deref(),
            Some("a.example.test")
        );
        assert_eq!(
            host_of("http://user@host.test:8080/p").as_deref(),
            Some("host.test")
        );
        assert_eq!(host_of("file:///tmp/x.html"), None);
        assert_eq!(host_of("data:text/html,hi"), None);
    }

    #[test]
    fn a_site_row_wins_over_the_template_it_names() {
        // `tpl:article` sets the selectors; the site row overrides images and keeps the selectors.
        let rows = vec![
            row("tpl:article", "div.body", "keep"),
            row("site:example.test", "", "drop"),
        ];
        let rules = rules_for(&json!({}), "https://example.test/a", &rows);
        assert_eq!(rules["content"], "div.body");
        assert_eq!(rules["images"], "drop");
        assert_eq!(rules["template"], "article");
    }

    #[test]
    fn a_disabled_row_changes_nothing() {
        let mut disabled = row("site:example.test", "div.never", "drop");
        disabled.enabled = 0;
        let rules = rules_for(&json!({}), "https://example.test/a", &[disabled]);
        assert_eq!(rules["content"], DEFAULT_CONTENT);
    }

    #[test]
    fn the_config_file_is_read_below_the_store() {
        let config =
            json!({ "extract": { "sites": { "example.test": { "drop": ".config-drop" } } } });
        let rules = rules_for(&config, "https://example.test/a", &[]);
        assert_eq!(rules["drop"], ".config-drop");
        assert_eq!(rules["content"], DEFAULT_CONTENT);
    }

    #[test]
    fn a_pattern_names_the_file() {
        assert_eq!(
            filename_for("{host}-{title}", "T", "https://a.test/x", "2026-12-14"),
            "a.test-T"
        );
        assert_eq!(filename_for("", "T", "https://a.test/x", "x"), "T");
        assert_eq!(
            filename_for("{date}", "T", "file:///x", "2026-12-14"),
            "2026-12-14"
        );
    }
}
