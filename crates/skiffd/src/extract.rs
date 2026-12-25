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

use skiff_store::{ExtractHook, ExtractRule};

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

/// The JS hooks a URL's extraction runs, in layer order (ADR-0014). The flat `rules` object above
/// still carries the legacy parameters; this list carries the rows that bring code. Built-in
/// defaults need no entry — the page's default pipeline is the base.
///
/// Order: config `extract.sites` (broadest suffix first), the store template the site names (or
/// `article`), the store site rows for the host (broadest first), then `rule:<name>` rows whose
/// host match allows this url (broadest host first, then key). Selector/text conditions are
/// evaluated by the page because the daemon cannot see the DOM.
pub fn pipeline_for(
    config: &Value,
    url: &str,
    rows: &[ExtractRule],
    hooks: &[ExtractHook],
) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    let by_key = |key: &str| -> Option<&ExtractHook> {
        hooks
            .iter()
            .find(|hook| hook.enabled == 1 && hook.key == key && !hook.source.trim().is_empty())
    };
    let host = host_of(url);
    if let Some(host) = host.as_deref()
        && let Some(sites) = config
            .get("extract")
            .and_then(|extract| extract.get("sites"))
            .and_then(Value::as_object)
    {
        let mut matched: Vec<(usize, &str, &Value)> = sites
            .iter()
            .filter_map(|(name, rule)| {
                let name_lower = name.to_lowercase();
                let hit = host == name_lower || host.ends_with(&format!(".{name_lower}"));
                let source = rule.get("source").and_then(Value::as_str).unwrap_or("");
                (hit && !source.trim().is_empty()).then_some((
                    name_lower.len(),
                    name.as_str(),
                    rule,
                ))
            })
            .collect();
        matched.sort_by_key(|(len, name, _)| (*len, *name));
        for (_, name, rule) in matched {
            let source = rule.get("source").and_then(Value::as_str).unwrap_or("");
            let condition = rule
                .get("match")
                .filter(|v| v.is_object())
                .cloned()
                .unwrap_or_else(|| json!({}));
            out.push(json!({ "key": format!("config:site:{name}"), "match": condition, "source": source }));
        }
    }
    if let Some(host) = host.as_deref() {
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
            .unwrap_or("article");
        let template_key = format!("tpl:{template}");
        if let Some(hook) = by_key(&template_key) {
            out.push(hook_entry(hook));
        }
        for row in sites {
            if let Some(hook) = by_key(&row.key) {
                out.push(hook_entry(hook));
            }
        }
    }
    let mut named: Vec<(usize, &str, Value)> = hooks
        .iter()
        .filter(|hook| hook.enabled == 1 && !hook.source.trim().is_empty())
        .filter_map(|hook| {
            let name = hook.key.strip_prefix("rule:")?;
            let entry = hook_entry(hook);
            let condition = serde_json::from_str::<Value>(&hook.matcher)
                .ok()
                .filter(Value::is_object)
                .unwrap_or_else(|| json!({}));
            if let Some(wanted) = condition.get("host").and_then(Value::as_str) {
                let wanted = wanted.trim().trim_start_matches('.').to_lowercase();
                if !wanted.is_empty() {
                    let host = host_of(url).unwrap_or_default();
                    if !(host == wanted || host.ends_with(&format!(".{wanted}"))) {
                        return None;
                    }
                    return Some((wanted.len(), name, entry));
                }
            }
            Some((0, name, entry))
        })
        .collect();
    named.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(b.1)));
    for (_, _, entry) in named {
        out.push(entry);
    }
    out
}

fn hook_entry(hook: &ExtractHook) -> Value {
    let condition = serde_json::from_str::<Value>(&hook.matcher)
        .ok()
        .filter(Value::is_object)
        .unwrap_or_else(|| json!({}));
    json!({ "key": hook.key, "match": condition, "source": hook.source })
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
    fn pipeline_runs_template_site_then_matching_rules_in_layer_order() {
        let rows = vec![
            ExtractRule {
                key: "tpl:article".into(),
                enabled: 1,
                ..ExtractRule::default()
            },
            ExtractRule {
                key: "site:example.test".into(),
                template: "article".into(),
                enabled: 1,
                ..ExtractRule::default()
            },
        ];
        let hooks = vec![
            ExtractHook {
                key: "tpl:article".into(),
                source: "return { dom() {} }".into(),
                enabled: 1,
                ..ExtractHook::default()
            },
            ExtractHook {
                key: "site:example.test".into(),
                source: "return { emit() {} }".into(),
                enabled: 1,
                ..ExtractHook::default()
            },
            ExtractHook {
                key: "rule:author".into(),
                matcher: r#"{"host":"example.test","selector":".byline","text":"/作者/"}"#.into(),
                source: "return { md() {} }".into(),
                enabled: 1,
                ..ExtractHook::default()
            },
            ExtractHook {
                key: "rule:elsewhere".into(),
                matcher: r#"{"host":"other.test"}"#.into(),
                source: "return {}".into(),
                enabled: 1,
                ..ExtractHook::default()
            },
        ];
        let pipeline = pipeline_for(&json!({}), "https://example.test/a", &rows, &hooks);
        let keys: Vec<&str> = pipeline
            .iter()
            .filter_map(|entry| entry.get("key").and_then(Value::as_str))
            .collect();
        assert_eq!(keys, ["tpl:article", "site:example.test", "rule:author"]);
        assert_eq!(pipeline[2]["match"]["selector"], ".byline");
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
