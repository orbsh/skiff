//! Atom/RSS fetching and parsing for feed subscriptions (ADR-0013).
//!
//! The daemon is the single writer and owns refresh: it fetches the feed through `ureq` (respecting
//! the configured browser proxy when present) and parses Atom, RSS 2.0 and RSS 1.0/RDF into plain
//! entries. The browser layer never parses feeds; a source row is an ordinary page row.

use std::time::Duration;

use quick_xml::Reader;
use quick_xml::events::Event;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Entry {
    pub title: String,
    pub link: String,
    pub summary: String,
    pub content: String,
    pub published: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Feed {
    pub title: String,
    pub site_url: String,
    pub entries: Vec<Entry>,
}

pub enum Fetched {
    NotModified,
    Changed {
        feed: Feed,
        etag: String,
        last_modified: String,
    },
}

/// Fetch one feed. `etag` / `last_modified` are sent as conditional headers; a 304 answers
/// `NotModified`. Body size is bounded so a broken feed cannot exhaust memory.
pub fn fetch(
    url: &str,
    etag: &str,
    last_modified: &str,
    proxy: Option<&str>,
) -> Result<Fetched, String> {
    let mut builder = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .user_agent("skiff/0.3 (+feed)");
    if let Some(proxy) = proxy.filter(|p| !p.trim().is_empty()) {
        let spec = if proxy.contains("://") {
            proxy.to_string()
        } else {
            format!("http://{proxy}")
        };
        if let Ok(parsed) = ureq::Proxy::new(&spec) {
            builder = builder.proxy(Some(parsed));
        }
    }
    let agent: ureq::Agent = builder.build().into();
    let mut request = agent
        .get(url)
        .header(
            "Accept",
            "application/atom+xml, application/rss+xml, application/xml;q=0.9, text/xml;q=0.8, */*;q=0.5",
        );
    if !etag.is_empty() {
        request = request.header("If-None-Match", etag);
    }
    if !last_modified.is_empty() {
        request = request.header("If-Modified-Since", last_modified);
    }
    let mut response = match request.call() {
        Ok(response) => response,
        Err(ureq::Error::StatusCode(304)) => return Ok(Fetched::NotModified),
        Err(e) => return Err(format!("feed fetch failed: {e}")),
    };
    let status = response.status().as_u16();
    if status == 304 {
        return Ok(Fetched::NotModified);
    }
    if !(200..300).contains(&status) {
        return Err(format!("feed answered HTTP {status}"));
    }
    let etag = header(&response, "etag");
    let last_modified = header(&response, "last-modified");
    let body = response
        .body_mut()
        .with_config()
        .limit(8 * 1024 * 1024)
        .read_to_vec()
        .map_err(|e| format!("feed body: {e}"))?;
    let text = String::from_utf8_lossy(&body);
    let feed = parse(url, &text)?;
    Ok(Fetched::Changed {
        feed,
        etag,
        last_modified,
    })
}

fn header(response: &ureq::http::Response<ureq::Body>, name: &str) -> String {
    response
        .headers()
        .get(name)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .trim()
        .to_string()
}

fn local_name(raw: &str) -> String {
    let local = raw.rsplit(':').next().unwrap_or(raw);
    local.to_ascii_lowercase()
}

fn attr_name(raw: &str) -> String {
    let local = raw.rsplit(':').next().unwrap_or(raw);
    local.to_ascii_lowercase()
}

fn attr_value(element: &quick_xml::events::BytesStart<'_>, name: &str) -> Option<String> {
    for attr in element.attributes().flatten() {
        if attr_name(attr.key.as_ref()) == name {
            return attr
                .normalized_value(quick_xml::XmlVersion::Implicit1_0)
                .ok()
                .map(|v| v.into_owned());
        }
    }
    None
}

fn is_usable_link(rel: &str) -> bool {
    let rel = rel.trim().to_ascii_lowercase();
    rel.is_empty() || rel == "alternate"
}

fn resolve_link(base: &str, link: &str) -> String {
    let link = link.trim();
    if link.starts_with("http://") || link.starts_with("https://") {
        return link.to_string();
    }
    if link.starts_with("//") {
        if let Some((scheme, _)) = base.split_once("//") {
            let scheme = scheme.trim_end_matches(':');
            return format!("{scheme}:{link}");
        }
    }
    if link.starts_with('/') {
        if let Some((scheme, rest)) = base.split_once("://") {
            let host = rest.split('/').next().unwrap_or("");
            return format!("{scheme}://{host}{link}");
        }
    }
    if let Some(pos) = base.rfind('/') {
        return format!("{}{link}", &base[..=pos]);
    }
    link.to_string()
}

/// Parse Atom, RSS 2.0 or RSS 1.0/RDF. Unknown elements are ignored; entries without a link are
/// dropped. Relative links are resolved against the feed URL.
pub fn parse(feed_url: &str, xml: &str) -> Result<Feed, String> {
    let mut reader = Reader::from_str(xml);
    let mut stack: Vec<String> = Vec::new();
    let mut text = String::new();
    let mut feed = Feed::default();
    let mut entry: Option<Entry> = None;
    let mut entry_depth = 0usize;
    let mut saw_root = false;

    loop {
        match reader.read_event() {
            Ok(Event::Start(element)) => {
                let name = local_name(element.name().as_ref());
                if !saw_root {
                    saw_root = true;
                }
                if name == "entry" || name == "item" {
                    entry = Some(Entry::default());
                    entry_depth = stack.len() + 1;
                }
                if name == "link" {
                    let href = attr_value(&element, "href").unwrap_or_default();
                    let rel = attr_value(&element, "rel").unwrap_or_default();
                    if let Some(current) = entry.as_mut() {
                        if current.link.is_empty() && !href.is_empty() && is_usable_link(&rel) {
                            current.link = href;
                        }
                    } else if feed.site_url.is_empty() && !href.is_empty() && is_usable_link(&rel) {
                        feed.site_url = href;
                    }
                }
                stack.push(name);
                text.clear();
            }
            Ok(Event::Empty(element)) => {
                let name = local_name(element.name().as_ref());
                saw_root = true;
                if name == "link" {
                    let href = attr_value(&element, "href").unwrap_or_default();
                    let rel = attr_value(&element, "rel").unwrap_or_default();
                    if let Some(current) = entry.as_mut() {
                        if current.link.is_empty() && !href.is_empty() && is_usable_link(&rel) {
                            current.link = href;
                        }
                    } else if feed.site_url.is_empty() && !href.is_empty() && is_usable_link(&rel) {
                        feed.site_url = href;
                    }
                }
            }
            Ok(Event::Text(value)) => {
                text.push_str(value.as_ref());
            }
            Ok(Event::CData(value)) => {
                text.push_str(value.as_ref());
            }
            Ok(Event::GeneralRef(value)) => {
                let raw = value.as_ref();
                match raw {
                    "amp" => text.push('&'),
                    "lt" => text.push('<'),
                    "gt" => text.push('>'),
                    "quot" => text.push('"'),
                    "apos" => text.push('\''),
                    _ => match value.resolve_char_ref() {
                        Ok(Some(ch)) => text.push(ch),
                        _ => {
                            text.push('&');
                            text.push_str(raw);
                            text.push(';');
                        }
                    },
                }
            }
            Ok(Event::End(_)) => {
                let Some(name) = stack.pop() else { continue };
                let trimmed = text.trim().to_string();
                if let Some(current) = entry.as_mut() {
                    if stack.len() == entry_depth {
                        match name.as_str() {
                            "title" if current.title.is_empty() => current.title = trimmed,
                            "link" if current.link.is_empty() && !trimmed.is_empty() => {
                                current.link = trimmed
                            }
                            "description" | "summary" if current.summary.is_empty() => {
                                current.summary = trimmed
                            }
                            "encoded" | "content" if current.content.is_empty() => {
                                current.content = trimmed
                            }
                            "pubdate" | "published" | "updated" | "date"
                                if current.published.is_empty() =>
                            {
                                current.published = trimmed
                            }
                            _ => {}
                        }
                    }
                    if name == "entry" || name == "item" {
                        if let Some(done) = entry.take() {
                            if !done.link.trim().is_empty() {
                                feed.entries.push(Entry {
                                    title: done.title.trim().to_string(),
                                    link: resolve_link(feed_url, &done.link),
                                    summary: done.summary,
                                    content: done.content,
                                    published: done.published,
                                });
                            }
                        }
                        entry_depth = 0;
                    }
                } else if stack.len() <= 2 {
                    match name.as_str() {
                        "title" if feed.title.is_empty() && !trimmed.is_empty() => {
                            feed.title = trimmed
                        }
                        "link"
                            if feed.site_url.is_empty()
                                && (trimmed.starts_with("http://")
                                    || trimmed.starts_with("https://")) =>
                        {
                            feed.site_url = trimmed
                        }
                        _ => {}
                    }
                }
                text.clear();
            }
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(e) => return Err(format!("feed XML parse error: {e}")),
        }
    }
    if !saw_root {
        return Err("feed XML is empty".into());
    }
    if feed.title.is_empty() {
        feed.title = feed_url.to_string();
    }
    if feed.site_url.is_empty() {
        feed.site_url = feed_url.to_string();
    }
    Ok(feed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rss_two_reads_title_site_and_items() {
        let xml = r#"<?xml version="1.0"?>
            <rss version="2.0"><channel>
              <title>Example Feed</title>
              <link>https://example.org/</link>
              <item><title>First &amp; one</title><link>https://example.org/a</link><description>Summary A</description></item>
              <item><title>Second</title><link>/b</link></item>
            </channel></rss>"#;
        let got = parse("https://example.org/feed.xml", xml).unwrap();
        assert_eq!(got.title, "Example Feed");
        assert_eq!(got.site_url, "https://example.org/");
        assert_eq!(got.entries.len(), 2);
        assert_eq!(got.entries[0].title, "First & one");
        assert_eq!(got.entries[0].link, "https://example.org/a");
        assert_eq!(got.entries[0].summary, "Summary A");
        assert_eq!(got.entries[1].link, "https://example.org/b");
    }

    #[test]
    fn atom_reads_alternate_links_and_entries() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
            <feed xmlns="http://www.w3.org/2005/Atom">
              <title>Atom Feed</title>
              <link href="https://atom.example/" rel="alternate"/>
              <link href="https://atom.example/feed.xml" rel="self"/>
              <entry>
                <title>Entry One</title>
                <link rel="alternate" href="https://atom.example/one"/>
                <id>urn:one</id>
              </entry>
              <entry>
                <title>Entry Two</title>
                <link href="https://atom.example/two"/>
              </entry>
            </feed>"#;
        let got = parse("https://atom.example/feed.xml", xml).unwrap();
        assert_eq!(got.title, "Atom Feed");
        assert_eq!(got.site_url, "https://atom.example/");
        assert_eq!(got.entries.len(), 2);
        assert_eq!(got.entries[0].title, "Entry One");
        assert_eq!(got.entries[0].link, "https://atom.example/one");
        assert_eq!(got.entries[1].link, "https://atom.example/two");
    }
}
