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
    pattern: &str,
) -> Result<(PathBuf, String), String> {
    let dir = data_dir.join(SUBDIR);
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let date = civil_date(now_secs());
    let stem = slug(
        &crate::extract::filename_for(pattern, title, url, &date),
        url,
    );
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

/// `YYYY-MM-DD`, from the epoch. Twenty lines instead of a dependency: this is the only date this program
/// prints, and a date crate for one format string is not a trade worth making.
fn civil_date(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    // Days since the epoch to a civil date by Howard Hinnant's algorithm (the inverse of days_from_civil).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!("{y:04}-{m:02}-{d:02}")
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Write a standalone markdown document (a brief: `title`, body) into the export directory, or to an
/// explicit `path`. The document is the file itself; the store row is added by the caller.
fn home() -> Result<PathBuf, String> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .ok_or_else(|| "HOME is not set: no home to expand ~ against".to_string())
}

/// A command's path argument → an absolute path.
///
/// Empty means the data dir, `~`/`~/…` mean the user's home, and a relative
/// path is relative to home — not to the daemon's cwd, which is nobody's idea of
/// "here" (an agent's brief is written from inside a page).
pub fn resolve_path(arg: &str, data_dir: &Path) -> Result<PathBuf, String> {
    let arg = arg.trim();
    if arg.is_empty() {
        return Ok(data_dir.to_path_buf());
    }
    if arg == "~" {
        return home();
    }
    if let Some(rest) = arg.strip_prefix("~/") {
        return Ok(home()?.join(rest));
    }
    let p = PathBuf::from(arg);
    if p.is_absolute() {
        return Ok(p);
    }
    Ok(home()?.join(p))
}

/// Render an absolute path for the answer: `~` instead of the home prefix, so a
/// completed argument reads the way the user would type it.
pub fn display_path(p: &Path) -> String {
    if let Ok(h) = home()
        && let Ok(rest) = p.strip_prefix(&h)
    {
        let rest = rest.to_string_lossy();
        return if rest.is_empty() {
            "~".to_string()
        } else {
            format!("~/{rest}")
        };
    }
    p.to_string_lossy().into_owned()
}

pub fn write_document(
    data_dir: &Path,
    title: &str,
    text: &str,
    path: Option<&Path>,
) -> Result<(PathBuf, String), String> {
    let body = format!("{}\n", text.trim_end());
    if let Some(p) = path {
        if let Some(parent) = p.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        let name = p
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .ok_or_else(|| format!("{}: not a file name", p.display()))?;
        let tmp = p.with_file_name(format!(".{name}.tmp"));
        std::fs::write(&tmp, &body).map_err(|e| format!("{}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, p).map_err(|e| format!("{}: {e}", p.display()))?;
        return Ok((p.to_path_buf(), display_path(p)));
    }
    let dir = data_dir.join(SUBDIR);
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let stem = slug(title, "");
    let path = dir.join(format!("{stem}.md"));
    let tmp = path.with_file_name(format!(".{stem}.md.tmp"));
    std::fs::write(&tmp, &body).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("{}: {e}", path.display()))?;
    let display = path.to_string_lossy().into_owned();
    Ok((path, display))
}

/// Every http(s) link a markdown document mentions, with its link text, in order, deduplicated:
/// markdown links `[text](url)`, angle links `<https://…>` and bare URLs, excluding code fences and
/// inline code spans. The brief's child rows come from this list.
pub fn links_in(markdown: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let bytes = markdown.as_bytes();
    let code = code_mask(markdown);
    let mut i = 0;
    while i < bytes.len() {
        // `i` walks characters, not bytes: a link scan that stepped by byte would slice inside a
        // Chinese character and panic.
        let step = markdown[i..].chars().next().map_or(1, char::len_utf8);
        if code[i] {
            i += step;
            continue;
        }
        let rest = &markdown[i..];
        if bytes[i] == b'[' {
            if let Some((text, url, used)) = md_link(rest) {
                push_link(&mut out, &mut seen, &text, &url);
                i += used;
                continue;
            }
        } else if bytes[i] == b'<' {
            if let Some((url, used)) = angle_link(rest) {
                push_link(&mut out, &mut seen, "", &url);
                i += used;
                continue;
            }
        } else if rest.starts_with("http://") || rest.starts_with("https://") {
            let (url, used) = bare_link(rest);
            push_link(&mut out, &mut seen, "", &url);
            i += used;
            continue;
        }
        i += step;
    }
    out
}

/// Where the code is: fenced blocks (``` or ~~~, closed by the same run) and backtick spans.
fn code_mask(md: &str) -> Vec<bool> {
    let b = md.as_bytes();
    let mut mask = vec![false; b.len()];
    let mut fence: Option<(u8, usize)> = None;
    let mut i = 0;
    while i < b.len() {
        let at_line_start = i == 0 || b[i - 1] == b'\n';
        if at_line_start && (b[i] == b'`' || b[i] == b'~') {
            let run = b[i..].iter().take_while(|c| **c == b[i]).count();
            if run >= 3 {
                match fence {
                    Some((ch, n)) if ch == b[i] && n == run => fence = None,
                    Some(_) => {}
                    None => fence = Some((b[i], run)),
                }
                for m in mask.iter_mut().take(i + run).skip(i) {
                    *m = true;
                }
                i += run;
                continue;
            }
        }
        if fence.is_some() {
            mask[i] = true;
            i += 1;
            continue;
        }
        if b[i] == b'`' {
            let run = b[i..].iter().take_while(|c| **c == b'`').count();
            let mut j = i + run;
            let mut close = None;
            while j < b.len() {
                if b[j] == b'`' {
                    let n = b[j..].iter().take_while(|c| **c == b'`').count();
                    if n == run {
                        close = Some(j);
                        break;
                    }
                    j += n;
                    continue;
                }
                j += 1;
            }
            if let Some(end) = close {
                for m in mask.iter_mut().take(end + run).skip(i) {
                    *m = true;
                }
                i = end + run;
                continue;
            }
        }
        i += 1;
    }
    mask
}

fn push_link(
    out: &mut Vec<(String, String)>,
    seen: &mut std::collections::HashSet<String>,
    text: &str,
    url: &str,
) {
    let url = url.trim();
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return;
    }
    // A url that ends a sentence keeps the sentence's full stop out of the link.
    let url = url.trim_end_matches(['.', ',', ';', ':', '!', '?', '*', '_']);
    if url.len() < 8 || !seen.insert(url.to_string()) {
        return;
    }
    out.push((text.trim().to_string(), url.to_string()));
}

/// `[text](url)` at the start of `s`; answers what was consumed.
fn md_link(s: &str) -> Option<(String, String, usize)> {
    let close = s.find("](")?;
    let text = &s[1..close];
    if text.contains('[') {
        return None;
    }
    let rest = &s[close + 2..];
    let end = rest.find(')')?;
    // `](url "title")`: the title is not part of the url.
    let url = rest[..end].split_whitespace().next().unwrap_or("");
    Some((text.to_string(), url.to_string(), close + 2 + end + 1))
}

fn angle_link(s: &str) -> Option<(String, usize)> {
    let end = s[1..].find('>')? + 1;
    let inner = &s[1..end];
    if inner.starts_with("http://") || inner.starts_with("https://") {
        Some((inner.to_string(), end + 1))
    } else {
        None
    }
}

fn bare_link(s: &str) -> (String, usize) {
    let end = s
        .find(|c: char| c.is_whitespace() || matches!(c, '<' | '>' | '"' | ')' | ']' | '(' | '['))
        .unwrap_or(s.len());
    (s[..end].to_string(), end)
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

    #[test]
    fn links_are_found_outside_code_and_deduplicated() {
        let md = "See [Example](https://example.test/a \"title\") and <https://example.test/b>.\n\
                  Bare https://example.test/c, again https://example.test/a.\n\
                  `https://example.test/code` and\n```\nhttps://example.test/fenced\n```";
        let links = links_in(md);
        assert_eq!(
            links,
            vec![
                ("Example".to_string(), "https://example.test/a".to_string()),
                (String::new(), "https://example.test/b".to_string()),
                (String::new(), "https://example.test/c".to_string()),
            ]
        );
    }

    #[test]
    fn a_brief_document_lands_under_md_by_title_or_at_its_path() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let (path, _) = write_document(tmp.path(), "A Digest", "# body\n", None).expect("write");
        assert_eq!(path, tmp.path().join("md").join("A-Digest.md"));
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "# body\n");

        let explicit = tmp.path().join("custom").join("note.md");
        let (path, _) =
            write_document(tmp.path(), "ignored", "text", Some(explicit.as_path())).expect("write");
        assert_eq!(path, explicit);
        assert_eq!(std::fs::read_to_string(&path).expect("read"), "text\n");
    }
}
