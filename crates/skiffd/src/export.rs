//! Markdown export: where a page's document lands, and the frontmatter that keeps provenance.
//!
//! The DOM half is the page's (`crates/skiff-window/src/markdown.js`): only it can see the document. This
//! half owns what the page must not decide — the directory, the file name, and the facts at the top of the
//! file — which is the same split mudra's exporter made, for the same reason.
//!
//! Text does not need off-screen rendering (ADR-0007): the tab already holds the document, so an export
//! costs a walk. Which is why this path exists at all while thumbnails still wait on the collector.

use std::path::{Path, PathBuf};

use serde_json::Value;

/// The subdirectory of skiff's data directory. Next to `store/` and `thumbs/`, because an exported page is
/// skiff's record of what it holds, not a file dropped somewhere in the reader's home.
pub const SUBDIR: &str = "md";

/// Long enough for a headline, short enough that a file manager still shows the end of the name.
const MAX_STEM_CHARS: usize = 80;

/// Write one page and answer where it landed: `(path, display)`.
///
/// One page, one file: a second export of a page with the same title overwrites the first, because a file
/// numbered `-2` would read as a second page. Two pages that genuinely share a title collide on purpose —
/// the file is named after the title the reader sees, and the export is a copy of the page, not a database.
pub fn write(
    data_dir: &Path,
    url: &str,
    title: &str,
    markdown: &str,
    meta: &Value,
) -> Result<(PathBuf, String), String> {
    let dir = data_dir.join(SUBDIR);
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let stem = slug(title, url);
    let path = dir.join(format!("{stem}.md"));

    let mut body = String::new();
    body.push_str("---\n");
    body.push_str(&format!("title: \"{}\"\n", yaml(title)));
    if !url.trim().is_empty() {
        body.push_str(&format!("url: {}\n", url.trim()));
    }
    // Only what the page declares: a guessed author is worse than no author.
    for field in ["author", "published", "site"] {
        let value = meta.get(field).and_then(Value::as_str).unwrap_or("").trim();
        if !value.is_empty() {
            body.push_str(&format!("{}: \"{}\"\n", field, yaml(value)));
        }
    }
    body.push_str(&format!("exported: {}\n", now_secs()));
    body.push_str("---\n\n");
    body.push_str(markdown.trim_end());
    body.push('\n');

    // Written beside the target and renamed over it: a reader never sees half a page.
    let tmp = path.with_file_name(format!(".{stem}.md.tmp"));
    std::fs::write(&tmp, &body).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("{}: {e}", path.display()))?;
    let display = path.to_string_lossy().into_owned();
    Ok((path, display))
}

/// A file name from a title: letters, digits and CJK survive, everything else becomes one dash. An empty
/// title falls back to the host, and a page with neither is called `page`.
fn slug(title: &str, url: &str) -> String {
    let mut source = title.trim().to_string();
    if source.is_empty() {
        source = url
            .split("://")
            .nth(1)
            .and_then(|rest| rest.split('/').next())
            .unwrap_or("")
            .to_string();
    }
    let mut out = String::new();
    let mut last_dash = false;
    for ch in source.chars() {
        let keep = ch.is_alphanumeric() || ch == '.' || ch == '_';
        if keep {
            out.push(ch);
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
        if out.chars().count() >= MAX_STEM_CHARS {
            break;
        }
    }
    let out = out.trim_matches(|c: char| c == '-' || c == '.').to_string();
    if out.is_empty() {
        "page".to_string()
    } else {
        out
    }
}

/// YAML-safe: a title is one line, and a quote inside it must not end the string.
fn yaml(value: &str) -> String {
    value.replace(['\n', '\r'], " ").replace('"', "\\\"")
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_title_becomes_a_readable_file_name() {
        assert_eq!(slug("Hello, World!", "https://x.test/a"), "Hello-World");
        assert_eq!(slug("  ", "https://example.test/a/b"), "example.test");
        assert_eq!(slug("", ""), "page");
        // CJK survives: the reader's titles are not all ASCII.
        assert_eq!(slug("路由与交换", ""), "路由与交换");
        assert_eq!(slug("a/b\\c:d", ""), "a-b-c-d");
    }

    #[test]
    fn the_stem_stops_at_a_length_a_file_manager_can_show() {
        let long = "x".repeat(MAX_STEM_CHARS + 40);
        assert_eq!(slug(&long, "").chars().count(), MAX_STEM_CHARS);
    }
}
